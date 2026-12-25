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
use objc::rc::autoreleasepool;
use passany_core::keys::{MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_SUPER};
use passany_core::mouse::{DragMotion, MouseStep};
use passany_core::pointer::Track;
use passany_core::{Apply, Backend, LocalEv, PasteSlot, ScreenInfo};

use crate::keys::{hid_from_mac, mac_from_hid};
use crate::pasteboard;

static CAPTURE: AtomicBool = AtomicBool::new(false);
/// State after the Capture command has actually run on the backend thread.
/// CAPTURE is also updated when a command is queued so the event tap sees the
/// new hand-off immediately. Keeping the two states separate preserves the
/// transition side effects (hide/show and drag cleanup) when the command later
/// reaches `apply`.
static CAPTURE_APPLIED: AtomicBool = AtomicBool::new(false);
/// Cursor is dissociated and hidden while this process is driving.
static CURSOR_HELD: AtomicBool = AtomicBool::new(false);
/// Follows the cursor so each hardware move yields its own motion (location
/// minus where the cursor really was), whatever warps and posts happened.
static TRACK: std::sync::Mutex<Track> = std::sync::Mutex::new(Track::new());
/// While driving, re-park only after this much drift. The cursor is meant to be
/// dissociated; when it is not, a 1px threshold warped after every sample and
/// made each sample ambiguous. A long drift keeps the jump large and rare.
const REPIN_PX: f64 = 200.0;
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
/// Tap asks the poll thread to refresh DRAG_PATHS (never do that IPC in the tap).
static NEED_DRAG_REFRESH: AtomicBool = AtomicBool::new(false);
/// Last remote Apply::Mouse / Key (ms). While fresh, poll skips pasteboard IPC under the backend lock.
static REMOTE_ACTIVE_MS: AtomicI64 = AtomicI64::new(0);
/// Mouse events posted by the apply thread.  Normally EVENT_SOURCE_USER_DATA
/// carries PASSANY_MARK through the Session tap.  Some macOS input paths strip
/// that field, though, and the resulting unmarked event would be interpreted
/// as local input while we are in Mode::Driven.  Keep a short, typed position
/// history as a fallback so those echoes cannot reclaim the cursor.
static REMOTE_POSTS: std::sync::Mutex<Vec<RemotePost>> = std::sync::Mutex::new(Vec::new());
/// Keyboard events posted by the apply thread.  Keystrokes have no position
/// to use as a fallback, so match the exact key code, direction and event kind
/// for a shorter window.
static REMOTE_KEYS: std::sync::Mutex<Vec<RemoteKeyPost>> = std::sync::Mutex::new(Vec::new());
/// Cached file paths while a local Finder drag is in progress.
static DRAG_PATHS: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());
/// Click-count state for injected mouse downs/ups (macOS double/triple click).
static CLICK_LAST_MS: AtomicI64 = AtomicI64::new(0);
static CLICK_LAST_X: AtomicI64 = AtomicI64::new(0);
static CLICK_LAST_Y: AtomicI64 = AtomicI64::new(0);
static CLICK_COUNT: AtomicI64 = AtomicI64::new(0);
static CLICK_BUTTON: AtomicI64 = AtomicI64::new(-1);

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
    last_relief: Instant,
    board_count: i64,
    pending_drag: Option<Vec<std::path::PathBuf>>,
    /// Drag pasteboard change count at the last injected left press.
    remote_drag_base: i64,
    /// Last point a peer placed the cursor at.
    remote_xy: (f32, f32),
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
        last_relief: Instant::now(),
        board_count: -1,
        pending_drag: None,
        remote_drag_base: -1,
        remote_xy: (0.0, 0.0),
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

