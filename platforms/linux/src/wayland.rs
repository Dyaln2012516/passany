// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 鐚涚爜 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ashpd::desktop::input_capture::{
    Barrier, Capabilities, ConnectToEISOptions, CreateSessionOptions, EnableOptions,
    GetZonesOptions, InputCapture, SetPointerBarriersOptions,
};
use ashpd::desktop::remote_desktop::{
    Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions,
};
use passany_core::{Apply, Backend, Clip, LocalEv, PasteSlot, ScreenInfo};
use reis::ei;
use reis::event::{DeviceCapability, EiEvent};

use crate::keys::{evdev_from_hid, hid_from_evdev};
use crate::screens::drm_screens;
use crate::uinput::UInput;

pub struct Wayland {
    cmds: Sender<Apply>,
    events: Receiver<LocalEv>,
    screens: Vec<ScreenInfo>,
}

impl Wayland {
    pub fn open(paste_slot: Arc<PasteSlot>, paste_tx: Sender<u64>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let screens = drm_screens();
        thread::Builder::new()
            .name("passany-wayland".into())
            .spawn(move || {
                worker(cmd_rx, ev_tx, paste_slot, paste_tx);
            })
            .ok();
        Self {
            cmds: cmd_tx,
            events: ev_rx,
            screens,
        }
    }
}

