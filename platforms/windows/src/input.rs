// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use passany_core::keys;
use passany_core::{Apply, Backend, LocalEv, PasteSlot, ScreenInfo};
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, PeekMessageW,
    PostThreadMessageW, SetCursorPos, SetWindowsHookExW, TranslateMessage, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_MOUSEHWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::clipboard::{self, Formats};
use crate::display;
use crate::keys::{hid_from_vk, vk_from_hid};

/// Marks `SendInput` events we created so the hooks do not swallow them.
const PASSANY_EXTRA: usize = 0x5041_5353;

static CAPTURE: AtomicBool = AtomicBool::new(false);
/// Modifiers the hook has seen. `GetAsyncKeyState` stays 0 while capture swallows them.
static HOOK_MODS: AtomicU8 = AtomicU8::new(0);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
static KEY_HOOK: Mutex<usize> = Mutex::new(0);
static MOUSE_HOOK: Mutex<usize> = Mutex::new(0);
static BUTTONS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static EVENTS: Mutex<Option<Sender<LocalEv>>> = Mutex::new(None);
/// Left button as the user holds it (hook view, not injected by us).
static LOCAL_LEFT: AtomicBool = AtomicBool::new(false);
static LAST_XY: AtomicU64 = AtomicU64::new(u64::MAX);

#[link(name = "user32")]
unsafe extern "system" {
    fn GetClipboardSequenceNumber() -> u32;
}

/// Movement since the previous local hook event, so core can tell an outward
/// push from a hover. The first local event after a capture has none.
///
/// Captured (remote-driving) events: pt minus where the cursor still is. The
/// hook swallows every captured move, so GetCursorPos is the spot this report
/// is relative to: the edge until SetCursorPos(park) lands, then park. "pt
/// minus park" read the ~19 edge samples still in flight after a crossing as
/// -1280px each and flung the Mac cursor to its far edge.
fn local_delta(x: i32, y: i32) -> Option<(f32, f32)> {
    if CAPTURE.load(Ordering::Relaxed) {
        LAST_XY.store(u64::MAX, Ordering::Relaxed);
        let mut cur = POINT::default();
        if unsafe { GetCursorPos(&mut cur) }.is_err() {
            return None;
        }
        return Some(passany_core::pointer::captured_delta((x, y), (cur.x, cur.y)));
    }
    let now = ((x as u32 as u64) << 32) | y as u32 as u64;
    let last = LAST_XY.swap(now, Ordering::Relaxed);
    if last == u64::MAX {
        return None;
    }
    Some((
        x as f32 - (last >> 32) as u32 as i32 as f32,
        y as f32 - last as u32 as i32 as f32,
    ))
}
pub struct Host {
    pub backend: Box<dyn Backend>,
    pub paste_rx: mpsc::Receiver<u64>,
    pub paste_slot: Arc<PasteSlot>,
    pub note: String,
    pub permissions_ok: bool,
}

struct Win {
    events: Receiver<LocalEv>,
    cmds: Sender<Apply>,
    screens: Vec<ScreenInfo>,
}

