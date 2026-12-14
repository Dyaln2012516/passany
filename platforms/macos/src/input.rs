// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::ffi::{c_void, CStr};
use std::net::{IpAddr, Ipv4Addr};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicPtr, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use core_foundation::runloop::{kCFRunLoopDefaultMode, CFRunLoop};
use core_graphics::display::{CGDisplay, CGDisplayBounds, CGDisplayPixelsWide};
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventType, CGMouseButton,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use passany_core::keys::{MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_SUPER};
use passany_core::mouse::{DragMotion, MouseStep};
use passany_core::{Apply, Backend, LocalEv, PasteSlot, ScreenInfo};

use crate::keys::{hid_from_mac, mac_from_hid};
use crate::pasteboard;

static CAPTURE: AtomicBool = AtomicBool::new(false);
/// Cursor is dissociated and hidden while this process is driving.
static CURSOR_HELD: AtomicBool = AtomicBool::new(false);
/// Warp target. A following move whose delta is this jump is the warp echo.
static WARP_X: AtomicI64 = AtomicI64::new(i64::MIN);
static WARP_Y: AtomicI64 = AtomicI64::new(i64::MIN);
/// Where the hidden cursor is pinned while driving a peer.
static PARK_X: AtomicI64 = AtomicI64::new(i64::MIN);
static PARK_Y: AtomicI64 = AtomicI64::new(i64::MIN);
/// The tap's mach port, so the callback can turn it back on after macOS
/// disables it (timeout or secure input). A disabled tap lets every event
/// through to local apps.
static TAP_PORT: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
/// Last time dissociation was re-asserted; other apps and space switches reset it.
static LAST_ASSERT_MS: AtomicI64 = AtomicI64::new(0);
/// Set by the tap when a move shows the cursor left park.
static NEED_PIN: AtomicBool = AtomicBool::new(false);
/// Drag pasteboard change count at the last left-button press.
static DRAG_BASE: AtomicI64 = AtomicI64::new(0);
/// Left button down as seen by our Session tap (Logi/virtual HID may not update CGEventSourceButtonState).
static TAP_LEFT_DOWN: AtomicBool = AtomicBool::new(false);

pub struct Host {
    pub backend: Box<dyn Backend>,
    pub paste_rx: mpsc::Receiver<u64>,
    pub paste_slot: Arc<PasteSlot>,
    pub note: String,
    pub permissions_ok: bool,
}

pub struct Mac {
    events: Receiver<LocalEv>,
    screens: Vec<ScreenInfo>,
    note: String,
    buttons: u8,
    paste_tx: Sender<u64>,
    paste_slot: Arc<PasteSlot>,
    last_board: Instant,
    board_count: i64,
    pending_drag: Option<Vec<std::path::PathBuf>>,
}

