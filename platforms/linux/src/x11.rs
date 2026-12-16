// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 鐚涚爜 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use passany_core::keys::{MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_SUPER};
use passany_core::{Apply, Backend, Clip, LocalEv, PasteSlot, ScreenInfo};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    self, ConnectionExt as _, EventMask, GrabMode, PropMode, WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use crate::keys::{hid_from_xcode, xcode_from_hid};

const MASTER: u16 = 1;

pub struct X11 {
    conn: RustConnection,
    root: u32,
    win: u32,
    screens: Vec<ScreenInfo>,
    capture: bool,
    buttons: u8,
    clipboard: u32,
    utf8: u32,
    html: u32,
    rtf: u32,
    png: u32,
    uri: u32,
    targets: u32,
    prop: u32,
    pending: Vec<u32>,
    partial: Clip,
    uris: Vec<std::path::PathBuf>,
    offer: Option<u64>,
    paste_tx: Sender<u64>,
    paste_slot: Arc<PasteSlot>,
    own_clip: bool,
}

impl X11 {
    pub fn open(paste_slot: Arc<PasteSlot>, paste_tx: Sender<u64>) -> Result<Self, String> {
        let (conn, screen) = RustConnection::connect(None).map_err(|e| e.to_string())?;
        let root = conn.setup().roots[screen].root;
        let win = conn.generate_id().map_err(|e| e.to_string())?;
        conn.create_window(
            0,
            win,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &xproto::CreateWindowAux::new(),
        )
        .map_err(|e| e.to_string())?;
        conn.xinput_xi_query_version(2, 2)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        let mask = xinput::XIEventMask::KEY_PRESS
            | xinput::XIEventMask::KEY_RELEASE
            | xinput::XIEventMask::BUTTON_PRESS
            | xinput::XIEventMask::BUTTON_RELEASE
            | xinput::XIEventMask::MOTION;
        conn.xinput_xi_select_events(
            root,
            &[xinput::EventMask {
                deviceid: MASTER,
                mask: vec![mask],
            }],
        )
        .map_err(|e| e.to_string())?;
        let _ = conn
            .xfixes_query_version(5, 0)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        let atom = |conn: &RustConnection, name: &[u8]| -> Result<u32, String> {
            Ok(conn
                .intern_atom(false, name)
                .map_err(|e| e.to_string())?
                .reply()
                .map_err(|e| e.to_string())?
                .atom)
        };
        let clipboard = atom(&conn, b"CLIPBOARD")?;
        let utf8 = atom(&conn, b"UTF8_STRING")?;
        let html = atom(&conn, b"text/html")?;
        let rtf = atom(&conn, b"text/rtf")?;
        let png = atom(&conn, b"image/png")?;
        let uri = atom(&conn, b"text/uri-list")?;
        let targets = atom(&conn, b"TARGETS")?;
        let prop = atom(&conn, b"PASSANY_PROP")?;
        conn.xfixes_select_selection_input(
            root,
            clipboard,
            SelectionEventMask::SET_SELECTION_OWNER,
        )
        .map_err(|e| e.to_string())?;
        conn.flush().map_err(|e| e.to_string())?;
        let mut backend = Self {
            conn,
            root,
            win,
            screens: Vec::new(),
            capture: false,
            buttons: 0,
            clipboard,
            utf8,
            html,
            rtf,
            png,
            uri,
            targets,
            prop,
            pending: Vec::new(),
            partial: Clip::default(),
            uris: Vec::new(),
            offer: None,
            paste_tx,
            paste_slot,
            own_clip: false,
        };
        backend.refresh();
        Ok(backend)
    }

