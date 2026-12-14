// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};

use passany_core::transfer::dropfiles_blob;
use passany_core::{Clip, PasteSlot};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, RegisterClassW, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_RENDERALLFORMATS, WM_RENDERFORMAT, WNDCLASSW,
};

#[derive(Clone, Copy)]
pub struct Formats {
    pub html: u32,
    pub rtf: u32,
    pub png: u32,
    pub exclude: u32,
}

pub fn formats() -> Formats {
    Formats {
        html: register("HTML Format"),
        rtf: register("Rich Text Format"),
        png: register("PNG"),
        exclude: register("ExcludeClipboardContentFromMonitorProcessing"),
    }
}

fn register(name: &str) -> u32 {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { RegisterClipboardFormatW(PCWSTR(wide.as_ptr())) }
}

pub fn read(formats: &Formats) -> Option<Clip> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let private = IsClipboardFormatAvailable(formats.exclude).is_ok();
        if private {
            let _ = CloseClipboard();
            return Some(Clip {
                private: true,
                ..Clip::default()
            });
        }
        let clip = Clip {
            text: text(),
            html: raw_string(formats.html),
            rtf: raw_string(formats.rtf),
            png: raw_bytes(formats.png),
            ..Clip::default()
        };
        let _ = CloseClipboard();
        if clip.empty() {
            None
        } else {
            Some(clip)
        }
    }
}

pub fn write(clip: &Clip, formats: &Formats) {
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Some(text) = &clip.text {
            set_text(text);
        }
        if let Some(html) = &clip.html {
            set_bytes(formats.html, html.as_bytes());
        }
        if let Some(rtf) = &clip.rtf {
            set_bytes(formats.rtf, rtf.as_bytes());
        }
        if let Some(png) = &clip.png {
            set_bytes(formats.png, png);
        }
        let _ = CloseClipboard();
    }
}

struct Render {
    hwnd: isize,
    slot: Arc<PasteSlot>,
    tx: Sender<u64>,
    id: Option<u64>,
}

static RENDER: Mutex<Option<Render>> = Mutex::new(None);
static CLASS: OnceLock<()> = OnceLock::new();

/// Message-only window so Explorer's paste sends `WM_RENDERFORMAT`.
pub fn install(slot: Arc<PasteSlot>, tx: Sender<u64>) -> HWND {
    CLASS.get_or_init(|| unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: w!("passany_clip"),
            ..Default::default()
        };
        RegisterClassW(&class);
    });
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("passany_clip"),
            w!("passany"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .unwrap_or_default()
    };
    if let Ok(mut guard) = RENDER.lock() {
        *guard = Some(Render {
            hwnd: hwnd.0 as isize,
            slot,
            tx,
            id: None,
        });
    }
    hwnd
}

/// Offer `CF_HDROP` with delayed rendering. Explorer asks for the paths on paste.
pub fn arm_hdrop(id: u64) {
    let hwnd = RENDER
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|r| HWND(r.hwnd as *mut _)))
        .unwrap_or_default();
    if let Ok(mut guard) = RENDER.lock() {
        if let Some(render) = guard.as_mut() {
            render.id = Some(id);
        }
    }
    unsafe {
        if OpenClipboard(Some(hwnd)).is_ok() {
            let _ = EmptyClipboard();
            let _ = SetClipboardData(u32::from(CF_HDROP.0), None);
            let _ = CloseClipboard();
        }
    }
}

pub fn copied_files() -> Option<Vec<std::path::PathBuf>> {
    unsafe {
        let hwnd = RENDER
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|r| HWND(r.hwnd as *mut _)))
            .unwrap_or_default();
        if GetClipboardOwner().ok() == Some(hwnd) || OpenClipboard(None).is_err() {
            return None;
        }
        let handle = match GetClipboardData(u32::from(CF_HDROP.0)) {
            Ok(handle) => handle,
            Err(_) => {
                let _ = CloseClipboard();
                return None;
            }
        };
        let mem = HGLOBAL(handle.0);
        let ptr = GlobalLock(mem);
        let paths = if ptr.is_null() {
            Vec::new()
        } else {
            parse_dropfiles(ptr, GlobalSize(mem))
        };
        let _ = GlobalUnlock(mem);
        let _ = CloseClipboard();
        if paths.is_empty() {
            None
        } else {
            Some(paths)
        }
    }
}

