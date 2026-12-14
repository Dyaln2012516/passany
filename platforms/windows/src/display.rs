// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::sync::Mutex;

use passany_core::ScreenInfo;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

pub fn screens() -> Vec<ScreenInfo> {
    let found = Mutex::new(Vec::new());
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(mon), LPARAM(&found as *const _ as isize));
    }
    found.into_inner().unwrap_or_default()
}

unsafe extern "system" fn mon(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> windows::core::BOOL {
    let found = &*(data.0 as *const Mutex<Vec<ScreenInfo>>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
        let rect = info.monitorInfo.rcMonitor;
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let mut list = found.lock().unwrap();
        let index = list.len() as u8;
        list.push(ScreenInfo {
            index,
            x: rect.left,
            y: rect.top,
            width: (rect.right - rect.left) as u32,
            height: (rect.bottom - rect.top) as u32,
            dpi: dpi_x as f32,
            name: format!("monitor-{index}"),
        });
    }
    windows::core::BOOL(1)
}
