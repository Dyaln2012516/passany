// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Windows -> Mac file drag: an invisible OLE drop target at the screen edge
//! learns which files Explorer is dragging, and where a drop lands on Windows.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;

use windows::core::{implement, w, Interface, Ref, BSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, POINTL, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, IDataObject, CLSCTX_ALL, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium, CF_HDROP,
    DROPEFFECT, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{DragQueryFileW, IShellWindows, IWebBrowser2, ShellWindows, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetAncestor, GetClassNameW, GetSystemMetrics, RegisterClassW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WindowFromPoint, GA_ROOT, HWND_TOPMOST,
    LWA_ALPHA, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// Width of the edge strip that catches the drag, in pixels.
pub const STRIP: i32 = 24;

static EDGE: AtomicIsize = AtomicIsize::new(0);
static SHOWN: AtomicBool = AtomicBool::new(false);
static PATHS: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);
/// Last edge strip we showed while a drag was near the border. Used to put
/// the cursor back on our DROPEFFECT_NONE target when cancelling Explorer's
/// drag after Capture warps the pointer to the park point (screen centre).
static LAST_STRIP: Mutex<Option<(i32, i32, i32, i32)>> = Mutex::new(None);

#[implement(IDropTarget)]
struct EdgeTarget;

impl IDropTarget_Impl for EdgeTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        if let Some(data) = data.as_ref() {
            let paths = hdrop_paths(data);
            if paths.is_empty() {
                read_virtual_drag(data);
            } else {
                eprintln!("edge: drag of {} item(s) seen", paths.len());
                *PATHS.lock().unwrap() = Some(paths);
                crate::input::drag_seen();
            }
        }
        unsafe { set_none(effect) };
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        unsafe { set_none(effect) };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn Drop(
        &self,
        _data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        unsafe { set_none(effect) };
        Ok(())
    }
}

unsafe fn set_none(effect: *mut DROPEFFECT) {
    if !effect.is_null() {
        *effect = DROPEFFECT_NONE;
    }
}

fn hdrop_paths(data: &IDataObject) -> Vec<PathBuf> {
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let mut out = Vec::new();
    unsafe {
        let Ok(mut medium) = data.GetData(&fmt) else {
            return out;
        };
        let global = medium.u.hGlobal;
        let ptr = GlobalLock(global);
        if !ptr.is_null() {
            let drop = HDROP(ptr);
            let count = DragQueryFileW(drop, u32::MAX, None);
            for i in 0..count {
                let mut buf = vec![0u16; 1024];
                let n = DragQueryFileW(drop, i, Some(&mut buf));
                if n > 0 {
                    buf.truncate(n as usize);
                    out.push(PathBuf::from(String::from_utf16_lossy(&buf)));
                }
            }
            let _ = GlobalUnlock(global);
        }
        ReleaseStgMedium(&mut medium);
    }
    out
}

/// Called once on the hook thread (which pumps messages).
pub fn install() {
    unsafe {
        let _ = OleInitialize(None);
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("passany_edge"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("passany_edge"),
            w!(""),
            WS_POPUP,
            0,
            0,
            STRIP,
            STRIP,
            None,
            None,
            Some(instance.into()),
            None,
        ) else {
            return;
        };
        // Alpha 1: invisible, yet still hit-tested so OLE sees a drop target.
        let _ =
            SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 1, LWA_ALPHA);
        let target: IDropTarget = EdgeTarget.into();
        let reg = RegisterDragDrop(hwnd, &target);
        eprintln!(
            "edge: drop target registered: {:?}",
            reg.as_ref().map(|_| ())
        );
        if reg.is_ok() {
            EDGE.store(hwnd.0 as isize, Ordering::SeqCst);
        }
    }
}

fn edge() -> Option<HWND> {
    let v = EDGE.load(Ordering::SeqCst);
    (v != 0).then_some(HWND(v as *mut _))
}

/// Which virtual-screen edge strip (if any) the point is in.
fn strip_rect(x: i32, y: i32) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if x >= vx + vw - STRIP {
            Some((vx + vw - STRIP, vy, STRIP, vh))
        } else if x < vx + STRIP {
            Some((vx, vy, STRIP, vh))
        } else if y >= vy + vh - STRIP {
            Some((vx, vy + vh - STRIP, vw, STRIP))
        } else if y < vy + STRIP {
            Some((vx, vy, vw, STRIP))
        } else {
            None
        }
    }
}

