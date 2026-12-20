// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Windows backend. Implementation files are compiled only on Windows.

#[cfg(target_os = "windows")]
mod clipboard;
#[cfg(target_os = "windows")]
mod display;
#[cfg(target_os = "windows")]
mod drag;
mod firewall;
#[cfg(target_os = "windows")]
mod helper;
#[cfg(target_os = "windows")]
mod input;
#[cfg(target_os = "windows")]
mod keys;

#[cfg(target_os = "windows")]
pub use firewall::{open_permission_settings, permission_status};
#[cfg(target_os = "windows")]
pub use helper::{
    activate_existing_window, relaunch_elevated, skip_taskbar, skip_taskbar_this_process,
};
#[cfg(target_os = "windows")]
pub use input::{nics, open, Host};

#[cfg(not(target_os = "windows"))]
pub use stub::{
    activate_existing_window, nics, open, open_permission_settings, permission_status,
    skip_taskbar, skip_taskbar_this_process, Host,
};

#[cfg(not(target_os = "windows"))]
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
            "Windows backend".into()
        }
    }

    pub fn open() -> Host {
        let (tx, paste_rx) = mpsc::channel();
        drop(tx);
        Host {
            backend: Box::new(Idle),
            paste_rx,
            paste_slot: Arc::new(PasteSlot::default()),
            note: "not Windows".into(),
            permissions_ok: true,
        }
    }

    pub fn nics() -> Vec<passany_core::Nic> {
        Vec::new()
    }

    pub fn permission_status() -> (bool, String) {
        (true, String::new())
    }

    pub fn open_permission_settings() {}

    pub fn skip_taskbar(_hwnd: isize) {}

    pub fn skip_taskbar_this_process() {}

    pub fn activate_existing_window() -> bool {
        false
    }
}