    fn refresh(&mut self) {
        if let Ok(cookie) = self.conn.randr_get_monitors(self.root, true) {
            if let Ok(reply) = cookie.reply() {
                self.screens = reply
                    .monitors
                    .iter()
                    .enumerate()
                    .map(|(i, m)| {
                        let dpi = if m.width_in_millimeters > 0 {
                            m.width as f32 / m.width_in_millimeters as f32 * 25.4
                        } else {
                            96.0
                        };
                        ScreenInfo {
                            index: i as u8,
                            x: m.x as i32,
                            y: m.y as i32,
                            width: m.width as u32,
                            height: m.height as u32,
                            dpi,
                            name: format!("monitor-{i}"),
                        }
                    })
                    .collect();
            }
        }
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) {
        let _ = self
            .conn
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, self.root, x, y, 0);
    }

    fn put(&self, property: u32, type_: u32, data: &[u8]) {
        let _ = self.conn.change_property(
            PropMode::REPLACE,
            self.win,
            property,
            type_,
            8,
            data.len() as u32,
            data,
        );
    }

    fn own_selection(&mut self) {
        let _ = self
            .conn
            .set_selection_owner(self.win, self.clipboard, x11rb::CURRENT_TIME);
        self.own_clip = true;
    }

    fn begin_read(&mut self) {
        self.partial = Clip::default();
        self.uris.clear();
        self.pending = vec![self.utf8, self.html, self.rtf, self.png, self.uri];
        self.convert_next();
    }

    fn convert_next(&mut self) {
        let Some(target) = self.pending.first().copied() else {
            self.finish_read();
            return;
        };
        let _ = self.conn.convert_selection(
            self.win,
            self.clipboard,
            target,
            self.prop,
            x11rb::CURRENT_TIME,
        );
        let _ = self.conn.flush();
    }

    fn finish_read(&mut self) -> Option<LocalEv> {
        if !self.uris.is_empty() {
            return Some(LocalEv::Files(std::mem::take(&mut self.uris)));
        }
        if self.partial.empty() {
            None
        } else {
            Some(LocalEv::Clipboard(std::mem::take(&mut self.partial)))
        }
    }

    fn on_selection_notify(&mut self) -> Option<LocalEv> {
        let target = self.pending.first().copied()?;
        let reply = self
            .conn
            .get_property(
                true,
                self.win,
                self.prop,
                xproto::AtomEnum::ANY,
                0,
                2_000_000,
            )
            .ok()?
            .reply()
            .ok()?;
        if !reply.value.is_empty() {
            if target == self.utf8 {
                self.partial.text = String::from_utf8(reply.value).ok();
            } else if target == self.html {
                self.partial.html = String::from_utf8(reply.value).ok();
            } else if target == self.rtf {
                self.partial.rtf = String::from_utf8(reply.value).ok();
            } else if target == self.png {
                self.partial.png = Some(reply.value);
            } else if target == self.uri {
                if let Ok(text) = String::from_utf8(reply.value) {
                    self.uris = text.lines().filter_map(file_uri).collect();
                }
            }
        }
        self.pending.remove(0);
        if self.pending.is_empty() {
            self.finish_read()
        } else {
            self.convert_next();
            None
        }
    }

    fn serve(&mut self, req: &xproto::SelectionRequestEvent) {
        let property = if req.property == 0 {
            req.target
        } else {
            req.property
        };
        let mut ok = true;
        if req.target == self.targets {
            let atoms = [
                self.targets,
                self.utf8,
                self.html,
                self.rtf,
                self.png,
                self.uri,
            ];
            let mut bytes = Vec::new();
            for atom in atoms {
                bytes.extend_from_slice(&atom.to_ne_bytes());
            }
            let _ = self.conn.change_property(
                PropMode::REPLACE,
                req.requestor,
                property,
                xproto::AtomEnum::ATOM,
                32,
                atoms.len() as u32,
                &bytes,
            );
        } else if req.target == self.uri {
            if let Some(id) = self.offer {
                let _ = self.paste_tx.send(id);
                let paths = self.paste_slot.wait();
                let mut body = String::new();
                for path in paths {
                    body.push_str(&passany_core::transfer::file_uri(&path));
                    body.push('\n');
                }
                self.put_on(req.requestor, property, self.uri, body.as_bytes());
            } else {
                ok = false;
            }
        } else if let Some(data) = self.stored(req.target) {
            self.put_on(req.requestor, property, req.target, &data);
        } else {
            ok = false;
        }
        let notify = xproto::SelectionNotifyEvent {
            response_type: xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: req.time,
            requestor: req.requestor,
            selection: req.selection,
            target: req.target,
            property: if ok { property } else { 0 },
        };
        let _ = self
            .conn
            .send_event(false, req.requestor, EventMask::NO_EVENT, notify);
        let _ = self.conn.flush();
    }

    fn stored(&self, target: u32) -> Option<Vec<u8>> {
        if target == self.utf8 {
            self.partial.text.clone().map(|s| s.into_bytes())
        } else if target == self.html {
            self.partial.html.clone().map(|s| s.into_bytes())
        } else if target == self.rtf {
            self.partial.rtf.clone().map(|s| s.into_bytes())
        } else if target == self.png {
            self.partial.png.clone()
        } else {
            None
        }
    }

    fn put_on(&self, window: u32, property: u32, type_: u32, data: &[u8]) {
        let _ = self.conn.change_property(
            PropMode::REPLACE,
            window,
            property,
            type_,
            8,
            data.len() as u32,
            data,
        );
    }
}

