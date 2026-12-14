// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use passany_core::keys::{
    HID_1, HID_A, HID_BACKSPACE, HID_DOWN, HID_ENTER, HID_ESCAPE, HID_F1, HID_LALT, HID_LCTRL,
    HID_LEFT, HID_LSHIFT, HID_LSUPER, HID_RALT, HID_RCTRL, HID_RIGHT, HID_RSHIFT, HID_RSUPER,
    HID_SPACE, HID_TAB, HID_UP,
};

/// evdev code, HID usage. Letters are alphabetical on the HID side.
const PAIRS: &[(u16, u16)] = &[
    (1, HID_ESCAPE),
    (14, HID_BACKSPACE),
    (15, HID_TAB),
    (28, HID_ENTER),
    (29, HID_LCTRL),
    (42, HID_LSHIFT),
    (54, HID_RSHIFT),
    (56, HID_LALT),
    (57, HID_SPACE),
    (97, HID_RCTRL),
    (100, HID_RALT),
    (103, HID_UP),
    (105, HID_LEFT),
    (106, HID_RIGHT),
    (108, HID_DOWN),
    (125, HID_LSUPER),
    (126, HID_RSUPER),
    (16, HID_A + (b'q' - b'a') as u16),
    (17, HID_A + (b'w' - b'a') as u16),
    (18, HID_A + (b'e' - b'a') as u16),
    (19, HID_A + (b'r' - b'a') as u16),
    (20, HID_A + (b't' - b'a') as u16),
    (21, HID_A + (b'y' - b'a') as u16),
    (22, HID_A + (b'u' - b'a') as u16),
    (23, HID_A + (b'i' - b'a') as u16),
    (24, HID_A + (b'o' - b'a') as u16),
    (25, HID_A + (b'p' - b'a') as u16),
    (30, HID_A),
    (31, HID_A + 18),
    (32, HID_A + 3),
    (33, HID_A + 5),
    (34, HID_A + 6),
    (35, HID_A + 7),
    (36, HID_A + 9),
    (37, HID_A + 10),
    (38, HID_A + 11),
    (44, HID_A + 25),
    (45, HID_A + 23),
    (46, HID_A + 2),
    (47, HID_A + 21),
    (48, HID_A + 1),
    (49, HID_A + 13),
    (50, HID_A + 12),
];

pub fn hid_from_evdev(code: u16) -> Option<u16> {
    if (2..11).contains(&code) {
        return Some(HID_1 + code - 2);
    }
    if code == 11 {
        return Some(0x27);
    }
    if (59..69).contains(&code) {
        return Some(HID_F1 + code - 59);
    }
    if code == 87 {
        return Some(HID_F1 + 10);
    }
    if code == 88 {
        return Some(HID_F1 + 11);
    }
    PAIRS
        .iter()
        .find(|(ev, _)| *ev == code)
        .map(|(_, hid)| *hid)
}

pub fn evdev_from_hid(hid: u16) -> Option<u16> {
    if (HID_1..HID_1 + 9).contains(&hid) {
        return Some(2 + hid - HID_1);
    }
    if hid == 0x27 {
        return Some(11);
    }
    if (HID_F1..HID_F1 + 10).contains(&hid) {
        return Some(59 + hid - HID_F1);
    }
    if hid == HID_F1 + 10 {
        return Some(87);
    }
    if hid == HID_F1 + 11 {
        return Some(88);
    }
    PAIRS.iter().find(|(_, h)| *h == hid).map(|(ev, _)| *ev)
}

/// X keycodes on Linux are evdev + 8.
pub fn xcode_from_hid(hid: u16) -> Option<u8> {
    let ev = evdev_from_hid(hid)?;
    u8::try_from(ev + 8).ok()
}

pub fn hid_from_xcode(code: u32) -> Option<u16> {
    let ev = code.checked_sub(8)? as u16;
    hid_from_evdev(ev)
}