pub fn open() -> Host {
    let slot = Arc::new(PasteSlot::default());
    let (paste_tx, paste_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    let note = permissions();
    install_exit_hook();
    std::thread::Builder::new()
        .name("passany-macos".into())
        .spawn(move || run_tap(ev_tx))
        .ok();
    let backend = Mac {
        events: ev_rx,
        screens: screens(),
        note: note.clone(),
        buttons: 0,
        paste_tx,
        paste_slot: slot.clone(),
        last_board: Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now),
        board_count: -1,
        pending_drag: None,
    };
    unsafe {
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
    let (ok, text) = permission_status();
    Host {
        backend: Box::new(backend),
        paste_rx,
        paste_slot: slot,
        note: if ok { String::new() } else { text },
        permissions_ok: ok,
    }
}

pub fn nics() -> Vec<passany_core::Nic> {
    let wifi = wifi_devices();
    let mut out = Vec::new();
    let mut other = Vec::new();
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
                    // VPN/tunnel/bridge links aren't the LAN; peers can't reach us there.
                    // Last resort only.
                    let virt = ifa.ifa_flags & libc::IFF_POINTOPOINT as u32 != 0
                        || [
                            "utun", "bridge", "vmnet", "vboxnet", "gif", "stf", "ap", "anpi",
                            "awdl", "llw",
                        ]
                        .iter()
                        .any(|p| name.starts_with(p));
                    if virt {
                        other.push(passany_core::Nic {
                            name,
                            ip: IpAddr::V4(ip),
                            wired: false,
                        });
                        cur = ifa.ifa_next;
                        continue;
                    }
                    let wired = !wifi.contains(&name);
                    out.push(passany_core::Nic {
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
    if out.is_empty() {
        out = other;
    }
    out.sort_by_key(|n| if n.wired { 0 } else { 1 });
    out
}

fn wifi_devices() -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    let Ok(out) = Command::new("networksetup")
        .arg("-listallhardwareports")
        .output()
    else {
        return set;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut wifi = false;
    for line in text.lines() {
        if line.contains("Wi-Fi") || line.contains("AirPort") {
            wifi = true;
        } else if let Some(dev) = line.strip_prefix("Device:") {
            if wifi {
                set.insert(dev.trim().to_string());
            }
            wifi = false;
        }
    }
    set
}

fn permissions() -> String {
    permission_status().1
}

pub fn permission_status() -> (bool, String) {
    let trusted = unsafe { AXIsProcessTrusted() };
    let listen = unsafe { CGPreflightListenEventAccess() };
    let mut missing = Vec::new();
    if !trusted {
        missing.push("Accessibility");
    }
    if !listen {
        missing.push("Input Monitoring");
    }
    if missing.is_empty() {
        (true, String::new())
    } else {
        (false, missing.join(" · "))
    }
}

pub fn open_permission_settings() {
    let trusted = unsafe { AXIsProcessTrusted() };
    let listen = unsafe { CGPreflightListenEventAccess() };
    let url = if !trusted {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
    } else if !listen {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
    } else {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation"
    };
    let _ = std::process::Command::new("open").arg(url).status();
}

fn screens() -> Vec<ScreenInfo> {
    let Ok(ids) = CGDisplay::active_displays() else {
        return Vec::new();
    };
    ids.iter()
        .enumerate()
        .map(|(i, id)| {
            let bounds = unsafe { CGDisplayBounds(*id) };
            let px = unsafe { CGDisplayPixelsWide(*id) } as f32;
            let dpi = if bounds.size.width > 0.0 {
                px / bounds.size.width as f32 * 72.0
            } else {
                72.0
            };
            ScreenInfo {
                index: i as u8,
                x: bounds.origin.x as i32,
                y: bounds.origin.y as i32,
                width: bounds.size.width as u32,
                height: bounds.size.height as u32,
                dpi,
                name: format!("display-{id}"),
            }
        })
        .collect()
}

fn run_tap(tx: Sender<LocalEv>) {
    let events = vec![
        CGEventType::MouseMoved,
        CGEventType::LeftMouseDown,
        CGEventType::LeftMouseUp,
        CGEventType::RightMouseDown,
        CGEventType::RightMouseUp,
        CGEventType::OtherMouseDown,
        CGEventType::OtherMouseUp,
        CGEventType::LeftMouseDragged,
        CGEventType::RightMouseDragged,
        CGEventType::OtherMouseDragged,
        CGEventType::ScrollWheel,
        CGEventType::KeyDown,
        CGEventType::KeyUp,
        CGEventType::FlagsChanged,
    ];
    let Ok(tap) = CGEventTap::new(
        CGEventTapLocation::Session,
        CGEventTapPlacement::HeadInsertEventTap,
        CGEventTapOptions::Default,
        events,
        |_proxy, kind, event| {
            if matches!(
                kind,
                CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
            ) {
                reenable_tap();
                return Some(event.clone());
            }
            if event
                .get_integer_value_field(core_graphics::event::EventField::EVENT_SOURCE_USER_DATA)
                == PASSANY_MARK
            {
                return Some(event.clone());
            }
            if is_move(kind) && take_warp_echo(event) {
                return if CAPTURE.load(Ordering::Relaxed) {
                    None
                } else {
                    Some(event.clone())
                };
            }
            if matches!(kind, CGEventType::LeftMouseDown) {
                TAP_LEFT_DOWN.store(true, Ordering::SeqCst);
                if !CAPTURE.load(Ordering::Relaxed) {
                    DRAG_BASE.store(pasteboard::drag_count(), Ordering::SeqCst);
                }
            }
            if matches!(kind, CGEventType::LeftMouseUp) {
                TAP_LEFT_DOWN.store(false, Ordering::SeqCst);
            }
            if let Some(ev) = translate(kind, event) {
                if let Err(ev) = passany_core::emit(ev) {
                    let _ = tx.send(ev);
                }
                // The poll thread still re-pins the parked cursor.
                passany_core::INPUT_WAKE.notify();
            }
            if CAPTURE.load(Ordering::Relaxed) {
                if is_move(kind) {
                    pin_to_park(event.location());
                } else {
                    // core-graphics 0.24 passes the original event on when the
                    // callback returns None; a Null event is how a tap drops it.
                    event.set_type(CGEventType::Null);
                }
                None
            } else {
                Some(event.clone())
            }
        },
    ) else {
        return;
    };
    unsafe {
        let source = tap.mach_port.create_runloop_source(0).ok();
        if let Some(source) = source.as_ref() {
            CFRunLoop::get_current().add_source(source, kCFRunLoopDefaultMode);
            TAP_PORT.store(
                core_foundation::base::TCFType::as_concrete_TypeRef(&tap.mach_port) as *mut _,
                Ordering::SeqCst,
            );
            tap.enable();
        }
        let _ = source;
        CFRunLoop::run_current();
    }
}

fn translate(kind: CGEventType, event: &CGEvent) -> Option<LocalEv> {
    let loc = event.location();
    match kind {
        CGEventType::MouseMoved
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged
        | CGEventType::OtherMouseDragged => {
            let x = loc.x as f32;
            let y = loc.y as f32;
            let dx = event
                .get_integer_value_field(core_graphics::event::EventField::MOUSE_EVENT_DELTA_X)
                as f32;
            let dy = event
                .get_integer_value_field(core_graphics::event::EventField::MOUSE_EVENT_DELTA_Y)
                as f32;
            Some(LocalEv::Motion {
                x,
                y,
                delta: Some((dx, dy)),
            })
        }
        CGEventType::LeftMouseDown => Some(LocalEv::Button {
            button: 0,
            down: true,
        }),
        CGEventType::LeftMouseUp => Some(LocalEv::Button {
            button: 0,
            down: false,
        }),
        CGEventType::RightMouseDown => Some(LocalEv::Button {
            button: 2,
            down: true,
        }),
        CGEventType::RightMouseUp => Some(LocalEv::Button {
            button: 2,
            down: false,
        }),
        CGEventType::OtherMouseDown => Some(LocalEv::Button {
            button: 1,
            down: true,
        }),
        CGEventType::OtherMouseUp => Some(LocalEv::Button {
            button: 1,
            down: false,
        }),
        CGEventType::ScrollWheel => {
            let line = event.get_integer_value_field(
                core_graphics::event::EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1,
            );
            let dy = if line != 0 {
                line * 120
            } else {
                event.get_integer_value_field(
                    core_graphics::event::EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1,
                )
            };
            Some(LocalEv::Wheel(dy as i16))
        }
        CGEventType::KeyDown | CGEventType::KeyUp | CGEventType::FlagsChanged => {
            let code = event
                .get_integer_value_field(core_graphics::event::EventField::KEYBOARD_EVENT_KEYCODE)
                as u16;
            let down = match kind {
                CGEventType::KeyUp => false,
                // Caps Lock toggles; its FlagsChanged is not a press/release pair.
                CGEventType::FlagsChanged => crate::keys::mod_down(code, event.get_flags().bits())?,
                _ => true,
            };
            let hid = hid_from_mac(code)?;
            Some(LocalEv::Key {
                hid,
                down,
                mods: mods_of(event.get_flags()),
            })
        }
        _ => None,
    }
}

fn mods_of(flags: CGEventFlags) -> u8 {
    let mut mods = 0u8;
    let bits = flags.bits();
    if bits & CGEventFlags::CGEventFlagControl.bits() != 0 {
        mods |= MOD_CTRL;
    }
    if bits & CGEventFlags::CGEventFlagAlternate.bits() != 0 {
        mods |= MOD_ALT;
    }
    if bits & CGEventFlags::CGEventFlagShift.bits() != 0 {
        mods |= MOD_SHIFT;
    }
    if bits & CGEventFlags::CGEventFlagCommand.bits() != 0 {
        mods |= MOD_SUPER;
    }
    mods
}

const PASSANY_MARK: i64 = 0x5041_5353;

fn is_move(kind: CGEventType) -> bool {
    matches!(
        kind,
        CGEventType::MouseMoved
            | CGEventType::LeftMouseDragged
            | CGEventType::RightMouseDragged
            | CGEventType::OtherMouseDragged
    )
}

fn install_exit_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        libc::atexit(restore_cursor_at_exit);
    });
}