fn file_uri(line: &str) -> Option<std::path::PathBuf> {
    let line = line.trim();
    let rest = line.strip_prefix("file://")?;
    let path = percent_decode(rest);
    if path.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(path))
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Backend for X11 {
    fn screens(&mut self) -> Vec<ScreenInfo> {
        if self.screens.is_empty() {
            self.refresh();
        }
        self.screens.clone()
    }

    fn poll(&mut self, wait: Duration) -> Vec<LocalEv> {
        let fd = {
            use std::os::fd::AsRawFd;
            self.conn.stream().as_raw_fd()
        };
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe {
            libc::poll(&mut pfd, 1, wait.as_millis().min(2_000) as i32);
        }
        let mut out = Vec::new();
        while let Ok(Some(event)) = self.conn.poll_for_event() {
            match event {
                Event::XinputKeyPress(ev) => push_key(&mut out, ev.detail, true, ev.mods.effective),
                Event::XinputKeyRelease(ev) => {
                    push_key(&mut out, ev.detail, false, ev.mods.effective)
                }
                Event::XinputButtonPress(ev) => {
                    push_button(&mut out, ev.detail, true, fp(ev.root_x), fp(ev.root_y))
                }
                Event::XinputButtonRelease(ev) => {
                    push_button(&mut out, ev.detail, false, fp(ev.root_x), fp(ev.root_y))
                }
                Event::XinputMotion(ev) => out.push(LocalEv::Motion {
                    x: fp(ev.root_x),
                    y: fp(ev.root_y),
                    delta: None,
                }),
                Event::XfixesSelectionNotify(ev) => {
                    self.own_clip = ev.owner == self.win;
                    if !self.own_clip {
                        self.begin_read();
                    }
                }
                Event::SelectionNotify(_) => {
                    if let Some(ev) = self.on_selection_notify() {
                        out.push(ev);
                    }
                }
                Event::SelectionClear(_) => self.own_clip = false,
                Event::SelectionRequest(req) => self.serve(&req),
                _ => {}
            }
        }
        let _ = Instant::now();
        out
    }

    fn apply(&mut self, ev: Apply) {
        match ev {
            Apply::Warp { x, y } => {
                self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x as i16, y as i16);
            }
            Apply::Mouse {
                x,
                y,
                buttons,
                wheel,
                wheel_h,
            } => {
                self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x as i16, y as i16);
                self.sync_buttons(buttons);
                if wheel != 0 {
                    let detail = if wheel > 0 { 4 } else { 5 };
                    self.fake(xproto::BUTTON_PRESS_EVENT, detail, 0, 0);
                    self.fake(xproto::BUTTON_RELEASE_EVENT, detail, 0, 0);
                }
                if wheel_h != 0 {
                    let detail = if wheel_h > 0 { 7 } else { 6 };
                    self.fake(xproto::BUTTON_PRESS_EVENT, detail, 0, 0);
                    self.fake(xproto::BUTTON_RELEASE_EVENT, detail, 0, 0);
                }
            }
            Apply::Key { hid, down } => {
                if let Some(code) = xcode_from_hid(hid) {
                    let kind = if down {
                        xproto::KEY_PRESS_EVENT
                    } else {
                        xproto::KEY_RELEASE_EVENT
                    };
                    self.fake(kind, code, 0, 0);
                }
            }
            Apply::Capture(on) => {
                if on && !self.capture {
                    let _ = self.conn.grab_keyboard(
                        false,
                        self.root,
                        x11rb::CURRENT_TIME,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    );
                    let _ = self.conn.grab_pointer(
                        false,
                        self.root,
                        EventMask::POINTER_MOTION
                            | EventMask::BUTTON_PRESS
                            | EventMask::BUTTON_RELEASE,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                        x11rb::NONE,
                        x11rb::NONE,
                        x11rb::CURRENT_TIME,
                    );
                } else if !on && self.capture {
                    let _ = self.conn.ungrab_keyboard(x11rb::CURRENT_TIME);
                    let _ = self.conn.ungrab_pointer(x11rb::CURRENT_TIME);
                }
                self.capture = on;
            }
            Apply::Clipboard(clip) => {
                self.partial = clip.clone();
                if let Some(text) = &clip.text {
                    self.put(self.utf8, self.utf8, text.as_bytes());
                }
                self.own_selection();
            }
            Apply::ArmFiles { id, names } => {
                self.offer = Some(id);
                let text = names.join("\n");
                self.put(self.utf8, self.utf8, text.as_bytes());
                self.own_selection();
            }
            // Dropping files and handing off a file drag are not implemented on Linux yet.
            Apply::DropFiles { .. } | Apply::QueryDrag => {}
        }
        let _ = self.conn.flush();
    }

    fn permissions(&self) -> String {
        "X11 via XInput2, XTest, and XRandR".into()
    }
}