impl Backend for Wayland {
    fn screens(&mut self) -> Vec<ScreenInfo> {
        if self.screens.is_empty() {
            self.screens = drm_screens();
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

    fn apply(&mut self, ev: Apply) {
        let _ = self.cmds.send(ev);
    }

    fn permissions(&self) -> String {
        "Wayland via the XDG remote-desktop and input-capture portals, with uinput if the portal is unavailable"
            .into()
    }
}

struct Injector {
    desktop: RemoteDesktop,
    session: ashpd::desktop::Session<RemoteDesktop>,
}

fn worker(
    cmds: Receiver<Apply>,
    events: Sender<LocalEv>,
    slot: Arc<PasteSlot>,
    paste_tx: Sender<u64>,
) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut injector: Option<Injector> = None;
    let mut uinput: Option<UInput> = None;
    let mut cursor = (0.0f32, 0.0f32);
    let mut buttons = 0u8;
    let mut park: Option<(f32, f32)> = None;
    let mut clip_at = Instant::now() - Duration::from_secs(10);
    let mut last_clip = String::new();
    let clip_slot = slot;
    let clip_tx = paste_tx;
    loop {
        while let Ok(cmd) = cmds.try_recv() {
            match cmd {
                Apply::Capture(true) => {
                    if let Ok(stream) = rt.block_on(open_eis()) {
                        spawn_eis(stream, events.clone(), park);
                    }
                }
                Apply::Capture(false) => park = None,
                Apply::Warp { x, y } => {
                    park = Some((x, y));
                    move_to(&rt, &mut injector, &mut uinput, &mut cursor, x, y);
                }
                Apply::Mouse {
                    x,
                    y,
                    buttons: next,
                    wheel,
                    wheel_h,
                } => {
                    move_to(&rt, &mut injector, &mut uinput, &mut cursor, x, y);
                    sync_buttons(&rt, &mut injector, &mut uinput, &mut buttons, next);
                    if wheel != 0 {
                        scroll(&rt, &injector, &mut uinput, wheel);
                    }
                    let _ = wheel_h;
                }
                Apply::Key { hid, down } => key_ev(&rt, &injector, &mut uinput, hid, down),
                Apply::Clipboard(clip) => {
                    if let Some(text) = clip.text {
                        wl_copy("text/plain", text.as_bytes());
                        last_clip = text;
                    }
                    if let Some(html) = clip.html {
                        wl_copy("text/html", html.as_bytes());
                    }
                    if let Some(png) = clip.png {
                        wl_copy("image/png", &png);
                    }
                }
                Apply::ArmFiles { id, .. } => {
                    crate::wlclip::offer(id, clip_tx.clone(), clip_slot.clone());
                }
                // Dropping files and handing off a file drag are not implemented on Linux yet.
                Apply::DropFiles { .. } | Apply::QueryDrag => {}
            }
        }
        if clip_at.elapsed() > Duration::from_millis(400) {
            clip_at = Instant::now();
            if let Some(text) =
                wl_paste("text/plain;charset=utf-8").or_else(|| wl_paste("text/plain"))
            {
                if let Ok(text) = String::from_utf8(text) {
                    if text != last_clip && !text.is_empty() {
                        last_clip = text.clone();
                        let mut clip = Clip {
                            text: Some(text),
                            ..Clip::default()
                        };
                        if let Some(html) =
                            wl_paste("text/html").and_then(|b| String::from_utf8(b).ok())
                        {
                            clip.html = Some(html);
                        }
                        if let Some(rtf) =
                            wl_paste("text/rtf").and_then(|b| String::from_utf8(b).ok())
                        {
                            clip.rtf = Some(rtf);
                        }
                        clip.png = wl_paste("image/png");
                        let _ = events.send(LocalEv::Clipboard(clip));
                    }
                }
            }
            if let Some(list) = wl_paste("text/uri-list") {
                if let Ok(text) = String::from_utf8(list) {
                    let paths: Vec<_> = text.lines().filter_map(crate_file_uri).collect();
                    if !paths.is_empty() {
                        let _ = events.send(LocalEv::Files(paths));
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(4));
    }
}

fn move_to(
    rt: &tokio::runtime::Runtime,
    injector: &mut Option<Injector>,
    uinput: &mut Option<UInput>,
    cursor: &mut (f32, f32),
    x: f32,
    y: f32,
) {
    let dx = x - cursor.0;
    let dy = y - cursor.1;
    *cursor = (x, y);
    if dx.abs() < 0.5 && dy.abs() < 0.5 {
        return;
    }
    if injector.is_none() {
        *injector = rt.block_on(open_remote()).ok();
    }
    if let Some(inj) = injector {
        let desktop = &inj.desktop;
        let session = &inj.session;
        if rt
            .block_on(desktop.notify_pointer_motion(
                session,
                dx as f64,
                dy as f64,
                Default::default(),
            ))
            .is_ok()
        {
            return;
        }
    }
    if uinput.is_none() {
        *uinput = UInput::open().ok();
    }
    if let Some(dev) = uinput {
        dev.rel(dx as i32, dy as i32);
    }
}

fn sync_buttons(
    rt: &tokio::runtime::Runtime,
    injector: &mut Option<Injector>,
    uinput: &mut Option<UInput>,
    buttons: &mut u8,
    next: u8,
) {
    let changed = *buttons ^ next;
    for i in 0..3u8 {
        if changed & (1 << i) == 0 {
            continue;
        }
        let down = next & (1 << i) != 0;
        let code = match i {
            0 => 0x110,
            1 => 0x112,
            _ => 0x111,
        };
        if let Some(inj) = injector.as_ref() {
            let state = if down {
                KeyState::Pressed
            } else {
                KeyState::Released
            };
            if rt
                .block_on(inj.desktop.notify_pointer_button(
                    &inj.session,
                    code,
                    state,
                    Default::default(),
                ))
                .is_ok()
            {
                continue;
            }
        }
        if uinput.is_none() {
            *uinput = UInput::open().ok();
        }
        if let Some(dev) = uinput {
            dev.button(i, down);
        }
    }
    *buttons = next;
}

fn scroll(
    rt: &tokio::runtime::Runtime,
    injector: &Option<Injector>,
    uinput: &mut Option<UInput>,
    wheel: i16,
) {
    if let Some(inj) = injector {
        if rt
            .block_on(inj.desktop.notify_pointer_axis_discrete(
                &inj.session,
                Axis::Vertical,
                wheel as i32,
                Default::default(),
            ))
            .is_ok()
        {
            return;
        }
    }
    if uinput.is_none() {
        *uinput = UInput::open().ok();
    }
    if let Some(dev) = uinput {
        dev.wheel(wheel as i32);
    }
}

fn key_ev(
    rt: &tokio::runtime::Runtime,
    injector: &Option<Injector>,
    uinput: &mut Option<UInput>,
    hid: u16,
    down: bool,
) {
    let Some(code) = evdev_from_hid(hid) else {
        return;
    };
    if let Some(inj) = injector {
        let state = if down {
            KeyState::Pressed
        } else {
            KeyState::Released
        };
        if rt
            .block_on(inj.desktop.notify_keyboard_keycode(
                &inj.session,
                code as i32,
                state,
                Default::default(),
            ))
            .is_ok()
        {
            return;
        }
    }
    if uinput.is_none() {
        *uinput = UInput::open().ok();
    }
    if let Some(dev) = uinput {
        dev.key(hid, down);
    }
}

async fn open_remote() -> Result<Injector, String> {
    let desktop = RemoteDesktop::new().await.map_err(|e| e.to_string())?;
    let session = desktop
        .create_session(Default::default())
        .await
        .map_err(|e| e.to_string())?;
    desktop
        .select_devices(
            &session,
            SelectDevicesOptions::default().set_devices(DeviceType::KEYBOARD | DeviceType::POINTER),
        )
        .await
        .map_err(|e| e.to_string())?;
    desktop
        .start(&session, None, Default::default())
        .await
        .map_err(|e| e.to_string())?
        .response()
        .map_err(|e| e.to_string())?;
    Ok(Injector { desktop, session })
}

async fn open_eis() -> Result<UnixStream, String> {
    let portal = InputCapture::new().await.map_err(|e| e.to_string())?;
    let opts = CreateSessionOptions::default()
        .set_capabilities(Capabilities::KEYBOARD | Capabilities::POINTER);
    let (session, _) = portal
        .create_session(None, opts)
        .await
        .map_err(|e| e.to_string())?;
    let zones = portal
        .zones(&session, GetZonesOptions::default())
        .await
        .map_err(|e| e.to_string())?
        .response()
        .map_err(|e| e.to_string())?;
    let mut barriers = Vec::new();
    for (n, region) in zones.regions().iter().enumerate() {
        let x = region.x_offset();
        let y = region.y_offset();
        let w = region.width() as i32;
        let h = region.height() as i32;
        let id = std::num::NonZeroU32::new((n as u32) * 4 + 1).unwrap();
        barriers.push(Barrier::new(id, (x, y, x + w, y)));
        barriers.push(Barrier::new(
            std::num::NonZeroU32::new(id.get() + 1).unwrap(),
            (x, y + h, x + w, y + h),
        ));
        barriers.push(Barrier::new(
            std::num::NonZeroU32::new(id.get() + 2).unwrap(),
            (x, y, x, y + h),
        ));
        barriers.push(Barrier::new(
            std::num::NonZeroU32::new(id.get() + 3).unwrap(),
            (x + w, y, x + w, y + h),
        ));
    }
    if !barriers.is_empty() {
        let _ = portal
            .set_pointer_barriers(
                &session,
                &barriers,
                zones.zone_set(),
                SetPointerBarriersOptions::default(),
            )
            .await
            .map_err(|e| e.to_string())?
            .response();
    }
    portal
        .enable(&session, EnableOptions::default())
        .await
        .map_err(|e| e.to_string())?;
    let fd: OwnedFd = portal
        .connect_to_eis(&session, ConnectToEISOptions::default())
        .await
        .map_err(|e| e.to_string())?;
    // Keep the portal session alive for the process lifetime.
    Box::leak(Box::new((portal, session)));
    Ok(UnixStream::from(fd))
}

fn spawn_eis(stream: UnixStream, events: Sender<LocalEv>, park: Option<(f32, f32)>) {
    thread::Builder::new()
        .name("passany-ei".into())
        .spawn(move || {
            let Ok(context) = ei::Context::new(stream) else {
                return;
            };
            let Ok((_conn, iterator)) =
                context.handshake_blocking("passany", ei::handshake::ContextType::Receiver)
            else {
                return;
            };
            let mut pos = park.unwrap_or((0.0, 0.0));
            for event in iterator {
                let Ok(event) = event else { break };
                match event {
                    EiEvent::SeatAdded(evt) => {
                        evt.seat.bind_capabilities(
                            DeviceCapability::Pointer
                                | DeviceCapability::PointerAbsolute
                                | DeviceCapability::Keyboard
                                | DeviceCapability::Button
                                | DeviceCapability::Scroll,
                        );
                        let _ = context.flush();
                    }
                    EiEvent::PointerMotion(ev) => {
                        pos.0 += ev.dx;
                        pos.1 += ev.dy;
                        let _ = events.send(LocalEv::Motion {
                            x: pos.0,
                            y: pos.1,
                            delta: None,
                        });
                    }
                    EiEvent::PointerMotionAbsolute(ev) => {
                        pos = (ev.dx_absolute, ev.dy_absolute);
                        let _ = events.send(LocalEv::Motion {
                            x: pos.0,
                            y: pos.1,
                            delta: None,
                        });
                    }
                    EiEvent::Button(ev) => {
                        let button = match ev.button {
                            0x110 => 0,
                            0x112 => 1,
                            0x111 => 2,
                            _ => continue,
                        };
                        let down = matches!(ev.state, ei::button::ButtonState::Press);
                        let _ = events.send(LocalEv::Button { button, down });
                    }
                    EiEvent::KeyboardKey(ev) => {
                        if let Some(hid) = hid_from_evdev(ev.key as u16) {
                            let down = matches!(ev.state, ei::keyboard::KeyState::Press);
                            let _ = events.send(LocalEv::Key { hid, down, mods: 0 });
                        }
                    }
                    EiEvent::ScrollDiscrete(ev) if ev.discrete_dy != 0 => {
                        let _ = events.send(LocalEv::Wheel {
                            dy: ev.discrete_dy as i16,
                            dx: 0,
                        });
                    }
                    _ => {}
                }
            }
        })
        .ok();
}

fn wl_paste(mime: &str) -> Option<Vec<u8>> {
    let out = std::process::Command::new("wl-paste")
        .args(["-n", "-t", mime])
        .output()
        .ok()?;
    if out.status.success() && !out.stdout.is_empty() {
        Some(out.stdout)
    } else {
        None
    }
}

fn wl_copy(mime: &str, data: &[u8]) {
    if let Ok(mut child) = std::process::Command::new("wl-copy")
        .args(["-t", mime])
        .stdin(std::process::Stdio::piped())
        .spawn()
    {
        if let Some(stdin) = child.stdin.as_mut() {
            use std::io::Write;
            let _ = stdin.write_all(data);
        }
    }
}

fn crate_file_uri(line: &str) -> Option<std::path::PathBuf> {
    let rest = line.trim().strip_prefix("file://")?;
    Some(std::path::PathBuf::from(rest))
}