pub fn open() -> Host {
    let slot = Arc::new(PasteSlot::default());
    let (paste_tx, paste_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    *EVENTS.lock().unwrap() = Some(ev_tx);
    let slot2 = slot.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("passany-win".into())
        .spawn(move || os_thread(cmd_rx, slot2, paste_tx, ready_tx))
        .ok();
    let _ = ready_rx.recv_timeout(Duration::from_secs(2));
    let backend = Win {
        events: ev_rx,
        cmds: cmd_tx,
        screens: display::screens(),
    };
    Host {
        backend: Box::new(backend),
        paste_rx,
        paste_slot: slot,
        note: String::new(),
        // Checked in the background right after start; netsh is slow.
        permissions_ok: true,
    }
}

pub fn nics() -> Vec<passany_core::Nic> {
    use std::net::{IpAddr, Ipv4Addr};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GET_ADAPTERS_ADDRESSES_FLAGS, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let mut len = 16 * 1024u32;
    let mut buf = vec![0u8; len as usize];
    let mut out = Vec::new();
    let mut other = Vec::new();
    unsafe {
        let mut rc = GetAdaptersAddresses(
            AF_INET.0 as u32,
            GET_ADAPTERS_ADDRESSES_FLAGS(0),
            None,
            Some(buf.as_mut_ptr() as *mut _),
            &mut len,
        );
        if rc == 111u32 {
            buf.resize(len as usize, 0);
            rc = GetAdaptersAddresses(
                AF_INET.0 as u32,
                GET_ADAPTERS_ADDRESSES_FLAGS(0),
                None,
                Some(buf.as_mut_ptr() as *mut _),
                &mut len,
            );
        }
        if rc != 0 {
            return out;
        }
        let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            let adapter = &*cur;
            let name = adapter.AdapterName;
            let name = std::ffi::CStr::from_ptr(name.0 as *const i8)
                .to_string_lossy()
                .into_owned();
            // IF_TYPE_ETHERNET_CSMACD = 6, IF_TYPE_IEEE80211 = 71.
            let wired = adapter.IfType == 6;
            // Only real LAN links: Ethernet or Wi-Fi with a gateway. Docker/Hyper-V/VPN
            // adapters have none, and advertising their address made pairing unreachable.
            let real = (wired || adapter.IfType == 71) && !adapter.FirstGatewayAddress.is_null();
            let mut addr = adapter.FirstUnicastAddress;
            while !addr.is_null() {
                let unicast = &*addr;
                if !unicast.Address.lpSockaddr.is_null()
                    && (*unicast.Address.lpSockaddr).sa_family == AF_INET
                {
                    let sa = &*(unicast.Address.lpSockaddr as *const SOCKADDR_IN);
                    let ip = Ipv4Addr::from(u32::from_be(sa.sin_addr.S_un.S_addr));
                    if !ip.is_loopback() {
                        let nic = passany_core::Nic {
                            name: name.clone(),
                            ip: IpAddr::V4(ip),
                            wired,
                        };
                        if real {
                            out.push(nic);
                        } else {
                            other.push(nic);
                        }
                    }
                }
                addr = unicast.Next;
            }
            cur = adapter.Next;
        }
    }
    if out.is_empty() {
        out = other;
    }
    out.sort_by_key(|n| if n.wired { 0 } else { 1 });
    out
}

