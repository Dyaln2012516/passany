// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeSet;

use crate::proto::OsKind;

pub const MOD_CTRL: u8 = 1;
pub const MOD_ALT: u8 = 2;
pub const MOD_SHIFT: u8 = 4;
pub const MOD_SUPER: u8 = 8;

pub const HID_A: u16 = 0x04;
pub const HID_1: u16 = 0x1e;
pub const HID_ENTER: u16 = 0x28;
pub const HID_ESCAPE: u16 = 0x29;
pub const HID_BACKSPACE: u16 = 0x2a;
pub const HID_TAB: u16 = 0x2b;
pub const HID_SPACE: u16 = 0x2c;
pub const HID_F1: u16 = 0x3a;
pub const HID_RIGHT: u16 = 0x4f;
pub const HID_LEFT: u16 = 0x50;
pub const HID_DOWN: u16 = 0x51;
pub const HID_UP: u16 = 0x52;
pub const HID_LCTRL: u16 = 0xe0;
pub const HID_LSHIFT: u16 = 0xe1;
pub const HID_LALT: u16 = 0xe2;
pub const HID_LSUPER: u16 = 0xe3;
pub const HID_RCTRL: u16 = 0xe4;
pub const HID_RSHIFT: u16 = 0xe5;
pub const HID_RALT: u16 = 0xe6;
pub const HID_RSUPER: u16 = 0xe7;

/// Map macOS Command/Option onto Ctrl/Alt/Win when crossing to Windows or Linux.
/// Command ↔ Ctrl and Ctrl ↔ Win. Option stays Alt. Pass-through when `enabled` is false.
pub fn map_mods(mods: u8, from: OsKind, to: OsKind, enabled: bool) -> u8 {
    if !enabled || from == to || !crosses_mac(from, to) {
        return mods;
    }
    swap_ctrl_super(mods)
}

pub fn map_hid(hid: u16, from: OsKind, to: OsKind, enabled: bool) -> u16 {
    if !enabled || from == to || !crosses_mac(from, to) {
        return hid;
    }
    match hid {
        HID_LCTRL => HID_LSUPER,
        HID_RCTRL => HID_RSUPER,
        HID_LSUPER => HID_LCTRL,
        HID_RSUPER => HID_RCTRL,
        _ => hid,
    }
}

fn crosses_mac(from: OsKind, to: OsKind) -> bool {
    (from == OsKind::Mac) != (to == OsKind::Mac)
}

fn swap_ctrl_super(mods: u8) -> u8 {
    let ctrl = mods & MOD_CTRL != 0;
    let super_ = mods & MOD_SUPER != 0;
    let mut out = mods & !(MOD_CTRL | MOD_SUPER);
    if ctrl {
        out |= MOD_SUPER;
    }
    if super_ {
        out |= MOD_CTRL;
    }
    out
}

/// Ctrl+Alt+Shift+Escape. Uses Control, not Command, on every OS.
pub fn is_emergency(hid: u16, mods: u8) -> bool {
    hid == HID_ESCAPE && mods & MOD_CTRL != 0 && mods & MOD_ALT != 0 && mods & MOD_SHIFT != 0
}

/// Fold one Windows virtual-key event into the modifier mask the hook tracks
/// itself. `GetAsyncKeyState` stays at zero for keys the low-level hook swallowed.
pub fn track_vk_mod(mods: u8, vk: u16, down: bool) -> u8 {
    let bit = match vk {
        0x10 | 0xA0 | 0xA1 => MOD_SHIFT, // VK_SHIFT, VK_LSHIFT, VK_RSHIFT
        0x11 | 0xA2 | 0xA3 => MOD_CTRL,  // VK_CONTROL, VK_LCONTROL, VK_RCONTROL
        0x12 | 0xA4 | 0xA5 => MOD_ALT,   // VK_MENU, VK_LMENU, VK_RMENU
        0x5B | 0x5C => MOD_SUPER,        // VK_LWIN, VK_RWIN
        _ => return mods,
    };
    if down {
        mods | bit
    } else {
        mods & !bit
    }
}

/// Pause, or Ctrl+Break (`VK_CANCEL`).
pub fn is_pause_vk(vk: u16) -> bool {
    vk == 0x13 || vk == 0x03
}

/// Emergency release from hook state. `async_mods` is what `GetAsyncKeyState`
/// reports; it is zero while capture swallows the modifier downs, so `hook_mods`
/// has to carry Ctrl, Alt, and Shift on its own. Pause/Break is a second chord.
pub fn emergency_hotkey(
    hid: Option<u16>,
    vk: u16,
    down: bool,
    hook_mods: u8,
    async_mods: u8,
) -> bool {
    if !down {
        return false;
    }
    if is_pause_vk(vk) {
        return true;
    }
    hid.is_some_and(|hid| is_emergency(hid, hook_mods | async_mods))
}

