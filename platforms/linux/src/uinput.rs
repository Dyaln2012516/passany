// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsRawFd;

use crate::keys::evdev_from_hid;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_WHEEL: u16 = 8;
const SYN_REPORT: u16 = 0;
const BUS_VIRTUAL: u16 = 0x06;

fn iow(nr: u64, size: u64) -> libc::c_ulong {
    ((1 << 30) | (size << 16) | ((b'U' as u64) << 8) | nr) as libc::c_ulong
}

fn io(nr: u64) -> libc::c_ulong {
    (((b'U' as u64) << 8) | nr) as libc::c_ulong
}

/// Virtual keyboard and pointer used when the remote-desktop portal is unavailable.
pub struct UInput {
    file: std::fs::File,
}

impl UInput {
    pub fn open() -> Result<Self, String> {
        let file = OpenOptions::new()
            .write(true)
            .open("/dev/uinput")
            .map_err(|e| format!("uinput: {e}"))?;
        unsafe {
            set(&file, iow(100, 4), EV_KEY as i32)?;
            set(&file, iow(100, 4), EV_REL as i32)?;
            set(&file, iow(100, 4), EV_SYN as i32)?;
            set(&file, iow(102, 4), REL_X as i32)?;
            set(&file, iow(102, 4), REL_Y as i32)?;
            set(&file, iow(102, 4), REL_WHEEL as i32)?;
            for code in 1..248 {
                let _ = set(&file, iow(101, 4), code);
            }
            let mut setup: libc::uinput_setup = std::mem::zeroed();
            setup.id.bustype = BUS_VIRTUAL;
            setup.id.vendor = 0x1234;
            setup.id.product = 0x5678;
            for (i, byte) in b"passany".iter().enumerate() {
                setup.name[i] = *byte as libc::c_char;
            }
            let setup_req = iow(3, std::mem::size_of::<libc::uinput_setup>() as u64);
            if libc::ioctl(file.as_raw_fd(), setup_req, &setup) < 0 {
                return Err(format!("UI_DEV_SETUP: {}", std::io::Error::last_os_error()));
            }
            if libc::ioctl(file.as_raw_fd(), io(1)) < 0 {
                return Err(format!(
                    "UI_DEV_CREATE: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        Ok(Self { file })
    }

    pub fn key(&mut self, hid: u16, down: bool) {
        let Some(code) = evdev_from_hid(hid) else {
            return;
        };
        self.emit(EV_KEY, code, if down { 1 } else { 0 });
        self.emit(EV_SYN, SYN_REPORT, 0);
    }

    pub fn rel(&mut self, dx: i32, dy: i32) {
        if dx != 0 {
            self.emit(EV_REL, REL_X, dx);
        }
        if dy != 0 {
            self.emit(EV_REL, REL_Y, dy);
        }
        self.emit(EV_SYN, SYN_REPORT, 0);
    }

    pub fn wheel(&mut self, steps: i32) {
        if steps != 0 {
            self.emit(EV_REL, REL_WHEEL, steps);
            self.emit(EV_SYN, SYN_REPORT, 0);
        }
    }

    pub fn button(&mut self, button: u8, down: bool) {
        let code = match button {
            0 => 0x110, // BTN_LEFT
            1 => 0x112, // BTN_MIDDLE
            _ => 0x111, // BTN_RIGHT
        };
        self.emit(EV_KEY, code, if down { 1 } else { 0 });
        self.emit(EV_SYN, SYN_REPORT, 0);
    }

    fn emit(&mut self, type_: u16, code: u16, value: i32) {
        let ev = libc::input_event {
            time: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            type_,
            code,
            value,
        };
        let bytes = unsafe {
            std::slice::from_raw_parts(
                &ev as *const libc::input_event as *const u8,
                std::mem::size_of::<libc::input_event>(),
            )
        };
        let _ = self.file.write_all(bytes);
    }
}

impl Drop for UInput {
    fn drop(&mut self) {
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), io(2));
        }
    }
}

unsafe fn set(file: &std::fs::File, req: libc::c_ulong, value: i32) -> Result<(), String> {
    if libc::ioctl(file.as_raw_fd(), req, value) < 0 {
        Err(format!("uinput ioctl: {}", std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}