fn os_thread(
    cmds: Receiver<Apply>,
    slot: Arc<PasteSlot>,
    paste_tx: Sender<u64>,
    ready: Sender<()>,
) {
    unsafe {
        let key = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), None, 0);
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0);
        if let Ok(hook) = key {
            *KEY_HOOK.lock().unwrap() = hook.0 as usize;
        }
        if let Ok(hook) = mouse {
            *MOUSE_HOOK.lock().unwrap() = hook.0 as usize;
        }
    }
    let _hwnd = clipboard::install(slot.clone(), paste_tx.clone());
    // PowerShell takes a second or more; the hooks must not wait on it.
    std::thread::spawn(crate::firewall::ensure_inbound);
    crate::drag::install();
    let formats = clipboard::formats();
    std::thread::Builder::new()
        .name("passany-clip".into())
        .spawn(move || clip_loop(formats))
        .ok();
    // Create the thread queue before anyone posts to it, then publish the id.
    unsafe {
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
    }
    let _ = ready.send(());
    loop {
        while let Ok(cmd) = cmds.try_recv() {
            apply_os(cmd, &formats, &slot, &paste_tx);
        }
        unsafe {
            let mut msg = MSG::default();
            // Blocks until a hook message or a posted apply. No 4ms sleep.
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                break;
            }
            if msg.message == WM_APP {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn clip_loop(formats: Formats) {
    let mut last_clip = String::new();
    let mut last_files = String::new();
    let mut last_seq = u32::MAX;
    loop {
        std::thread::sleep(Duration::from_millis(300));
        // Skip the full OpenClipboard/copy when nothing changed.
        let seq = unsafe { GetClipboardSequenceNumber() };
        if seq == last_seq {
            continue;
        }
        last_seq = seq;
        if let Some(clip) = clipboard::read(&formats) {
            let key = clip.text.clone().unwrap_or_default();
            if !clip.private && key != last_clip {
                last_clip = key;
                push(LocalEv::Clipboard(clip));
            }
        }
        if let Some(paths) = clipboard::copied_files() {
            let key = paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n");
            if key != last_files {
                last_files = key;
                push(LocalEv::Files(paths));
            }
        }
    }
}

fn wake_os() {
    let tid = HOOK_THREAD.load(Ordering::SeqCst);
    if tid == 0 {
        return;
    }
    unsafe {
        let _ = PostThreadMessageW(tid, WM_APP, WPARAM(0), LPARAM(0));
    }
}

fn apply_os(cmd: Apply, formats: &Formats, slot: &Arc<PasteSlot>, paste_tx: &Sender<u64>) {
    match cmd {
        Apply::Clipboard(clip) => clipboard::write(&clip, formats),
        Apply::ArmFiles { id, .. } => {
            let _ = (slot, paste_tx, formats);
            clipboard::arm_hdrop(id);
        }
        Apply::DropFiles { paths, x, y } => {
            // A copy to another drive can take a while; the hook thread must
            // keep pumping or Windows starts dropping our hooks.
            std::thread::spawn(move || {
                use windows::Win32::System::Com::{
                    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
                };
                let inited = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
                crate::drag::place_drop(&paths, x, y);
                if inited {
                    unsafe { CoUninitialize() };
                }
            });
        }
        other => apply_input(other),
    }
}

fn apply_input(cmd: Apply) {
    match cmd {
        Apply::Capture(on) => {
            CAPTURE.store(on, Ordering::Relaxed);
            if on && LOCAL_LEFT.load(Ordering::Relaxed) {
                if crate::drag::has_paths() {
                    hand_off_drag();
                } else if crate::drag::drag_from_explorer() {
                    // The edge target missed the OLE drag: ask Explorer which
                    // items are selected in the window the drag started in.
                    std::thread::spawn(|| {
                        let paths = crate::drag::explorer_selection();
                        eprintln!("drag: Explorer selection has {} item(s)", paths.len());
                        if !paths.is_empty() && CAPTURE.load(Ordering::Relaxed) {
                            push(LocalEv::DragFiles { paths });
                            cancel_explorer_drag();
                        }
                    });
                }
            } else {
                crate::drag::forget();
            }
        }
        Apply::Warp { x, y } => unsafe {
            let _ = SetCursorPos(x.round() as i32, y.round() as i32);
        },
        Apply::Mouse {
            x,
            y,
            buttons,
            wheel,
            wheel_h,
        } => {
            // Downs before the move, ups after it. Button events carry
            // absolute coordinates so they do not add a relative jump.
            let prev = BUTTONS.load(Ordering::Relaxed);
            let changed = prev ^ buttons;
            let place = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE;
            for (bit, down_flag, data) in [
                (0u8, MOUSEEVENTF_LEFTDOWN, 0u32),
                (1, MOUSEEVENTF_MIDDLEDOWN, 0),
                (2, MOUSEEVENTF_RIGHTDOWN, 0),
                (3, MOUSEEVENTF_XDOWN, 1u32), // XBUTTON1
                (4, MOUSEEVENTF_XDOWN, 2u32), // XBUTTON2
            ] {
                if changed & (1 << bit) != 0 && buttons & (1 << bit) != 0 {
                    send_mouse(x, y, data, down_flag | place);
                }
            }
            send_mouse(x, y, 0, place);
            for (bit, up_flag, data) in [
                (0u8, MOUSEEVENTF_LEFTUP, 0u32),
                (1, MOUSEEVENTF_MIDDLEUP, 0),
                (2, MOUSEEVENTF_RIGHTUP, 0),
                (3, MOUSEEVENTF_XUP, 1u32), // XBUTTON1
                (4, MOUSEEVENTF_XUP, 2u32), // XBUTTON2
            ] {
                if changed & (1 << bit) != 0 && buttons & (1 << bit) == 0 {
                    send_mouse(x, y, data, up_flag | place);
                }
            }
            BUTTONS.store(buttons, Ordering::Relaxed);
            if wheel != 0 {
                send_wheel(wheel, false);
            }
            if wheel_h != 0 {
                send_wheel(wheel_h, true);
            }
        }
        Apply::Key { hid, down } => {
            if let Some(vk) = vk_from_hid(hid) {
                send_key(vk, down);
            }
        }
        _ => {}
    }
}

/// Explorer showed us its files at the edge and the cursor has crossed:
/// give the files to the session and cancel Explorer's own drag with Escape.
fn hand_off_drag() {
    let Some(paths) = crate::drag::take_paths() else {
        return;
    };
    // Keep the edge strip until cancel_explorer_drag finishes: Capture also
    // warps the cursor to the park point (often the screen centre). A left-up
    // there would drop onto the desktop unless we land on DROPEFFECT_NONE.
    eprintln!("drag: handing {} item(s) to the session", paths.len());
    push(LocalEv::DragFiles { paths });
    cancel_explorer_drag();
}

/// Escape ends Explorer's drag loop without a drop. Then release the left
/// button for Windows itself (the hook swallowed the real release). Do that
/// over our edge IDropTarget so a leftover OLE drag cannot land on the
/// desktop or another window under the park point.
fn cancel_explorer_drag() {
    send_key(0x1B, true);
    send_key(0x1B, false);
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(150));
        if let Some((x, y)) = crate::drag::ensure_reject_point() {
            eprintln!("drag: reject left-up at {x},{y}");
            unsafe {
                let _ = SetCursorPos(x, y);
            }
            // Let OLE see DragEnter on our target before the button comes up.
            std::thread::sleep(Duration::from_millis(40));
        }
        send_mouse(0.0, 0.0, 0, MOUSEEVENTF_LEFTUP);
        crate::drag::hide();
    });
}