extern "C" fn restore_cursor_at_exit() {
    release_cursor();
}

/// Files of a Finder drag in progress: the left button is held and the drag
/// pasteboard changed since it went down.
fn active_file_drag() -> Option<Vec<std::path::PathBuf>> {
    let held = unsafe { CGEventSourceButtonState(0, 0) } || TAP_LEFT_DOWN.load(Ordering::Relaxed);
    if !held || pasteboard::drag_count() == DRAG_BASE.load(Ordering::SeqCst) {
        return None;
    }
    let paths = pasteboard::drag_files();
    (!paths.is_empty()).then_some(paths)
}

fn reenable_tap() {
    let port = TAP_PORT.load(Ordering::SeqCst);
    if !port.is_null() {
        unsafe { CGEventTapEnable(port, true) };
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// True when the cursor has left the park point by more than a pixel.
pub(crate) fn drifted(loc: (f64, f64), park: (i64, i64)) -> bool {
    if park.0 == i64::MIN || park.1 == i64::MIN {
        return false;
    }
    (loc.0 - park.0 as f64).abs() > 1.0 || (loc.1 - park.1 as f64).abs() > 1.0
}

/// While driving, keep the local cursor glued to park. Dissociation should
/// already stop it, but it can be reset behind our back, so re-assert it
/// and warp back whenever a move shows the cursor wandered.
fn pin_to_park(loc: CGPoint) {
    let park = (PARK_X.load(Ordering::SeqCst), PARK_Y.load(Ordering::SeqCst));
    if drifted((loc.x, loc.y), park) {
        // A warp from inside the tap callback is overwritten when the window
        // server finishes with this event, so the input thread does it next.
        NEED_PIN.store(true, Ordering::SeqCst);
    }
}

/// Runs on the input thread, after the drifting event has been handled.
fn repin() {
    if !NEED_PIN.swap(false, Ordering::SeqCst) || !CAPTURE.load(Ordering::SeqCst) {
        return;
    }
    let park = (PARK_X.load(Ordering::SeqCst), PARK_Y.load(Ordering::SeqCst));
    if park.0 == i64::MIN || park.1 == i64::MIN {
        return;
    }
    let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(false);
    warp_cursor(park.0 as f32, park.1 as f32);
    LAST_ASSERT_MS.store(now_ms(), Ordering::SeqCst);
}

/// Periodic re-assert from the input thread while captured.
fn keep_held() {
    if !CURSOR_HELD.load(Ordering::SeqCst) {
        return;
    }
    let now = now_ms();
    if now - LAST_ASSERT_MS.load(Ordering::SeqCst) < 500 {
        return;
    }
    LAST_ASSERT_MS.store(now, Ordering::SeqCst);
    let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(false);
    reenable_tap();
}

/// CGDisplayHideCursor is ignored for an app that is not frontmost unless
/// the connection may set the cursor in the background (private, guarded).
fn allow_background_cursor() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        type DefaultConn = unsafe extern "C" fn() -> i32;
        type SetProp = unsafe extern "C" fn(i32, i32, *const c_void, *const c_void) -> i32;
        let conn_sym = libc::dlsym(libc::RTLD_DEFAULT, c"_CGSDefaultConnection".as_ptr());
        let set_sym = libc::dlsym(libc::RTLD_DEFAULT, c"CGSSetConnectionProperty".as_ptr());
        if conn_sym.is_null() || set_sym.is_null() {
            return;
        }
        let default_conn: DefaultConn = std::mem::transmute(conn_sym);
        let set_prop: SetProp = std::mem::transmute(set_sym);
        let conn = default_conn();
        let key = core_foundation::string::CFString::new("SetsCursorInBackground");
        let yes = core_foundation::boolean::CFBoolean::true_value();
        set_prop(
            conn,
            conn,
            core_foundation::base::TCFType::as_concrete_TypeRef(&key) as *const c_void,
            core_foundation::base::TCFType::as_concrete_TypeRef(&yes) as *const c_void,
        );
    });
}