fn parse_dropfiles(ptr: *mut core::ffi::c_void, len: usize) -> Vec<std::path::PathBuf> {
    if len < 20 {
        return Vec::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
    let offset = u32::from_le_bytes(bytes[0..4].try_into().unwrap_or([0; 4])) as usize;
    let wide = i32::from_le_bytes(bytes[16..20].try_into().unwrap_or([0; 4])) != 0;
    if offset >= bytes.len() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    if wide {
        let units: Vec<u16> = bytes[offset..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        for part in units.split(|u| *u == 0) {
            if part.is_empty() {
                break;
            }
            paths.push(std::path::PathBuf::from(String::from_utf16_lossy(part)));
        }
    }
    paths
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_RENDERFORMAT || msg == WM_RENDERALLFORMATS {
        render_hdrop();
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn render_hdrop() {
    let (tx, slot, id) = {
        let Ok(guard) = RENDER.lock() else { return };
        let Some(render) = guard.as_ref() else { return };
        let Some(id) = render.id else { return };
        (render.tx.clone(), render.slot.clone(), id)
    };
    let _ = tx.send(id);
    let paths = slot.wait();
    let blob = dropfiles_blob(&paths);
    unsafe {
        let Some(handle) = GlobalAlloc(GMEM_MOVEABLE, blob.len()).ok() else {
            return;
        };
        let mem = HGLOBAL(handle.0);
        let ptr = GlobalLock(mem);
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(blob.as_ptr(), ptr as *mut u8, blob.len());
            let _ = GlobalUnlock(mem);
            let _ = SetClipboardData(u32::from(CF_HDROP.0), Some(HANDLE(handle.0)));
        }
    }
}

unsafe fn text() -> Option<String> {
    let handle = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok()?;
    let mem = HGLOBAL(handle.0);
    let ptr = GlobalLock(mem);
    if ptr.is_null() {
        return None;
    }
    let bytes = GlobalSize(mem);
    let len = (bytes / 2).saturating_sub(1);
    let slice = std::slice::from_raw_parts(ptr as *const u16, len);
    let text = String::from_utf16_lossy(slice);
    let _ = GlobalUnlock(mem);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

unsafe fn raw_string(fmt: u32) -> Option<String> {
    raw_bytes(fmt).and_then(|b| String::from_utf8(b).ok())
}

unsafe fn raw_bytes(fmt: u32) -> Option<Vec<u8>> {
    let handle = GetClipboardData(fmt).ok()?;
    let mem = HGLOBAL(handle.0);
    let ptr = GlobalLock(mem);
    if ptr.is_null() {
        return None;
    }
    let len = GlobalSize(mem).min(16 * 1024 * 1024);
    let out = std::slice::from_raw_parts(ptr as *const u8, len).to_vec();
    let _ = GlobalUnlock(mem);
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

unsafe fn set_text(text: &str) {
    use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let Some(handle) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).ok() else {
        return;
    };
    let mem = HGLOBAL(handle.0);
    let ptr = GlobalLock(mem);
    if !ptr.is_null() {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(mem);
        let _ = SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(handle.0)));
    }
}

unsafe fn set_bytes(fmt: u32, bytes: &[u8]) {
    use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};
    let Some(handle) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok() else {
        return;
    };
    let mem = HGLOBAL(handle.0);
    let ptr = GlobalLock(mem);
    if ptr.is_null() {
        return;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
    let _ = GlobalUnlock(mem);
    let _ = SetClipboardData(fmt, Some(HANDLE(handle.0)));
}