/// The edge target just read Explorer's files (hook thread).
pub fn drag_seen() {
    if CAPTURE.load(Ordering::Relaxed) && LOCAL_LEFT.load(Ordering::Relaxed) {
        hand_off_drag();
    }
}

fn send_key(vk: u16, down: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, KEYEVENTF_EXTENDEDKEY, MAPVK_VK_TO_VSC_EX,
    };
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC_EX) };
    let mut flags = if down {
        Default::default()
    } else {
        KEYEVENTF_KEYUP
    };
    if crate::keys::is_extended(vk) || scan & 0xff00 == 0xe000 {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: (scan & 0xff) as u16,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: PASSANY_EXTRA,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_mouse(
    x: f32,
    y: f32,
    data: u32,
    mut flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS,
) {
    let (dx, dy) = if flags.contains(MOUSEEVENTF_ABSOLUTE) {
        flags |= MOUSEEVENTF_VIRTUALDESK;
        let (origin_x, origin_y, width, height) = virtual_screen();
        passany_core::topology::absolute_desktop(x, y, origin_x, origin_y, width, height)
    } else {
        (x as i32, y as i32)
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: PASSANY_EXTRA,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_wheel(wheel: i16, horizontal: bool) {
    let flags = if horizontal {
        MOUSEEVENTF_HWHEEL
    } else {
        MOUSEEVENTF_WHEEL
    };
    send_mouse(0.0, 0.0, wheel as i32 as u32, flags);
}

fn virtual_screen() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    }
}

unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if info.dwExtraInfo == PASSANY_EXTRA || info.flags.contains(LLKHF_INJECTED) {
            return CallNextHookEx(key_hook_handle(), code, wparam, lparam);
        }
        let vk = info.vkCode as u16;
        let down = (info.flags & LLKHF_UP) == Default::default();
        note_hook_mod(vk, down);
        let hook_mods = HOOK_MODS.load(Ordering::SeqCst);
        let async_mods = current_mods();
        let mods = hook_mods | async_mods;
        let hid = hid_from_vk(vk);
        let emergency = keys::emergency_hotkey(hid, vk, down, hook_mods, async_mods);
        if emergency {
            // Drop capture inside the hook. The state machine runs later, and
            // GetAsyncKeyState is still 0 for the modifiers we swallowed.
            CAPTURE.store(false, Ordering::SeqCst);
        }
        if let Some(hid) = hid {
            push(LocalEv::Key { hid, down, mods });
        } else if emergency {
            push(LocalEv::Key {
                hid: keys::HID_ESCAPE,
                down: true,
                mods: keys::MOD_CTRL | keys::MOD_ALT | keys::MOD_SHIFT,
            });
        }
        if CAPTURE.load(Ordering::SeqCst) && !emergency {
            return LRESULT(1);
        }
    }
    CallNextHookEx(key_hook_handle(), code, wparam, lparam)
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let injected = (info.flags & LLMHF_INJECTED) != 0;
        if info.dwExtraInfo == PASSANY_EXTRA || injected {
            return CallNextHookEx(mouse_hook_handle(), code, wparam, lparam);
        }
        let point = info.pt;
        match wparam.0 as u32 {
            x if x == WM_LBUTTONDOWN => {
                LOCAL_LEFT.store(true, Ordering::Relaxed);
                if !CAPTURE.load(Ordering::Relaxed) {
                    crate::drag::note_down(point.x, point.y);
                }
            }
            x if x == WM_LBUTTONUP => {
                LOCAL_LEFT.store(false, Ordering::Relaxed);
                crate::drag::hide();
                if !CAPTURE.load(Ordering::Relaxed) {
                    crate::drag::forget();
                }
            }
            x if x == WM_MOUSEMOVE
                && LOCAL_LEFT.load(Ordering::Relaxed)
                && !CAPTURE.load(Ordering::Relaxed) =>
            {
                crate::drag::near_edge(point.x, point.y)
            }
            _ => {}
        }
        match wparam.0 as u32 {
            x if x == WM_MOUSEMOVE => push(LocalEv::Motion {
                x: point.x as f32,
                y: point.y as f32,
                delta: local_delta(point.x, point.y),
            }),
            x if x == WM_LBUTTONDOWN => push(LocalEv::Button {
                button: 0,
                down: true,
            }),
            x if x == WM_LBUTTONUP => push(LocalEv::Button {
                button: 0,
                down: false,
            }),
            x if x == WM_MBUTTONDOWN => push(LocalEv::Button {
                button: 1,
                down: true,
            }),
            x if x == WM_MBUTTONUP => push(LocalEv::Button {
                button: 1,
                down: false,
            }),
            x if x == WM_RBUTTONDOWN => push(LocalEv::Button {
                button: 2,
                down: true,
            }),
            x if x == WM_RBUTTONUP => push(LocalEv::Button {
                button: 2,
                down: false,
            }),
            x if x == WM_XBUTTONDOWN => {
                let which = (info.mouseData >> 16) as u16;
                let button = if which == 1 { 3 } else { 4 }; // XBUTTON1/XBUTTON2
                push(LocalEv::Button {
                    button,
                    down: true,
                });
            }
            x if x == WM_XBUTTONUP => {
                let which = (info.mouseData >> 16) as u16;
                let button = if which == 1 { 3 } else { 4 };
                push(LocalEv::Button {
                    button,
                    down: false,
                });
            }
            x if x == WM_MOUSEWHEEL => {
                let delta = (info.mouseData >> 16) as i16;
                push(LocalEv::Wheel {
                    dy: delta,
                    dx: 0,
                });
            }
            x if x == WM_MOUSEHWHEEL => {
                let delta = (info.mouseData >> 16) as i16;
                push(LocalEv::Wheel {
                    dy: 0,
                    dx: delta,
                });
            }
            _ => {}
        }
        if CAPTURE.load(Ordering::Relaxed) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(mouse_hook_handle(), code, wparam, lparam)
}