fn hold_cursor() {
    if CURSOR_HELD.swap(true, Ordering::SeqCst) {
        return;
    }
    allow_background_cursor();
    unsafe {
        // Warping otherwise freezes local hardware events for 250ms.
        CGSetLocalEventsSuppressionInterval(0.0);
    }
    let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(false);
    let _ = CGDisplay::main().hide_cursor();
    LAST_ASSERT_MS.store(now_ms(), Ordering::SeqCst);
}

fn release_cursor() {
    PARK_X.store(i64::MIN, Ordering::SeqCst);
    PARK_Y.store(i64::MIN, Ordering::SeqCst);
    if !CURSOR_HELD.swap(false, Ordering::SeqCst) {
        return;
    }
    let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(true);
    let _ = CGDisplay::main().show_cursor();
    WARP_X.store(i64::MIN, Ordering::SeqCst);
    WARP_Y.store(i64::MIN, Ordering::SeqCst);
}

fn warp_cursor(x: f32, y: f32) {
    // Remember the jump so the one event a warp can still deliver is not
    // treated as a relative delta. Events we post ourselves carry PASSANY_MARK.
    WARP_X.store(x as i64, Ordering::SeqCst);
    WARP_Y.store(y as i64, Ordering::SeqCst);
    let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(x as f64, y as f64));
}