/// Publish a capture transition before it waits behind backend work. The
/// event tap runs independently from the apply thread and must make the same
/// decision as the state machine during that short window.
pub fn prepare_capture(on: bool) {
    CAPTURE.store(on, Ordering::SeqCst);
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
            autoreleasepool(|| {
                if matches!(
                    kind,
                    CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
                ) {
                    reenable_tap();
                    return remote_event_result(kind, event);
                }
                if event.get_integer_value_field(
                    core_graphics::event::EventField::EVENT_SOURCE_USER_DATA,
                ) == PASSANY_MARK
                {
                    // Consume the matching fallback entry too.  Otherwise a
                    // normally tagged event would leave a stale position that
                    // could hide a real local event at the same point.
                    if is_mouse_event(kind) {
                        let _ = is_recent_remote_post(event.location(), kind);
                    }
                    if let Some((code, down)) = event_key_state(kind, event) {
                        let _ = is_recent_remote_key(code, down, kind);
                    }
                    return remote_event_result(kind, event);
                }
                if let Some((code, down)) = event_key_state(kind, event) {
                    // Keep the key fallback tied to the same fresh remote
                    // activity marker. A stale record must never hide a real
                    // local key press that should take control back.
                    if remote_recent() && is_recent_remote_key(code, down, kind) {
                        return remote_event_result(kind, event);
                    }
                }
                if is_mouse_event(kind) && is_recent_remote_post(event.location(), kind) {
                    return remote_event_result(kind, event);
                }
                // Motion from position, not the delta field: the delta also
                // carries every warp and posted move as an "echo".
                let motion = if is_move(kind) {
                    Some(track_motion(event))
                } else {
                    None
                };
                if matches!(kind, CGEventType::LeftMouseDown) {
                    TAP_LEFT_DOWN.store(true, Ordering::SeqCst);
                    if !CAPTURE.load(Ordering::Relaxed) {
                        DRAG_BASE.store(pasteboard::drag_count(), Ordering::SeqCst);
                        if let Ok(mut slot) = DRAG_PATHS.lock() {
                            slot.clear();
                        }
                    }
                }
                if matches!(kind, CGEventType::LeftMouseUp) {
                    TAP_LEFT_DOWN.store(false, Ordering::SeqCst);
                    if !CAPTURE.load(Ordering::Relaxed) {
                        if let Ok(mut slot) = DRAG_PATHS.lock() {
                            slot.clear();
                        }
                    }
                }
                // Never do pasteboard IPC in the tap callback: a slow call gets the
                // tap disabled by macOS (timeout), after which Mac input stops crossing
                // until something re-enables it. Poll refreshes the cache instead.
                if !CAPTURE.load(Ordering::Relaxed) && TAP_LEFT_DOWN.load(Ordering::Relaxed) {
                    NEED_DRAG_REFRESH.store(true, Ordering::Relaxed);
                }
                if let Some(ev) = translate(kind, event, motion) {
                    if let Err(ev) = passany_core::emit(ev) {
                        let _ = tx.send(ev);
                    }
                    // The poll thread still re-pins the parked cursor.
                    passany_core::INPUT_WAKE.notify();
                }
                if CAPTURE.load(Ordering::Relaxed) {
                    if is_move(kind) {
                        pin_to_park(event.location());
                    }
                    // core-graphics 0.24 passes the original event on when the
                    // callback returns None. Replace every captured event with
                    // Null so a local trackpad or mouse cannot move the cursor
                    // while this Mac is driving a peer.
                    event.set_type(CGEventType::Null);
                    Some(event.clone())
                } else {
                    Some(event.clone())
                }
            })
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

fn translate(kind: CGEventType, event: &CGEvent, motion: Option<(f32, f32)>) -> Option<LocalEv> {
    let loc = event.location();
    match kind {
        CGEventType::MouseMoved
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged
        | CGEventType::OtherMouseDragged => {
            let x = loc.x as f32;
            let y = loc.y as f32;
            // Trackpads and Bluetooth mice moving slowly really do report 0 here
            // on many samples (sub-pixel motion). CGGetLastMouseDelta is no
            // substitute: it does not track tap events and can return a stale jump.
            let dx = event
                .get_integer_value_field(core_graphics::event::EventField::MOUSE_EVENT_DELTA_X)
                as f32;
            let dy = event
                .get_integer_value_field(core_graphics::event::EventField::MOUSE_EVENT_DELTA_Y)
                as f32;
            Some(LocalEv::Motion {
                x,
                y,
                delta: Some(motion.unwrap_or((dx, dy))),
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
        CGEventType::OtherMouseDown => {
            let button = other_button_bit(event);
            Some(LocalEv::Button { button, down: true })
        }
        CGEventType::OtherMouseUp => {
            let button = other_button_bit(event);
            Some(LocalEv::Button {
                button,
                down: false,
            })
        }
        CGEventType::ScrollWheel => {
            let line_y = event.get_integer_value_field(
                core_graphics::event::EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1,
            );
            let dy = if line_y != 0 {
                line_y * 120
            } else {
                event.get_integer_value_field(
                    core_graphics::event::EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1,
                )
            };
            let line_x = event.get_integer_value_field(
                core_graphics::event::EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_2,
            );
            let dx = if line_x != 0 {
                line_x * 120
            } else {
                event.get_integer_value_field(
                    core_graphics::event::EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2,
                )
            };
            if dy == 0 && dx == 0 {
                None
            } else {
                Some(LocalEv::Wheel {
                    dy: dy as i16,
                    dx: dx as i16,
                })
            }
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

fn is_mouse_event(kind: CGEventType) -> bool {
    is_move(kind)
        || matches!(
            kind,
            CGEventType::LeftMouseDown
                | CGEventType::LeftMouseUp
                | CGEventType::RightMouseDown
                | CGEventType::RightMouseUp
                | CGEventType::OtherMouseDown
                | CGEventType::OtherMouseUp
        )
}

/// Return a remote echo to the system only while this Mac is being driven.
/// When CAPTURE is set, the event was generated to park or cancel the local
/// cursor and must be swallowed. core-graphics 0.24 treats None as the
/// original event, so replace it with Null before returning.
fn remote_event_result(kind: CGEventType, event: &CGEvent) -> Option<CGEvent> {
    let result = event.clone();
    if CAPTURE.load(Ordering::Relaxed) {
        if is_move(kind) {
            pin_to_park(event.location());
        }
        result.set_type(CGEventType::Null);
    }
    Some(result)
}

#[derive(Clone, Copy, Debug)]
struct RemotePost {
    x: f64,
    y: f64,
    kind: u8,
    at: Instant,
}

#[derive(Clone, Copy, Debug)]
struct RemoteKeyPost {
    code: u16,
    down: bool,
    kind: u8,
    at: Instant,
}

// Keep this below a normal input frame.  A local event that arrives later is
// allowed to reclaim the cursor promptly, while a posted event waiting in the
// window-server queue still has time to reach the tap.
const REMOTE_POST_TTL: Duration = Duration::from_millis(200);
const REMOTE_POST_SLOP: f64 = 1.5;
const REMOTE_KEY_TTL: Duration = Duration::from_millis(120);

fn mouse_kind(kind: CGEventType) -> u8 {
    match kind {
        // The window server can expose a posted drag as MouseMoved at the tap.
        // All motion events are equivalent for the fallback filter.
        CGEventType::MouseMoved
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged
        | CGEventType::OtherMouseDragged => 0,
        CGEventType::LeftMouseDown => 1,
        CGEventType::LeftMouseUp => 2,
        CGEventType::RightMouseDown => 3,
        CGEventType::RightMouseUp => 4,
        CGEventType::OtherMouseDown => 5,
        CGEventType::OtherMouseUp => 6,
        _ => 255,
    }
}

fn key_kind(kind: CGEventType) -> u8 {
    match kind {
        CGEventType::KeyDown => 0,
        CGEventType::KeyUp => 1,
        CGEventType::FlagsChanged => 2,
        _ => 255,
    }
}

fn event_key_state(kind: CGEventType, event: &CGEvent) -> Option<(u16, bool)> {
    let code = event
        .get_integer_value_field(core_graphics::event::EventField::KEYBOARD_EVENT_KEYCODE)
        as u16;
    let down = match kind {
        CGEventType::KeyDown => true,
        CGEventType::KeyUp => false,
        CGEventType::FlagsChanged => crate::keys::mod_down(code, event.get_flags().bits())?,
        _ => return None,
    };
    Some((code, down))
}

/// Pure lookup used by the tap fallback and unit tests.  Returning an index
/// lets the caller consume exactly one posted event, even when several remote
/// moves share a coordinate.
fn find_recent_remote_post(
    posts: &[RemotePost],
    now: Instant,
    kind: CGEventType,
    location: CGPoint,
) -> Option<usize> {
    let wanted = mouse_kind(kind);
    posts.iter().position(|post| {
        post.kind == wanted
            && now.saturating_duration_since(post.at) <= REMOTE_POST_TTL
            && (location.x - post.x).abs() <= REMOTE_POST_SLOP
            && (location.y - post.y).abs() <= REMOTE_POST_SLOP
    })
}

fn remember_remote_post(x: f32, y: f32, kind: CGEventType) {
    let Ok(mut posts) = REMOTE_POSTS.lock() else {
        return;
    };
    let now = Instant::now();
    posts.retain(|post| now.saturating_duration_since(post.at) <= REMOTE_POST_TTL);
    posts.push(RemotePost {
        x: x as f64,
        y: y as f64,
        kind: mouse_kind(kind),
        at: now,
    });
}

fn is_recent_remote_post(location: CGPoint, kind: CGEventType) -> bool {
    let Ok(mut posts) = REMOTE_POSTS.lock() else {
        return false;
    };
    let now = Instant::now();
    posts.retain(|post| now.saturating_duration_since(post.at) <= REMOTE_POST_TTL);
    let Some(index) = find_recent_remote_post(&posts, now, kind, location) else {
        return false;
    };
    posts.remove(index);
    true
}

fn remember_remote_key(code: u16, down: bool, kind: CGEventType) {
    let Ok(mut keys) = REMOTE_KEYS.lock() else {
        return;
    };
    let now = Instant::now();
    keys.retain(|key| now.saturating_duration_since(key.at) <= REMOTE_KEY_TTL);
    keys.push(RemoteKeyPost {
        code,
        down,
        kind: key_kind(kind),
        at: now,
    });
}

fn find_recent_remote_key(
    keys: &[RemoteKeyPost],
    now: Instant,
    code: u16,
    down: bool,
    kind: CGEventType,
) -> Option<usize> {
    let wanted = key_kind(kind);
    keys.iter().position(|key| {
        key.code == code
            && key.down == down
            && key.kind == wanted
            && now.saturating_duration_since(key.at) <= REMOTE_KEY_TTL
    })
}

fn is_recent_remote_key(code: u16, down: bool, kind: CGEventType) -> bool {
    let Ok(mut keys) = REMOTE_KEYS.lock() else {
        return false;
    };
    let now = Instant::now();
    keys.retain(|key| now.saturating_duration_since(key.at) <= REMOTE_KEY_TTL);
    let Some(index) = find_recent_remote_key(&keys, now, code, down, kind) else {
        return false;
    };
    keys.remove(index);
    true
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
    if !held {
        return None;
    }
    autoreleasepool(|| refresh_drag_cache());
    let cached = DRAG_PATHS
        .lock()
        .ok()
        .map(|g| g.clone())
        .unwrap_or_default();
    if !cached.is_empty() {
        return Some(cached);
    }
    if pasteboard::drag_count() == DRAG_BASE.load(Ordering::SeqCst) {
        return None;
    }
    let paths = pasteboard::drag_files();
    (!paths.is_empty()).then_some(paths)
}

fn refresh_drag_cache() {
    if pasteboard::drag_count() == DRAG_BASE.load(Ordering::SeqCst) {
        return;
    }
    let paths = pasteboard::drag_files();
    if paths.is_empty() {
        return;
    }
    if let Ok(mut slot) = DRAG_PATHS.lock() {
        *slot = paths;
    }
}

/// Map CG button number (2=middle, 3=button4, 4=button5) to our bit index.
fn other_button_bit(event: &CGEvent) -> u8 {
    let n =
        event.get_integer_value_field(core_graphics::event::EventField::MOUSE_EVENT_BUTTON_NUMBER);
    match n {
        2 => 1, // middle
        3 => 3, // X1 / Back
        4 => 4, // X2 / Forward
        _ => 1,
    }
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

/// True when the cursor has wandered REPIN_PX or more from park.
pub(crate) fn far_from_park(loc: (f64, f64), park: (i64, i64)) -> bool {
    if park.0 == i64::MIN || park.1 == i64::MIN {
        return false;
    }
    (loc.0 - park.0 as f64).abs() >= REPIN_PX || (loc.1 - park.1 as f64).abs() >= REPIN_PX
}

/// While driving, keep the local cursor near park. Dissociation should
/// already stop it, but it can be reset behind our back, so re-assert it
/// and warp back whenever a move shows the cursor wandered.
fn pin_to_park(loc: CGPoint) {
    let park = (PARK_X.load(Ordering::SeqCst), PARK_Y.load(Ordering::SeqCst));
    if far_from_park((loc.x, loc.y), park) {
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
    // Always poke the tap: if macOS disabled it while we were local, Capture
    // never runs and the Mac mouse would permanently fail to cross.
    reenable_tap();
    if !CURSOR_HELD.load(Ordering::SeqCst) {
        return;
    }
    let now = now_ms();
    if now - LAST_ASSERT_MS.load(Ordering::SeqCst) < 500 {
        return;
    }
    LAST_ASSERT_MS.store(now, Ordering::SeqCst);
    let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(false);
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
    // TRACK keeps the pending return warp: the next hardware move is read
    // against it, so it cannot look like an outward push back across the edge.
}

fn warp_cursor(x: f32, y: f32) {
    // Record the move before making it, so a sample racing the warp is read
    // against the right spot. Events we post ourselves carry PASSANY_MARK.
    relocate(x, y);
    // A warp is delivered as a MouseMoved event on some macOS versions. Keep
    // it in the same fallback history as posted mouse events in case the tap
    // strips EVENT_SOURCE_USER_DATA from that event.
    remember_remote_post(x, y, CGEventType::MouseMoved);
    let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(x as f64, y as f64));
}

/// We moved the cursor (warp, or a posted event at x,y).
fn relocate(x: f32, y: f32) {
    if let Ok(mut t) = TRACK.lock() {
        t.relocated((x as f64, y as f64));
    }
}

/// Motion of one hardware move. macOS's delta field is "this location minus
/// the previous hardware location", so after a warp or a posted move it carries
/// that jump (+194,-43; edge to park about -860). Subtracting it from the
/// delta misread ordinary samples, so motion comes from positions instead.
/// Location minus where the cursor really
/// was has no echo; the delta is used only when the location is frozen
/// (dissociated, or clamped at a screen edge). The delta field is rewritten
/// too, so local apps see the same echo-free motion.
fn track_motion(event: &CGEvent) -> (f32, f32) {
    use core_graphics::event::EventField;
    let loc = event.location();
    let raw = (
        event.get_integer_value_field(EventField::MOUSE_EVENT_DELTA_X),
        event.get_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y),
    );
    let m = match TRACK.lock() {
        Ok(mut t) => t.sample((loc.x, loc.y), (raw.0 as f64, raw.1 as f64)),
        Err(_) => (raw.0 as f64, raw.1 as f64),
    };
    let rounded = (m.0.round() as i64, m.1.round() as i64);
    if rounded != raw {
        event.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_X, rounded.0);
        event.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y, rounded.1);
    }
    (m.0 as f32, m.1 as f32)
}

fn tag(event: &CGEvent) {
    event.set_integer_value_field(
        core_graphics::event::EventField::EVENT_SOURCE_USER_DATA,
        PASSANY_MARK,
    );
}

static REMOTE_FLAGS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// CGEventSourceCreate is relatively heavy; clone (CFRetain) a per-thread source instead.
fn event_source() -> Option<CGEventSource> {
    thread_local! {
        static SOURCE: std::cell::RefCell<Option<CGEventSource>> =
            const { std::cell::RefCell::new(None) };
    }
    SOURCE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok();
        }
        slot.as_ref().map(Clone::clone)
    })
}

fn note_remote_activity() {
    REMOTE_ACTIVE_MS.store(now_ms(), Ordering::Relaxed);
}

fn remote_recent() -> bool {
    let last = REMOTE_ACTIVE_MS.load(Ordering::Relaxed);
    last > 0 && now_ms().saturating_sub(last) < 150
}

fn post_key(hid: u16, down: bool) {
    let Some(code) = mac_from_hid(hid) else {
        return;
    };
    let Some(source) = event_source() else {
        return;
    };
    let Ok(event) = CGEvent::new_keyboard_event(source, code, down) else {
        return;
    };
    let mut kind = if down {
        CGEventType::KeyDown
    } else {
        CGEventType::KeyUp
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
        kind = CGEventType::FlagsChanged;
    }
    event.set_flags(CGEventFlags::from_bits_truncate(flags | 0x100));
    tag(&event);
    remember_remote_key(code, down, kind);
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

fn button_event(bit: u8, down: bool) -> (CGEventType, CGMouseButton, i64) {
    match (bit, down) {
        (0, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left, 0),
        (0, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left, 0),
        (2, true) => (CGEventType::RightMouseDown, CGMouseButton::Right, 1),
        (2, false) => (CGEventType::RightMouseUp, CGMouseButton::Right, 1),
        (1, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center, 2),
        (1, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center, 2),
        (3, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center, 3),
        (3, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center, 3),
        (4, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center, 4),
        (4, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center, 4),
        (_, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center, 2),
        (_, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center, 2),
    }
}

fn post_scroll(delta: i64, horizontal: bool) {
    let Some(source) = event_source() else {
        return;
    };
    let (wheel1, wheel2) = if horizontal {
        (0, delta as i32)
    } else {
        (delta as i32, 0)
    };
    let Ok(event) = CGEvent::new_scroll_event(
        source,
        core_graphics::event::ScrollEventUnit::PIXEL,
        if horizontal { 2 } else { 1 },
        wheel1,
        wheel2,
        0,
    ) else {
        return;
    };
    if horizontal {
        event.set_integer_value_field(
            core_graphics::event::EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_2,
            delta,
        );
        event.set_integer_value_field(
            core_graphics::event::EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2,
            delta,
        );
    } else {
        event.set_integer_value_field(
            core_graphics::event::EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1,
            delta,
        );
        event.set_integer_value_field(
            core_graphics::event::EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1,
            delta,
        );
    }
    tag(&event);
    event.post(CGEventTapLocation::HID);
}

fn post_mouse(x: f32, y: f32, kind: CGEventType, button: CGMouseButton, button_number: i64) {
    let Some(source) = event_source() else {
        return;
    };
    let Ok(event) =
        CGEvent::new_mouse_event(source, kind, CGPoint::new(x as f64, y as f64), button)
    else {
        return;
    };
    if matches!(
        kind,
        CGEventType::OtherMouseDown | CGEventType::OtherMouseUp | CGEventType::OtherMouseDragged
    ) {
        event.set_integer_value_field(
            core_graphics::event::EventField::MOUSE_EVENT_BUTTON_NUMBER,
            button_number,
        );
    }
    if matches!(
        kind,
        CGEventType::LeftMouseDown
            | CGEventType::LeftMouseUp
            | CGEventType::RightMouseDown
            | CGEventType::RightMouseUp
            | CGEventType::OtherMouseDown
            | CGEventType::OtherMouseUp
    ) {
        let click = click_state_for(kind, button_number, x, y);
        event.set_integer_value_field(
            core_graphics::event::EventField::MOUSE_EVENT_CLICK_STATE,
            click,
        );
    }
    tag(&event);
    // The posted event moves the cursor: the next hardware sample is relative to x,y.
    relocate(x, y);
    remember_remote_post(x, y, kind);
    event.post(CGEventTapLocation::HID);
}

/// macOS double/triple-click: apps read kCGMouseEventClickState on down/up.
fn click_state_for(kind: CGEventType, button_number: i64, x: f32, y: f32) -> i64 {
    let is_down = matches!(
        kind,
        CGEventType::LeftMouseDown | CGEventType::RightMouseDown | CGEventType::OtherMouseDown
    );
    let is_up = matches!(
        kind,
        CGEventType::LeftMouseUp | CGEventType::RightMouseUp | CGEventType::OtherMouseUp
    );
    if !is_down && !is_up {
        return 1;
    }
    if is_up {
        if CLICK_BUTTON.load(Ordering::Relaxed) == button_number {
            return CLICK_COUNT.load(Ordering::Relaxed).max(1);
        }
        return 1;
    }
    click_count_on_down(now_ms(), button_number, x, y)
}

/// Pure click-count update used by injection (and unit tests).
fn click_count_on_down(now: i64, button_number: i64, x: f32, y: f32) -> i64 {
    let last_ms = CLICK_LAST_MS.load(Ordering::Relaxed);
    let last_x = CLICK_LAST_X.load(Ordering::Relaxed) as f32;
    let last_y = CLICK_LAST_Y.load(Ordering::Relaxed) as f32;
    let last_button = CLICK_BUTTON.load(Ordering::Relaxed);
    let within_time = last_ms > 0 && now.saturating_sub(last_ms) <= 500;
    let within_pos = (x - last_x).abs() <= 4.0 && (y - last_y).abs() <= 4.0;
    let count = if within_time && within_pos && last_button == button_number {
        (CLICK_COUNT.load(Ordering::Relaxed) + 1).min(3)
    } else {
        1
    };
    CLICK_COUNT.store(count, Ordering::Relaxed);
    CLICK_LAST_MS.store(now, Ordering::Relaxed);
    CLICK_LAST_X.store(x as i64, Ordering::Relaxed);
    CLICK_LAST_Y.store(y as i64, Ordering::Relaxed);
    CLICK_BUTTON.store(button_number, Ordering::Relaxed);
    count
}

#[cfg(test)]
mod click_tests {
    use super::{
        click_count_on_down, CLICK_BUTTON, CLICK_COUNT, CLICK_LAST_MS, CLICK_LAST_X, CLICK_LAST_Y,
    };
    use std::sync::atomic::Ordering;

    fn reset() {
        CLICK_LAST_MS.store(0, Ordering::Relaxed);
        CLICK_LAST_X.store(0, Ordering::Relaxed);
        CLICK_LAST_Y.store(0, Ordering::Relaxed);
        CLICK_COUNT.store(0, Ordering::Relaxed);
        CLICK_BUTTON.store(-1, Ordering::Relaxed);
    }

    #[test]
    fn double_and_triple_click_within_slop() {
        reset();
        assert_eq!(click_count_on_down(1000, 0, 10.0, 10.0), 1);
        assert_eq!(click_count_on_down(1200, 0, 11.0, 10.0), 2);
        assert_eq!(click_count_on_down(1400, 0, 12.0, 10.0), 3);
        // fourth collapses to still 3 (cap)
        assert_eq!(click_count_on_down(1600, 0, 12.0, 10.0), 3);
    }

    #[test]
    fn far_or_slow_resets_to_single() {
        reset();
        assert_eq!(click_count_on_down(1000, 0, 10.0, 10.0), 1);
        assert_eq!(click_count_on_down(2000, 0, 10.0, 10.0), 1); // >500ms
        assert_eq!(click_count_on_down(2100, 0, 10.0, 10.0), 2);
        assert_eq!(click_count_on_down(2200, 0, 40.0, 10.0), 1); // moved too far
        assert_eq!(click_count_on_down(2300, 1, 40.0, 10.0), 1); // other button
    }
}

impl Backend for Mac {
    fn screens(&mut self) -> Vec<ScreenInfo> {
        if self.screens.is_empty() {
            self.screens = screens();
        }
        self.screens.clone()
    }

    fn poll(&mut self, wait: Duration) -> Vec<LocalEv> {
        // Re-enable a timed-out tap whether or not we are capturing.
        reenable_tap();
        if NEED_DRAG_REFRESH.swap(false, Ordering::Relaxed) {
            autoreleasepool(|| refresh_drag_cache());
        }
        if CAPTURE.load(Ordering::Relaxed) {
            keep_held();
            repin();
        } else if self.last_relief.elapsed() >= Duration::from_secs(5) {
            // last_board is refreshed every pasteboard poll (~400ms), so relief
            // needs its own clock or it never runs while idle in the tray.
            self.last_relief = Instant::now();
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
        // Skip while a peer is actively injecting — apply shares this mutex.
        if !remote_recent() && self.last_board.elapsed() >= Duration::from_millis(400) {
            self.last_board = Instant::now();
            autoreleasepool(|| {
                // Only read the contents (maybe a big image) when they changed.
                let count = pasteboard::change_count();
                if count == self.board_count {
                    return;
                }
                self.board_count = count;
                if let Some(clip) = pasteboard::read() {
                    out.push(LocalEv::Clipboard(clip));
                }
                if let Some(paths) = pasteboard::read_files() {
                    out.push(LocalEv::Files(paths));
                }
            });
        }
        out
    }

    fn wakes(&self) -> bool {
        true
    }

    fn apply(&mut self, ev: Apply) {
        // The apply thread posts CGEvents (SLEventPost encodes each into an
        // autoreleased CFData); without a pool on this background thread they leak.
        autoreleasepool(|| {
            match ev {
                Apply::Capture(on) => {
                    let was = CAPTURE_APPLIED.swap(on, Ordering::SeqCst);
                    CAPTURE.store(on, Ordering::SeqCst);
                    if on {
                        // A swallowed mouse-up while captured used to leave this set,
                        // and the next local session would pasteboard-thrash in the tap.
                        TAP_LEFT_DOWN.store(false, Ordering::SeqCst);
                        NEED_DRAG_REFRESH.store(false, Ordering::SeqCst);
                    }
                    if on && !was {
                        if let Some(paths) = active_file_drag() {
                            // Prefer the sink (same as Windows) so DragFiles beats
                            // a synthetic mouse-up from cancelling Finder's drag.
                            match passany_core::emit(LocalEv::DragFiles {
                                paths: paths.clone(),
                            }) {
                                Ok(()) => {}
                                Err(LocalEv::DragFiles { paths }) => {
                                    self.pending_drag = Some(paths);
                                }
                                Err(_) => self.pending_drag = Some(paths),
                            }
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
                    wheel_h,
                } => {
                    note_remote_activity();
                    let mut step_buf = [passany_core::mouse::MouseStep::Move(
                        passany_core::mouse::DragMotion::MouseMoved,
                    ); 12];
                    let n = passany_core::mouse::mouse_steps_fill(
                        self.buttons,
                        buttons,
                        wheel,
                        wheel_h,
                        &mut step_buf,
                    );
                    for &step in &step_buf[..n] {
                        match step {
                            MouseStep::Down(bit) => {
                                if bit == 0 {
                                    // A Finder drag started by the driver bumps this.
                                    self.remote_drag_base = pasteboard::drag_count();
                                }
                                let (kind, button, number) = button_event(bit, true);
                                post_mouse(x, y, kind, button, number);
                            }
                            MouseStep::Up(bit) => {
                                let (kind, button, number) = button_event(bit, false);
                                post_mouse(x, y, kind, button, number);
                            }
                            MouseStep::Move(motion) => {
                                let (kind, button) = drag_event(motion);
                                let number = match motion {
                                    DragMotion::OtherMouseDragged => 2,
                                    DragMotion::RightMouseDragged => 1,
                                    _ => 0,
                                };
                                post_mouse(x, y, kind, button, number);
                            }
                            MouseStep::Scroll { delta, horizontal } => {
                                post_scroll(delta, horizontal)
                            }
                        }
                    }
                    self.buttons = buttons;
                    self.remote_xy = (x, y);
                }
                Apply::QueryDrag => {
                    // The driver took the cursor back while our injected left
                    // button was held. Hand over a Finder drag that began after
                    // that press, then cancel it here.
                    if self.buttons & 1 == 0 {
                        return;
                    }
                    let paths = if pasteboard::drag_count() == self.remote_drag_base {
                        Vec::new()
                    } else {
                        pasteboard::drag_files()
                    };
                    if paths.is_empty() {
                        return;
                    }
                    match passany_core::emit(LocalEv::DragFiles { paths }) {
                        Ok(()) => {}
                        Err(LocalEv::DragFiles { paths }) => self.pending_drag = Some(paths),
                        Err(_) => {}
                    }
                    passany_core::INPUT_WAKE.notify();
                    post_key(passany_core::keys::HID_ESCAPE, true);
                    post_key(passany_core::keys::HID_ESCAPE, false);
                    // Let the injected button go once Finder has left its drag
                    // loop, so the cancelled drag cannot drop anything here.
                    let (x, y) = self.remote_xy;
                    self.buttons &= !1;
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(150));
                        autoreleasepool(|| {
                            post_mouse(x, y, CGEventType::LeftMouseUp, CGMouseButton::Left, 0)
                        });
                    });
                }
                Apply::Key { hid, down } => {
                    note_remote_activity();
                    post_key(hid, down);
                }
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
        });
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
    use super::{
        far_from_park, find_recent_remote_key, find_recent_remote_post, key_kind, RemoteKeyPost,
        RemotePost, REMOTE_KEY_TTL, REMOTE_POST_TTL,
    };
    use core_graphics::event::CGEventType;
    use core_graphics::geometry::CGPoint;
    use std::time::{Duration, Instant};

    #[test]
    fn repin_waits_for_a_long_drift() {
        // Recorded: samples 3-80px from park were each warped back by a 1px rule.
        assert!(!far_from_park((942.4, 544.6), (864, 558)));
        assert!(!far_from_park((1063.0, 558.0), (864, 558)));
        assert!(far_from_park((1064.0, 558.0), (864, 558)));
        assert!(far_from_park((864.0, 300.0), (864, 558)));
        assert!(!far_from_park((0.0, 0.0), (i64::MIN, i64::MIN)));
    }

    #[test]
    fn remote_post_match_requires_kind_and_short_position_window() {
        let at = Instant::now();
        let posts = [RemotePost {
            x: 300.0,
            y: 400.0,
            kind: super::mouse_kind(CGEventType::LeftMouseDown),
            at,
        }];
        assert_eq!(
            find_recent_remote_post(
                &posts,
                at + Duration::from_millis(100),
                CGEventType::LeftMouseDown,
                CGPoint::new(301.0, 401.0),
            ),
            Some(0)
        );
        // A move at the same point must not consume a button-down record.
        assert_eq!(
            find_recent_remote_post(
                &posts,
                at + Duration::from_millis(100),
                CGEventType::MouseMoved,
                CGPoint::new(300.0, 400.0),
            ),
            None
        );
        assert_eq!(
            find_recent_remote_post(
                &posts,
                at + Duration::from_millis(100),
                CGEventType::LeftMouseUp,
                CGPoint::new(300.0, 400.0),
            ),
            None
        );
        assert_eq!(
            find_recent_remote_post(
                &posts,
                at + Duration::from_millis(100),
                CGEventType::LeftMouseDown,
                CGPoint::new(302.0, 400.0),
            ),
            None
        );
        let drag_posts = [RemotePost {
            x: 300.0,
            y: 400.0,
            kind: super::mouse_kind(CGEventType::LeftMouseDragged),
            at,
        }];
        assert_eq!(
            find_recent_remote_post(
                &drag_posts,
                at + Duration::from_millis(100),
                CGEventType::MouseMoved,
                CGPoint::new(300.0, 400.0),
            ),
            Some(0)
        );
        // Once the window-server queue is older than the TTL, a local event is
        // allowed to reclaim the cursor instead of being hidden forever.
        assert_eq!(
            find_recent_remote_post(
                &posts,
                at + REMOTE_POST_TTL + Duration::from_millis(1),
                CGEventType::LeftMouseDown,
                CGPoint::new(300.0, 400.0),
            ),
            None
        );
    }

    #[test]
    fn remote_key_match_requires_exact_code_direction_kind_and_ttl() {
        let at = Instant::now();
        let keys = [RemoteKeyPost {
            code: 0x00,
            down: true,
            kind: key_kind(CGEventType::KeyDown),
            at,
        }];
        assert_eq!(
            find_recent_remote_key(
                &keys,
                at + Duration::from_millis(50),
                0x00,
                true,
                CGEventType::KeyDown,
            ),
            Some(0)
        );
        assert_eq!(
            find_recent_remote_key(
                &keys,
                at + Duration::from_millis(50),
                0x01,
                true,
                CGEventType::KeyDown,
            ),
            None
        );
        let modifier_keys = [RemoteKeyPost {
            code: 0x38,
            down: true,
            kind: key_kind(CGEventType::FlagsChanged),
            at,
        }];
        assert_eq!(
            find_recent_remote_key(
                &modifier_keys,
                at + Duration::from_millis(50),
                0x38,
                true,
                CGEventType::FlagsChanged,
            ),
            Some(0)
        );
        assert_eq!(
            find_recent_remote_key(
                &keys,
                at + Duration::from_millis(50),
                0x00,
                false,
                CGEventType::KeyDown,
            ),
            None
        );
        assert_eq!(
            find_recent_remote_key(
                &keys,
                at + Duration::from_millis(50),
                0x00,
                true,
                CGEventType::KeyUp,
            ),
            None
        );
        assert_eq!(
            find_recent_remote_key(
                &keys,
                at + REMOTE_KEY_TTL + Duration::from_millis(1),
                0x00,
                true,
                CGEventType::KeyDown,
            ),
            None
        );
    }
}