fn push(ev: LocalEv) {
    let Err(ev) = passany_core::emit(ev) else {
        return;
    };
    if let Some(tx) = EVENTS.lock().ok().and_then(|g| g.as_ref().cloned()) {
        let _ = tx.send(ev);
        passany_core::INPUT_WAKE.notify();
    }
}

fn note_hook_mod(vk: u16, down: bool) {
    loop {
        let cur = HOOK_MODS.load(Ordering::SeqCst);
        let next = keys::track_vk_mod(cur, vk, down);
        if next == cur
            || HOOK_MODS
                .compare_exchange(cur, next, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            return;
        }
    }
}

fn current_mods() -> u8 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
    };
    let mut mods = 0u8;
    unsafe {
        if GetAsyncKeyState(VK_CONTROL.0 as i32) < 0 {
            mods |= keys::MOD_CTRL;
        }
        if GetAsyncKeyState(VK_MENU.0 as i32) < 0 {
            mods |= keys::MOD_ALT;
        }
        if GetAsyncKeyState(VK_SHIFT.0 as i32) < 0 {
            mods |= keys::MOD_SHIFT;
        }
    }
    mods
}

fn key_hook_handle() -> Option<HHOOK> {
    let value = KEY_HOOK.lock().map(|g| *g).unwrap_or(0);
    if value == 0 {
        None
    } else {
        Some(HHOOK(value as *mut _))
    }
}

fn mouse_hook_handle() -> Option<HHOOK> {
    let value = MOUSE_HOOK.lock().map(|g| *g).unwrap_or(0);
    if value == 0 {
        None
    } else {
        Some(HHOOK(value as *mut _))
    }
}

impl Backend for Win {
    fn screens(&mut self) -> Vec<ScreenInfo> {
        if self.screens.is_empty() {
            self.screens = display::screens();
        }
        self.screens.clone()
    }

    fn poll(&mut self, wait: Duration) -> Vec<LocalEv> {
        let mut out = Vec::new();
        if let Ok(ev) = self.events.recv_timeout(wait) {
            out.push(ev);
        }
        while let Ok(ev) = self.events.try_recv() {
            out.push(ev);
        }
        out
    }

    fn wakes(&self) -> bool {
        true
    }

    fn apply(&mut self, ev: Apply) {
        match ev {
            // Work that must run on the message-pumping hook thread.
            Apply::Clipboard(_) | Apply::ArmFiles { .. } | Apply::DropFiles { .. } => {
                let _ = self.cmds.send(ev);
                wake_os();
            }
            // SendInput on this thread. The hook thread stays in GetMessage,
            // so a mouse packet is not waiting on a 4ms sleep.
            other => apply_input(other),
        }
    }

    fn permissions(&self) -> String {
        "Win32 low-level hooks and SendInput. Re-run with --elevated if a UAC desktop swallows input.".into()
    }
}