fn take_warp_echo(event: &CGEvent) -> bool {
    let wx = WARP_X.load(Ordering::SeqCst);
    let wy = WARP_Y.load(Ordering::SeqCst);
    if wx == i64::MIN && wy == i64::MIN {
        return false;
    }
    let dx = event.get_integer_value_field(core_graphics::event::EventField::MOUSE_EVENT_DELTA_X);
    let dy = event.get_integer_value_field(core_graphics::event::EventField::MOUSE_EVENT_DELTA_Y);
    let loc = event.location();
    let near = (loc.x - wx as f64).abs() <= 2.0 && (loc.y - wy as f64).abs() <= 2.0;
    let jump = dx.abs() > 2 || dy.abs() > 2;
    if near && jump {
        WARP_X.store(i64::MIN, Ordering::SeqCst);
        WARP_Y.store(i64::MIN, Ordering::SeqCst);
        true
    } else if !near {
        WARP_X.store(i64::MIN, Ordering::SeqCst);
        WARP_Y.store(i64::MIN, Ordering::SeqCst);
        false
    } else {
        false
    }
}

fn tag(event: &CGEvent) {
    event.set_integer_value_field(
        core_graphics::event::EventField::EVENT_SOURCE_USER_DATA,
        PASSANY_MARK,
    );
}