/// Ctrl/Cmd+Alt+1..=9 → zero-based device index.
pub fn focus_hotkey(hid: u16, mods: u8, os: OsKind) -> Option<u8> {
    let primary = if os == OsKind::Mac {
        MOD_SUPER
    } else {
        MOD_CTRL
    };
    if mods & primary == 0 || mods & MOD_ALT == 0 {
        return None;
    }
    if (HID_1..HID_1 + 9).contains(&hid) {
        Some((hid - HID_1) as u8)
    } else {
        None
    }
}

#[derive(Clone, Debug, Default)]
pub struct Pressed {
    keys: BTreeSet<u16>,
}

impl Pressed {
    pub fn set(&mut self, hid: u16, down: bool) {
        if down {
            self.keys.insert(hid);
        } else {
            self.keys.remove(&hid);
        }
    }

    pub fn release_all(&mut self) -> Vec<u16> {
        let v: Vec<_> = self.keys.iter().copied().collect();
        self.keys.clear();
        v
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_maps_to_ctrl_and_can_be_disabled() {
        let mods = MOD_SUPER | MOD_ALT;
        let mapped = map_mods(mods, OsKind::Mac, OsKind::Windows, true);
        assert_eq!(mapped & MOD_CTRL, MOD_CTRL);
        assert_eq!(mapped & MOD_ALT, MOD_ALT);
        assert_eq!(mapped & MOD_SUPER, 0);
        assert_eq!(
            map_hid(HID_LSUPER, OsKind::Mac, OsKind::Linux, true),
            HID_LCTRL
        );
        assert_eq!(
            map_hid(HID_LCTRL, OsKind::Windows, OsKind::Mac, true),
            HID_LSUPER
        );
        assert_eq!(map_mods(mods, OsKind::Mac, OsKind::Windows, false), mods);
        assert_eq!(map_mods(mods, OsKind::Windows, OsKind::Linux, true), mods);
    }

    #[test]
    fn hotkey_and_emergency() {
        assert_eq!(
            focus_hotkey(HID_1, MOD_CTRL | MOD_ALT, OsKind::Linux),
            Some(0)
        );
        assert_eq!(
            focus_hotkey(HID_1 + 8, MOD_SUPER | MOD_ALT, OsKind::Mac),
            Some(8)
        );
        assert_eq!(
            focus_hotkey(HID_1, MOD_SUPER | MOD_ALT, OsKind::Windows),
            None
        );
        assert!(is_emergency(HID_ESCAPE, MOD_CTRL | MOD_ALT | MOD_SHIFT));
        assert!(!is_emergency(HID_ESCAPE, MOD_SUPER | MOD_ALT | MOD_SHIFT));
    }

    #[test]
    fn emergency_tracks_hook_modifiers_when_async_state_is_zero() {
        let mut hook = 0u8;
        hook = track_vk_mod(hook, 0xA2, true); // VK_LCONTROL
        hook = track_vk_mod(hook, 0xA4, true); // VK_LMENU
        hook = track_vk_mod(hook, 0xA0, true); // VK_LSHIFT
                                               // The hook swallowed those downs, so GetAsyncKeyState still reads 0.
        assert_eq!(hook, MOD_CTRL | MOD_ALT | MOD_SHIFT);
        assert!(emergency_hotkey(Some(HID_ESCAPE), 0x1B, true, hook, 0));
        assert!(!emergency_hotkey(Some(HID_ESCAPE), 0x1B, true, 0, 0));
        hook = track_vk_mod(hook, 0xA2, false);
        assert!(!emergency_hotkey(Some(HID_ESCAPE), 0x1B, true, hook, 0));
        assert!(emergency_hotkey(None, 0x13, true, 0, 0));
        assert!(emergency_hotkey(None, 0x03, true, 0, 0));
        assert!(!emergency_hotkey(None, 0x13, false, 0, 0));
    }

    #[test]
    fn release_clears_pressed_set() {
        let mut p = Pressed::default();
        p.set(HID_A, true);
        p.set(HID_LSHIFT, true);
        p.set(HID_A, false);
        p.set(HID_ENTER, true);
        let ups = p.release_all();
        assert!(p.is_empty());
        assert!(ups.contains(&HID_LSHIFT) && ups.contains(&HID_ENTER));
        assert!(!ups.contains(&HID_A));
    }
}