impl X11 {
    fn sync_buttons(&mut self, buttons: u8) {
        let changed = buttons ^ self.buttons;
        for i in 0..3u8 {
            if changed & (1 << i) == 0 {
                continue;
            }
            let down = buttons & (1 << i) != 0;
            let kind = if down {
                xproto::BUTTON_PRESS_EVENT
            } else {
                xproto::BUTTON_RELEASE_EVENT
            };
            self.fake(kind, i + 1, 0, 0);
        }
        self.buttons = buttons;
    }
}

fn fp(v: i32) -> f32 {
    v as f32 / 65536.0
}

fn mods_from_x(effective: u32) -> u8 {
    let mut mods = 0;
    if effective & 4 != 0 {
        mods |= MOD_CTRL;
    }
    if effective & 8 != 0 {
        mods |= MOD_ALT;
    }
    if effective & 1 != 0 {
        mods |= MOD_SHIFT;
    }
    if effective & 64 != 0 {
        mods |= MOD_SUPER;
    }
    mods
}

fn push_key(out: &mut Vec<LocalEv>, detail: u32, down: bool, effective: u32) {
    if let Some(hid) = hid_from_xcode(detail) {
        out.push(LocalEv::Key {
            hid,
            down,
            mods: mods_from_x(effective),
        });
    }
}

fn push_button(out: &mut Vec<LocalEv>, detail: u32, down: bool, x: f32, y: f32) {
    out.push(LocalEv::Motion { x, y, delta: None });
    match detail {
        4 if down => out.push(LocalEv::Wheel { dy: 1, dx: 0 }),
        5 if down => out.push(LocalEv::Wheel { dy: -1, dx: 0 }),
        6 if down => out.push(LocalEv::Wheel { dy: 0, dx: -1 }),
        7 if down => out.push(LocalEv::Wheel { dy: 0, dx: 1 }),
        1..=3 => out.push(LocalEv::Button {
            button: (detail - 1) as u8,
            down,
        }),
        _ => {}
    }
}