static REMOTE_FLAGS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn post_key(hid: u16, down: bool) {
    let Some(code) = mac_from_hid(hid) else {
        return;
    };
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    let Ok(event) = CGEvent::new_keyboard_event(source, code, down) else {
        return;
    };
    // Track remote modifiers ourselves and stamp them on every key, so Cmd+C
    // arrives as Cmd+C whatever the HID system state thinks.
    let mut flags = REMOTE_FLAGS.load(Ordering::Relaxed);
    if let (Some(bit), Some(mask)) = (crate::keys::mod_bit(code), crate::keys::mod_mask(code)) {
        flags = if down {
            flags | bit | mask
        } else {
            flags & !bit
        };
        let mut generic = 0;
        for c in [0x38u16, 0x3c, 0x3b, 0x3e, 0x3a, 0x3d, 0x37, 0x36] {
            if flags & crate::keys::mod_bit(c).unwrap_or(0) != 0 {
                generic |= crate::keys::mod_mask(c).unwrap_or(0);
            }
        }
        flags = (flags & 0xffff) | generic;
        REMOTE_FLAGS.store(flags, Ordering::Relaxed);
        event.set_type(CGEventType::FlagsChanged);
    }
    event.set_flags(CGEventFlags::from_bits_truncate(flags | 0x100));
    tag(&event);
    event.post(CGEventTapLocation::HID);
}

fn drag_event(motion: DragMotion) -> (CGEventType, CGMouseButton) {
    match motion {
        DragMotion::MouseMoved => (CGEventType::MouseMoved, CGMouseButton::Left),
        DragMotion::LeftMouseDragged => (CGEventType::LeftMouseDragged, CGMouseButton::Left),
        DragMotion::RightMouseDragged => (CGEventType::RightMouseDragged, CGMouseButton::Right),
        DragMotion::OtherMouseDragged => (CGEventType::OtherMouseDragged, CGMouseButton::Center),
    }
}

fn button_event(bit: u8, down: bool) -> (CGEventType, CGMouseButton) {
    match (bit, down) {
        (0, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left),
        (0, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left),
        (2, true) => (CGEventType::RightMouseDown, CGMouseButton::Right),
        (2, false) => (CGEventType::RightMouseUp, CGMouseButton::Right),
        (_, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center),
        (_, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center),
    }
}

fn post_scroll(delta: i64) {
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    let Ok(event) = CGEvent::new_scroll_event(
        source,
        core_graphics::event::ScrollEventUnit::PIXEL,
        1,
        delta as i32,
        0,
        0,
    ) else {
        return;
    };
    event.set_integer_value_field(
        core_graphics::event::EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1,
        delta,
    );
    event.set_integer_value_field(
        core_graphics::event::EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1,
        delta,
    );
    tag(&event);
    event.post(CGEventTapLocation::HID);
}

fn post_mouse(x: f32, y: f32, kind: CGEventType, button: CGMouseButton) {
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    let Ok(event) =
        CGEvent::new_mouse_event(source, kind, CGPoint::new(x as f64, y as f64), button)
    else {
        return;
    };
    tag(&event);
    event.post(CGEventTapLocation::HID);
}

impl Backend for Mac {
    fn screens(&mut self) -> Vec<ScreenInfo> {
        if self.screens.is_empty() {
            self.screens = screens();
        }
        self.screens.clone()
    }

