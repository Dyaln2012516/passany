// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! macOS backend. The implementation is compiled only on macOS; other hosts
//! get a stub so this crate can sit in the workspace without mixing in
//! foreign window-system code.

#[cfg(target_os = "macos")]
mod drop;
#[cfg(target_os = "macos")]
mod input;
#[cfg(target_os = "macos")]
mod keys;
#[cfg(target_os = "macos")]
mod pasteboard;
#[cfg(target_os = "macos")]
mod tray;

#[cfg(target_os = "macos")]
pub use input::{nics, open, open_permission_settings, permission_status, prepare_capture, Host};
#[cfg(target_os = "macos")]
pub use tray::{
    activate_app, become_accessory, mark_tray_template, menu_bar_dark, set_tray_template,
};

#[cfg(not(target_os = "macos"))]
pub use stub::{
    activate_app, become_accessory, mark_tray_template, nics, open, open_permission_settings,
    permission_status, Host,
};

#[cfg(not(target_os = "macos"))]
mod stub {
    use std::sync::mpsc;
    use std::sync::Arc;

    use passany_core::{Apply, Backend, LocalEv, PasteSlot};

    pub struct Host {
        pub backend: Box<dyn Backend>,
        pub paste_rx: mpsc::Receiver<u64>,
        pub paste_slot: Arc<PasteSlot>,
        pub note: String,
        pub permissions_ok: bool,
    }

    struct Idle;
    impl Backend for Idle {
        fn screens(&mut self) -> Vec<passany_core::ScreenInfo> {
            Vec::new()
        }
        fn poll(&mut self, wait: std::time::Duration) -> Vec<LocalEv> {
            std::thread::sleep(wait.min(std::time::Duration::from_millis(20)));
            Vec::new()
        }
        fn apply(&mut self, _: Apply) {}
        fn permissions(&self) -> String {
            "macOS backend".into()
        }
    }

    pub fn open() -> Host {
        let (tx, paste_rx) = mpsc::channel();
        drop(tx);
        Host {
            backend: Box::new(Idle),
            paste_rx,
            paste_slot: Arc::new(PasteSlot::default()),
            note: "not macOS".into(),
            permissions_ok: true,
        }
    }

    pub fn activate_app() {}

    pub fn become_accessory() {}

    pub fn mark_tray_template() {}
    #[allow(dead_code)]
    pub fn set_tray_template(_on: bool) {}
    #[allow(dead_code)]
    pub fn menu_bar_dark() -> bool {
        false
    }

    pub fn nics() -> Vec<passany_core::Nic> {
        Vec::new()
    }

    pub fn permission_status() -> (bool, String) {
        (true, String::new())
    }

    pub fn open_permission_settings() {}
}