/// Mouse moved with the left button held (hook thread).
pub fn near_edge(x: i32, y: i32) {
    let Some(hwnd) = edge() else {
        return;
    };
    match strip_rect(x, y) {
        Some((l, t, w, h)) if !SHOWN.load(Ordering::Relaxed) => unsafe {
            SHOWN.store(true, Ordering::Relaxed);
            if let Ok(mut last) = LAST_STRIP.lock() {
                *last = Some((l, t, w, h));
            }
            eprintln!("edge: strip shown at {l},{t} {w}x{h}");
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                l,
                t,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        },
        None if SHOWN.load(Ordering::Relaxed) => hide(),
        _ => {}
    }
}

pub fn hide() {
    if let Some(hwnd) = edge() {
        if SHOWN.swap(false, Ordering::Relaxed) {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

/// Re-show the last edge strip (or the right-hand strip) and return a point
/// on it. A left-up there hits our IDropTarget, which returns DROPEFFECT_NONE,
/// so Explorer does not drop onto the desktop or another window under park.
pub fn ensure_reject_point() -> Option<(i32, i32)> {
    let hwnd = edge()?;
    let (l, t, w, h) = LAST_STRIP
        .lock()
        .ok()
        .and_then(|g| *g)
        .unwrap_or_else(|| unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            (vx + vw - STRIP, vy, STRIP, vh)
        });
    unsafe {
        SHOWN.store(true, Ordering::Relaxed);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            l,
            t,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    Some((l + w / 2, t + h / 2))
}

/// Files of the drag that touched the edge, if any. Clears them.
pub fn take_paths() -> Option<Vec<PathBuf>> {
    PATHS.lock().ok()?.take()
}

pub fn has_paths() -> bool {
    PATHS.lock().map(|p| p.is_some()).unwrap_or(false)
}

pub fn forget() {
    if let Ok(mut p) = PATHS.lock() {
        *p = None;
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, w, l)
}

/// Folder under a screen point: the desktop, or an Explorer folder window
/// (via IShellWindows; the first tab of that window). None = Downloads.
/// The real desktop folder. People move it (here it lives on D:), so ask the
/// shell instead of assuming %USERPROFILE%\\Desktop.
fn desktop_dir() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) {
            let path = p.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(p.0 as *const _));
            if path.is_some() {
                return path;
            }
        }
    }
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Desktop"))
}

pub fn folder_under(x: i32, y: i32) -> Option<PathBuf> {
    unsafe {
        let hwnd = WindowFromPoint(POINT { x, y });
        if hwnd.0.is_null() {
            return None;
        }
        let root = GetAncestor(hwnd, GA_ROOT);
        let root = if root.0.is_null() { hwnd } else { root };
        let mut class = [0u16; 256];
        let n = GetClassNameW(root, &mut class);
        let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
        if class == "WorkerW" || class == "Progman" {
            return desktop_dir();
        }
        if class != "CabinetWClass" {
            return None;
        }
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let count = windows.Count().ok()?;
        for i in 0..count {
            let Ok(disp) = windows.Item(&VARIANT::from(i)) else {
                continue;
            };
            let Ok(browser) = disp.cast::<IWebBrowser2>() else {
                continue;
            };
            let Ok(h) = browser.HWND() else {
                continue;
            };
            if h.0 != root.0 as isize {
                continue;
            }
            let url: BSTR = browser.LocationURL().ok()?;
            return path_from_file_url(&url.to_string());
        }
        None
    }
}

fn path_from_file_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file:///")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'/' { b'\\' } else { bytes[i] });
        i += 1;
    }
    let path = PathBuf::from(String::from_utf8(out).ok()?);
    path.is_dir().then_some(path)
}

/// Move received top-level items into the folder under the cursor, if any.
pub fn place_drop(paths: &[PathBuf], x: f32, y: f32) {
    // Drops arrive in a per-drag folder inside the downloads folder; with no
    // folder under the cursor they stay in the downloads folder.
    let dest = folder_under(x.round() as i32, y.round() as i32);
    eprintln!("drop: dest {dest:?} at ({x}, {y})");
    passany_core::transfer::place_staged(paths, dest);
}

/// Where the left button went down: 1 = an Explorer folder window's item
/// view, 2 = the desktop's icons, 0 = anything else. Root window kept too.
static DOWN_KIND: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static DOWN_ROOT: AtomicIsize = AtomicIsize::new(0);

fn class_of(hwnd: HWND) -> String {
    let mut class = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut class) };
    String::from_utf16_lossy(&class[..n.max(0) as usize])
}

/// Left button pressed at (x, y) (hook thread; cheap Win32 calls only).
pub fn note_down(x: i32, y: i32) {
    unsafe {
        let hwnd = WindowFromPoint(POINT { x, y });
        let root = GetAncestor(hwnd, GA_ROOT);
        let (class, root_class) = (class_of(hwnd), class_of(root));
        let kind = match (class.as_str(), root_class.as_str()) {
            ("DirectUIHWND", "CabinetWClass") => 1,
            ("SysListView32", "Progman") | ("SysListView32", "WorkerW") => 2,
            _ => 0,
        };
        DOWN_KIND.store(kind, Ordering::Relaxed);
        DOWN_ROOT.store(root.0 as isize, Ordering::Relaxed);
    }
}