    fn poll(&mut self, wait: Duration) -> Vec<LocalEv> {
        if CAPTURE.load(Ordering::Relaxed) {
            keep_held();
            repin();
        } else if self.last_board.elapsed() >= Duration::from_secs(30) {
            unsafe {
                malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
            }
        }
        let mut out = Vec::new();
        if let Some(paths) = self.pending_drag.take() {
            out.push(LocalEv::DragFiles { paths });
        }
        if let Ok(ev) = self.events.recv_timeout(wait) {
            out.push(ev);
        }
        while let Ok(ev) = self.events.try_recv() {
            out.push(ev);
        }
        // Pasteboard reads are ObjC IPC, too slow for every mouse poll.
        if self.last_board.elapsed() >= Duration::from_millis(400) {
            self.last_board = Instant::now();
            // Only read the contents (maybe a big image) when they changed.
            let count = pasteboard::change_count();
            if count == self.board_count {
                return out;
            }
            self.board_count = count;
            if let Some(clip) = pasteboard::read() {
                out.push(LocalEv::Clipboard(clip));
            }
            if let Some(paths) = pasteboard::read_files() {
                out.push(LocalEv::Files(paths));
            }
        }
        out
    }

    fn wakes(&self) -> bool {
        true
    }

    fn apply(&mut self, ev: Apply) {
        match ev {
            Apply::Capture(on) => {
                let was = CAPTURE.swap(on, Ordering::SeqCst);
                if on && !was {
                    if let Some(paths) = active_file_drag() {
                        self.pending_drag = Some(paths);
                        passany_core::INPUT_WAKE.notify();
                        // Cancel the local Finder drag. Its mouse-up is
                        // swallowed while captured, so it would hang, or drop
                        // onto whatever sits under the parked cursor.
                        post_key(passany_core::keys::HID_ESCAPE, true);
                        post_key(passany_core::keys::HID_ESCAPE, false);
                    }
                }
                if on {
                    hold_cursor();
                } else {
                    release_cursor();
                }
            }
            Apply::Warp { x, y } => {
                if CAPTURE.load(Ordering::SeqCst) {
                    PARK_X.store(x as i64, Ordering::SeqCst);
                    PARK_Y.store(y as i64, Ordering::SeqCst);
                }
                warp_cursor(x, y);
            }
            Apply::Mouse {
                x,
                y,
                buttons,
                wheel,
            } => {
                for step in passany_core::mouse::mouse_steps(self.buttons, buttons, wheel) {
                    match step {
                        MouseStep::Down(bit) => {
                            let (kind, button) = button_event(bit, true);
                            post_mouse(x, y, kind, button);
                        }
                        MouseStep::Up(bit) => {
                            let (kind, button) = button_event(bit, false);
                            post_mouse(x, y, kind, button);
                        }
                        MouseStep::Move(motion) => {
                            let (kind, button) = drag_event(motion);
                            post_mouse(x, y, kind, button);
                        }
                        MouseStep::Scroll { delta } => post_scroll(delta),
                    }
                }
                self.buttons = buttons;
            }
            Apply::Key { hid, down } => post_key(hid, down),
            Apply::Clipboard(clip) => pasteboard::write(&clip),
            Apply::ArmFiles { id, names } => {
                pasteboard::arm_files(id, &names);
                let tx = self.paste_tx.clone();
                let slot = self.paste_slot.clone();
                pasteboard::on_paste(move || {
                    let _ = tx.send(id);
                    slot.wait()
                });
            }
            Apply::DropFiles { paths, x, y } => {
                // Moving a big file across volumes takes a while; keep input flowing.
                std::thread::spawn(move || crate::drop::place_drop(&paths, x, y));
            }
        }
    }

    fn permissions(&self) -> String {
        self.note.clone()
    }
}

extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
    fn AXIsProcessTrusted() -> bool;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGSetLocalEventsSuppressionInterval(seconds: f64) -> i32;
    fn CGPreflightListenEventAccess() -> bool;
}

#[cfg(test)]
mod tests {
    use super::drifted;

    #[test]
    fn drift_is_more_than_a_pixel_from_park() {
        assert!(!drifted((720.0, 450.0), (720, 450)));
        assert!(!drifted((721.0, 449.0), (720, 450)));
        assert!(drifted((723.0, 450.0), (720, 450)));
        assert!(drifted((720.0, 400.0), (720, 450)));
        assert!(
            !drifted((0.0, 0.0), (i64::MIN, i64::MIN)),
            "no park, no pin"
        );
    }
}
