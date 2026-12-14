// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use passany_core::keys::{
    HID_1, HID_A, HID_BACKSPACE, HID_DOWN, HID_ENTER, HID_ESCAPE, HID_F1, HID_LALT, HID_LCTRL,
    HID_LEFT, HID_LSHIFT, HID_LSUPER, HID_RALT, HID_RCTRL, HID_RIGHT, HID_RSHIFT, HID_RSUPER,
    HID_SPACE, HID_TAB, HID_UP,
};

/// macOS virtual keycode, HID usage.
const PAIRS: &[(u16, u16)] = &[
    (0x00, HID_A),
    (0x01, HID_A + 18),
    (0x02, HID_A + 3),
    (0x03, HID_A + 5),
    (0x04, HID_A + 7),
    (0x05, HID_A + 6),
    (0x06, HID_A + 25),
    (0x07, HID_A + 23),
    (0x08, HID_A + 2),
    (0x09, HID_A + 21),
    (0x0b, HID_A + 1),
    (0x0c, HID_A + 16),
    (0x0d, HID_A + 22),
    (0x0e, HID_A + 4),
    (0x0f, HID_A + 17),
    (0x10, HID_A + 24),
    (0x11, HID_A + 19),
    (0x1f, HID_A + 14),
    (0x20, HID_A + 20),
    (0x22, HID_A + 8),
    (0x23, HID_A + 15),
    (0x25, HID_A + 11),
    (0x26, HID_A + 9),
    (0x28, HID_A + 10),
    (0x2d, HID_A + 13),
    (0x2e, HID_A + 12),
    (0x24, HID_ENTER),
    (0x30, HID_TAB),
    (0x31, HID_SPACE),
    (0x33, HID_BACKSPACE),
    (0x35, HID_ESCAPE),
    (0x37, HID_LSUPER),
    (0x36, HID_RSUPER),
    (0x38, HID_LSHIFT),
    (0x3c, HID_RSHIFT),
    (0x3a, HID_LALT),
    (0x3d, HID_RALT),
    (0x3b, HID_LCTRL),
    (0x3e, HID_RCTRL),
    (0x7e, HID_UP),
    (0x7d, HID_DOWN),
    (0x7b, HID_LEFT),
    (0x7c, HID_RIGHT),
    (0x7a, HID_F1),
    (0x78, HID_F1 + 1),
    (0x63, HID_F1 + 2),
    (0x76, HID_F1 + 3),
    (0x60, HID_F1 + 4),
    (0x61, HID_F1 + 5),
    (0x62, HID_F1 + 6),
    (0x64, HID_F1 + 7),
    (0x65, HID_F1 + 8),
    (0x6d, HID_F1 + 9),
    (0x67, HID_F1 + 10),
    (0x6f, HID_F1 + 11),
    (0x12, HID_1),
    (0x13, HID_1 + 1),
    (0x14, HID_1 + 2),
    (0x15, HID_1 + 3),
    (0x17, HID_1 + 4),
    (0x16, HID_1 + 5),
    (0x1a, HID_1 + 6),
    (0x1c, HID_1 + 7),
    (0x19, HID_1 + 8),
    (0x1d, 0x27),
    (0x1b, 0x2d),
    (0x18, 0x2e),
    (0x21, 0x2f),
    (0x1e, 0x30),
    (0x2a, 0x31),
    (0x29, 0x33),
    (0x27, 0x34),
    (0x32, 0x35),
    (0x2b, 0x36),
    (0x2f, 0x37),
    (0x2c, 0x38),
    (0x39, 0x39),
    (0x72, 0x49),
    (0x73, 0x4a),
    (0x74, 0x4b),
    (0x75, 0x4c),
    (0x77, 0x4d),
    (0x79, 0x4e),
    (0x47, 0x53),
    (0x4b, 0x54),
    (0x43, 0x55),
    (0x4e, 0x56),
    (0x45, 0x57),
    (0x4c, 0x58),
    (0x53, 0x59),
    (0x54, 0x5a),
    (0x55, 0x5b),
    (0x56, 0x5c),
    (0x57, 0x5d),
    (0x58, 0x5e),
    (0x59, 0x5f),
    (0x5b, 0x60),
    (0x5c, 0x61),
    (0x52, 0x62),
    (0x41, 0x63),
    (0x0a, 0x64),
    (0x6e, 0x65),
    (0x51, 0x67),
    (0x69, 0x68),
    (0x6b, 0x69),
    (0x71, 0x6a),
    (0x6a, 0x6b),
    (0x40, 0x6c),
    (0x4f, 0x6d),
    (0x50, 0x6e),
    (0x5a, 0x6f),
    (0x5e, 0x87),
    (0x5d, 0x89),
    (0x68, 0x90),
    (0x66, 0x91),
];

/// Device-dependent flag bit (left/right) for a modifier keycode, so a
/// FlagsChanged event can tell press from release.
pub fn mod_bit(code: u16) -> Option<u64> {
    Some(match code {
        0x3b => 0x0001,
        0x38 => 0x0002,
        0x3c => 0x0004,
        0x37 => 0x0008,
        0x36 => 0x0010,
        0x3a => 0x0020,
        0x3d => 0x0040,
        0x3e => 0x2000,
        _ => return None,
    })
}

/// Press or release from a FlagsChanged event. Uses the left/right bit when the
/// source sets one (hardware does); synthetic events may carry only the generic mask.
pub fn mod_down(code: u16, flags: u64) -> Option<bool> {
    let (bit, mask) = (mod_bit(code)?, mod_mask(code)?);
    let family = PAIRS
        .iter()
        .filter(|(c, _)| mod_mask(*c) == Some(mask))
        .filter_map(|(c, _)| mod_bit(*c))
        .fold(0, |a, b| a | b);
    Some(flags & bit != 0 || (flags & family == 0 && flags & mask != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_changed_press_and_release() {
        assert_eq!(mod_down(0x37, 0x0010_0008), Some(true));
        assert_eq!(mod_down(0x37, 0x0010_0010), Some(false)); // right Cmd still held
        assert_eq!(mod_down(0x37, 0x0010_0000), Some(true)); // synthetic, generic only
        assert_eq!(mod_down(0x37, 0x100), Some(false));
        assert_eq!(mod_down(0x00, 0), None);
        for (mac, hid) in PAIRS {
            assert_eq!(mac_from_hid(*hid), Some(*mac), "{mac:#x}");
        }
    }
}

/// Generic CGEventFlags mask for a modifier keycode.
pub fn mod_mask(code: u16) -> Option<u64> {
    Some(match code {
        0x38 | 0x3c => 0x0002_0000,
        0x3b | 0x3e => 0x0004_0000,
        0x3a | 0x3d => 0x0008_0000,
        0x37 | 0x36 => 0x0010_0000,
        _ => return None,
    })
}

pub fn hid_from_mac(code: u16) -> Option<u16> {
    PAIRS
        .iter()
        .find(|(mac, _)| *mac == code)
        .map(|(_, hid)| *hid)
}

pub fn mac_from_hid(hid: u16) -> Option<u16> {
    PAIRS.iter().find(|(_, h)| *h == hid).map(|(mac, _)| *mac)
}