/// True when the current left-button drag started on Explorer items.
pub fn drag_from_explorer() -> bool {
    DOWN_KIND.load(Ordering::Relaxed) != 0
}

/// Selected items of the Explorer window (or desktop) the drag started in.
/// Fallback for when the edge drop target did not see the OLE drag. Runs its
/// own STA, so call it on a short-lived thread.
pub fn explorer_selection() -> Vec<PathBuf> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{IShellFolderViewDual, SWC_DESKTOP, SWFO_NEEDDISPATCH};
    let kind = DOWN_KIND.load(Ordering::Relaxed);
    let root = DOWN_ROOT.load(Ordering::Relaxed);
    let mut out = Vec::new();
    unsafe {
        let inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let found = (|| -> Option<IShellFolderViewDual> {
            let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
            let browser: IWebBrowser2 = if kind == 2 {
                let mut hwnd = 0i32;
                let empty = VARIANT::default();
                let disp = windows
                    .FindWindowSW(
                        &VARIANT::from(0i32),
                        &empty,
                        SWC_DESKTOP,
                        &mut hwnd,
                        SWFO_NEEDDISPATCH,
                    )
                    .ok()?;
                disp.cast().ok()?
            } else {
                let count = windows.Count().ok()?;
                (0..count).find_map(|i| {
                    let b: IWebBrowser2 = windows.Item(&VARIANT::from(i)).ok()?.cast().ok()?;
                    (b.HWND().ok()?.0 == root).then_some(b)
                })?
            };
            browser.Document().ok()?.cast().ok()
        })();
        if let Some(view) = found {
            if let Ok(items) = view.SelectedItems() {
                let count = items.Count().unwrap_or(0);
                for i in 0..count {
                    if let Ok(item) = items.Item(&VARIANT::from(i)) {
                        if let Ok(path) = item.Path() {
                            let path = PathBuf::from(path.to_string());
                            if path.exists() {
                                out.push(path);
                            }
                        }
                    }
                }
            }
        }
        if inited {
            CoUninitialize();
        }
    }
    out
}

// ---- Drags without CF_HDROP: virtual files (browsers, mail, zip folders) and image data ----

static READING: AtomicBool = AtomicBool::new(false);
static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Materialize a drag that has no CF_HDROP on a worker thread (the hook thread
/// must not block), then publish the files like an Explorer drag.
fn read_virtual_drag(data: &IDataObject) {
    use windows::Win32::System::Com::Marshal::CoMarshalInterThreadInterfaceInStream;
    if READING.swap(true, Ordering::SeqCst) {
        return;
    }
    let Ok(stream) = (unsafe { CoMarshalInterThreadInterfaceInStream(&IDataObject::IID, data) })
    else {
        READING.store(false, Ordering::SeqCst);
        return;
    };
    let raw = stream.into_raw() as usize;
    std::thread::spawn(move || {
        use windows::Win32::System::Com::StructuredStorage::CoGetInterfaceAndReleaseStream;
        use windows::Win32::System::Com::{CoInitializeEx, IStream, COINIT_MULTITHREADED};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            // The call releases the stream itself.
            let stream = std::mem::ManuallyDrop::new(IStream::from_raw(raw as *mut _));
            if let Ok(data) = CoGetInterfaceAndReleaseStream::<_, IDataObject>(&*stream) {
                let dir = std::env::temp_dir().join("passany-drag").join(format!(
                    "{}-{}",
                    now_secs(),
                    SEQ.fetch_add(1, Ordering::Relaxed)
                ));
                let _ = std::fs::remove_dir_all(&dir);
                if std::fs::create_dir_all(&dir).is_ok() {
                    let mut paths = virtual_files(&data, &dir);
                    if paths.is_empty() {
                        paths = image_file(&data, &dir).into_iter().collect();
                    }
                    if !paths.is_empty() {
                        eprintln!("edge: drag of {} saved item(s)", paths.len());
                        *PATHS.lock().unwrap() = Some(paths);
                        crate::input::drag_seen();
                    }
                }
            }
        }
        READING.store(false, Ordering::SeqCst);
    });
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn format_id(name: windows::core::PCWSTR) -> u16 {
    unsafe { windows::Win32::System::DataExchange::RegisterClipboardFormatW(name) as u16 }
}

fn get_bytes(data: &IDataObject, cf: u16, index: i32, limit: u64) -> Option<Vec<u8>> {
    use windows::Win32::System::Com::{IStream, TYMED_ISTREAM};
    use windows::Win32::System::Memory::GlobalSize;
    let fmt = FORMATETC {
        cfFormat: cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: index,
        tymed: (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32,
    };
    unsafe {
        let mut medium = data.GetData(&fmt).ok()?;
        let mut out = Vec::new();
        if medium.tymed == TYMED_ISTREAM.0 as u32 {
            if let Some(stream) = (*medium.u.pstm).as_ref().map(|s: &IStream| s.clone()) {
                let mut buf = vec![0u8; 1 << 20];
                loop {
                    let mut n = 0u32;
                    let hr =
                        stream.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut n));
                    if hr.is_err() || n == 0 {
                        break;
                    }
                    out.extend_from_slice(&buf[..n as usize]);
                    if out.len() as u64 > limit {
                        break;
                    }
                }
            }
        } else if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let global = medium.u.hGlobal;
            let ptr = GlobalLock(global) as *const u8;
            if !ptr.is_null() {
                out.extend_from_slice(std::slice::from_raw_parts(
                    ptr,
                    GlobalSize(global).min(limit as usize),
                ));
                let _ = GlobalUnlock(global);
            }
        }
        ReleaseStgMedium(&mut medium);
        Some(out)
    }
}

