// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Foundation::{LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{ITaskbarList, ShellExecuteW, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallWindowProcW, EnumWindows, GetWindowLongPtrW, GetWindowLongW,
    GetWindowTextW, GetWindowThreadProcessId, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowLongW, SetWindowPos, ShowWindow, GWLP_WNDPROC, GWL_EXSTYLE, GWL_STYLE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE,
    SW_SHOWNORMAL, WM_SIZE, WM_SYSCOMMAND, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
};

use std::sync::atomic::{AtomicIsize, Ordering};

/// Re-launch this process elevated so hooks and SendInput reach UAC secure desktops.
/// The same binary is the helper; pass `--elevated`.
pub fn relaunch_elevated() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = wide(&exe);
    let params = wide(Path::new("--elevated"));
    let code = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(exe.as_ptr()),
            PCWSTR(params.as_ptr()),
            None,
            SW_SHOWNORMAL,
        )
    };
    if (code.0 as isize) <= 32 {
        Err(format!("ShellExecuteW returned {}", code.0 as isize))
    } else {
        Ok(())
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

// WS_EX_TOOLWINDOW hides the taskbar button, but it also turns the caption into a
// tool-window caption: no title icon, and no minimize or maximize buttons.
// Keep the normal caption and drop only the taskbar tab.
fn apply_skip(hwnd: HWND) {
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let cleared = ex & !(WS_EX_TOOLWINDOW.0 as i32);
        if cleared != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, cleared);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        let with_boxes = style | WS_MINIMIZEBOX.0 as i32 | WS_MAXIMIZEBOX.0 as i32;
        if with_boxes != style {
            SetWindowLongW(hwnd, GWL_STYLE, with_boxes);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        hook_minimize(hwnd);
        delete_tab(hwnd);
    }
}

static OLD_PROC: AtomicIsize = AtomicIsize::new(0);
static HOOKED: AtomicIsize = AtomicIsize::new(0);

const SC_MINIMIZE: usize = 0xF020;
const SIZE_MINIMIZED: usize = 1;

unsafe fn hook_minimize(hwnd: HWND) {
    let id = hwnd.0 as isize;
    if HOOKED.load(Ordering::SeqCst) == id {
        return;
    }
    let prev = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
    if prev == 0 {
        return;
    }
    OLD_PROC.store(prev, Ordering::SeqCst);
    let set = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, minimize_proc as *const () as isize);
    if set != 0 {
        HOOKED.store(id, Ordering::SeqCst);
    }
}

// Minimize hides to the tray. There is no taskbar button to restore from.
unsafe extern "system" fn minimize_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_SYSCOMMAND && (wparam.0 & 0xFFF0) == SC_MINIMIZE {
        let _ = ShowWindow(hwnd, SW_HIDE);
        return LRESULT(0);
    }
    let old = OLD_PROC.load(Ordering::SeqCst);
    let prev: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
        std::mem::transmute(old);
    let result = CallWindowProcW(Some(prev), hwnd, msg, wparam, lparam);
    if msg == WM_SIZE && wparam.0 == SIZE_MINIMIZED {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    result
}

unsafe fn delete_tab(hwnd: HWND) {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    if let Ok(taskbar) =
        CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
    {
        let _ = taskbar.HrInit();
        let _ = taskbar.DeleteTab(hwnd);
    }
}

/// Keep this window off the taskbar. Prefer the process's own HWND from winit.
pub fn skip_taskbar(hwnd: isize) {
    if hwnd != 0 {
        apply_skip(HWND(hwnd as *mut _));
        return;
    }
    skip_taskbar_this_process();
}

/// Fallback: only windows that belong to this process (never another app's title).
/// Includes hidden windows so a later Show cannot leave an APPWINDOW style behind.
pub fn skip_taskbar_this_process() {
    let pid = unsafe { GetCurrentProcessId() };
    unsafe {
        let _ = EnumWindows(Some(enum_skip_cb), LPARAM(pid as isize));
    }
}

/// Raise the existing PassAny window when a second launch is attempted.
pub fn activate_existing_window() -> bool {
    let mut found = false;
    unsafe {
        let _ = EnumWindows(
            Some(enum_activate_cb),
            LPARAM((&mut found as *mut bool).cast::<()>() as isize),
        );
    }
    found
}

unsafe extern "system" fn enum_activate_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let mut buf = [0u16; 64];
    let n = GetWindowTextW(hwnd, &mut buf);
    if n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == "PassAny" {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        *(lparam.0 as *mut bool) = true;
        return BOOL(0);
    }
    BOOL(1)
}

unsafe extern "system" fn enum_skip_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let want = lparam.0 as u32;
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != want {
        return BOOL(1);
    }
    let mut buf = [0u16; 64];
    let n = GetWindowTextW(hwnd, &mut buf);
    if n > 0 {
        let title = String::from_utf16_lossy(&buf[..n as usize]);
        if title == "PassAny" {
            apply_skip(hwnd);
            return BOOL(0); // stop
        }
    }
    BOOL(1)
}
