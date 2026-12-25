// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

#![cfg(target_os = "linux")]

mod keys;
mod screens;
mod uinput;
mod wayland;
mod wlclip;
mod x11;

use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;

use passany_core::{Apply, Backend, LocalEv, Nic, PasteSlot, ScreenInfo};

pub struct Host {
    pub backend: Box<dyn Backend>,
    pub paste_rx: mpsc::Receiver<u64>,
    pub paste_slot: Arc<PasteSlot>,
    pub note: String,
    pub permissions_ok: bool,
}

enum Session {
    Wayland,
    X11,
    Headless,
}

fn session() -> Session {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    let kind = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    if wayland || kind == "wayland" {
        Session::Wayland
    } else if x11 || kind == "x11" {
        Session::X11
    } else {
        Session::Headless
    }
}

pub fn nics() -> Vec<Nic> {
    let mut out = Vec::new();
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null() && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr));
                if !ip.is_loopback() {
                    let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                    let wired = !screens::wireless(&name);
                    out.push(Nic {
                        name,
                        ip: IpAddr::V4(ip),
                        wired,
                    });
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(head);
    }
    out.sort_by_key(|n| {
        if n.wired && (n.name.starts_with("en") || n.name.starts_with("eth")) {
            0
        } else {
            1
        }
    });
    out
}

pub fn open() -> Host {
    let slot = Arc::new(PasteSlot::default());
    let (tx, rx) = mpsc::channel();
    let (backend, note): (Box<dyn Backend>, String) = match session() {
        Session::X11 => match x11::X11::open(slot.clone(), tx.clone()) {
            Ok(backend) => (Box::new(backend), "X11".into()),
            Err(err) => plain(err, slot.clone()),
        },
        Session::Wayland => (
            Box::new(wayland::Wayland::open(slot.clone(), tx.clone())),
            "Wayland".into(),
        ),
        Session::Headless => plain("no DISPLAY or WAYLAND_DISPLAY".into(), slot.clone()),
    };
    // `tx` stays alive when a backend cloned it. Drop the spare so a headless
    // host does not look like a pending paste.
    drop(tx);
    Host {
        backend,
        paste_rx: rx,
        paste_slot: slot,
        note,
        permissions_ok: true,
    }
}

fn plain(note: String, _slot: Arc<PasteSlot>) -> (Box<dyn Backend>, String) {
    (
        Box::new(Idle {
            screens: screens::drm_screens(),
        }),
        note,
    )
}

struct Idle {
    screens: Vec<ScreenInfo>,
}

impl Backend for Idle {
    fn screens(&mut self) -> Vec<ScreenInfo> {
        self.screens.clone()
    }
    fn poll(&mut self, wait: std::time::Duration) -> Vec<LocalEv> {
        std::thread::sleep(wait.min(std::time::Duration::from_millis(50)));
        Vec::new()
    }
    fn apply(&mut self, _: Apply) {}
    fn permissions(&self) -> String {
        "Linux backend is idle until a Wayland or X11 session is available".into()
    }
}

#[allow(dead_code)]
fn _keep(tx: Sender<u64>) {
    let _ = tx;
}