/// FileGroupDescriptorW + FileContents, written under dir. Returns the top-level items.
fn virtual_files(data: &IDataObject, dir: &std::path::Path) -> Vec<PathBuf> {
    let Some(group) = get_bytes(data, format_id(w!("FileGroupDescriptorW")), -1, 64 << 20) else {
        return Vec::new();
    };
    let contents = format_id(w!("FileContents"));
    let u32_at = |b: &[u8], o: usize| {
        b.get(o..o + 4)
            .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
    };
    let count = u32_at(&group, 0).unwrap_or(0) as usize;
    const SIZE: usize = 592; // FILEDESCRIPTORW
    let mut top: Vec<PathBuf> = Vec::new();
    for i in 0..count.min(10_000) {
        let Some(d) = group.get(4 + i * SIZE..4 + (i + 1) * SIZE) else {
            break;
        };
        let name: Vec<u16> = d[72..72 + 520]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        let Some(rel) = passany_core::transfer::safe_rel(&String::from_utf16_lossy(&name)) else {
            continue;
        };
        let path = dir.join(&rel);
        let is_dir = u32_at(d, 36).unwrap_or(0) & 0x10 != 0 && u32_at(d, 0).unwrap_or(0) & 0x4 != 0;
        if is_dir {
            let _ = std::fs::create_dir_all(&path);
        } else {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let Some(bytes) = get_bytes(data, contents, i as i32, u64::MAX) else {
                continue;
            };
            let size =
                ((u32_at(d, 64).unwrap_or(0) as u64) << 32) | u32_at(d, 68).unwrap_or(0) as u64;
            let has_size = u32_at(d, 0).unwrap_or(0) & 0x40 != 0;
            let bytes = if has_size && (size as usize) < bytes.len() {
                &bytes[..size as usize]
            } else {
                &bytes[..]
            };
            if std::fs::write(&path, bytes).is_err() {
                continue;
            }
        }
        if let Some(first) = rel.components().next() {
            let first = dir.join(first);
            if !top.contains(&first) {
                top.push(first);
            }
        }
    }
    top
}

/// PNG or DIB image data as Image.png / Image.bmp.
fn image_file(data: &IDataObject, dir: &std::path::Path) -> Option<PathBuf> {
    if let Some(png) =
        get_bytes(data, format_id(w!("PNG")), -1, 512 << 20).filter(|b| b.starts_with(b"\x89PNG"))
    {
        let path = dir.join("Image.png");
        return std::fs::write(&path, png).ok().map(|_| path);
    }
    let dib = get_bytes(data, 17, -1, 512 << 20).or_else(|| get_bytes(data, 8, -1, 512 << 20))?; // CF_DIBV5, CF_DIB
    let u32_at = |o: usize| {
        dib.get(o..o + 4)
            .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
            .unwrap_or(0)
    };
    let header = u32_at(0);
    let bpp = dib
        .get(14..16)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .unwrap_or(0);
    let masks = if u32_at(16) == 3 && header == 40 {
        12
    } else {
        0
    };
    let colors = match u32_at(32) {
        0 if bpp <= 8 => 1u32 << bpp,
        n => n,
    };
    let offset = 14 + header + masks + colors * 4;
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&offset.to_le_bytes());
    bmp.extend_from_slice(&dib);
    let path = dir.join("Image.bmp");
    std::fs::write(&path, bmp).ok().map(|_| path)
}
