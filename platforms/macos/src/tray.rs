// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Menu-bar helpers AppKit needs that Slint's tray doesn't expose.
use objc::runtime::{Object, BOOL, NO, YES};
use objc::{class, msg_send, sel, sel_impl};

/// Run as a menu-bar agent: no Dock icon. LSUIElement covers packaged apps;
/// this also covers `cargo run` and keeps the policy set if AppKit resets it.
pub fn become_accessory() {
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        // NSApplicationActivationPolicyAccessory = 1
        let _: BOOL = msg_send![app, setActivationPolicy: 1i64];
    }
}

/// Bring the app (and its window) to the front. Needed because the app has no Dock icon.
pub fn activate_app() {
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, activateIgnoringOtherApps: YES];
    }
}

/// Mark the status-bar button image as a template so macOS tints it for light/dark mode.
pub fn mark_tray_template() {
    set_tray_template(true);
}

/// Template on for the plain glyph; off while the red transfer dot shows,
/// since a template image would tint the dot too.
pub fn set_tray_template(on: bool) {
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let windows: *mut Object = msg_send![app, windows];
        let count: usize = msg_send![windows, count];
        for i in 0..count {
            let win: *mut Object = msg_send![windows, objectAtIndex: i];
            let cls: *mut Object = msg_send![win, className];
            let utf8: *const std::os::raw::c_char = msg_send![cls, UTF8String];
            if utf8.is_null()
                || !std::ffi::CStr::from_ptr(utf8)
                    .to_string_lossy()
                    .contains("StatusBar")
            {
                continue;
            }
            let view: *mut Object = msg_send![win, contentView];
            template_in(view, on);
        }
    }
}

unsafe fn template_in(view: *mut Object, on: bool) {
    if view.is_null() {
        return;
    }
    let is_button: BOOL = msg_send![view, isKindOfClass: class!(NSButton)];
    if is_button == YES {
        let image: *mut Object = msg_send![view, image];
        if !image.is_null() {
            let flag: BOOL = if on { YES } else { NO };
            let _: () = msg_send![image, setTemplate: flag];
        }
    }
    let subs: *mut Object = msg_send![view, subviews];
    let n: usize = msg_send![subs, count];
    for i in 0..n {
        let sub: *mut Object = msg_send![subs, objectAtIndex: i];
        template_in(sub, on);
    }
}

/// Whether the menu bar is drawn dark, so a non-template icon can pick a
/// glyph colour that still shows.
pub fn menu_bar_dark() -> bool {
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let look: *mut Object = msg_send![app, effectiveAppearance];
        if look.is_null() {
            return false;
        }
        let name: *mut Object = msg_send![look, name];
        if name.is_null() {
            return false;
        }
        let utf8: *const std::os::raw::c_char = msg_send![name, UTF8String];
        !utf8.is_null()
            && std::ffi::CStr::from_ptr(utf8)
                .to_string_lossy()
                .contains("Dark")
    }
}
