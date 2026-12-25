// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::backend::Apply;
use crate::clipboard::ClipGuard;
use crate::keys::{self, Pressed};
use crate::proto::{Clip, Hello, KeyEv, Mouse, Msg, Offer, OsKind, ScreenInfo};
use crate::topology::{self, Edge, Explicit};
use crate::transfer;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Local,
    Driving(String),
    Driven,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub name: String,
    pub os: OsKind,
    pub online: bool,
    pub screens: Vec<ScreenInfo>,
}

#[derive(Clone, Debug)]
pub enum Action {
    Send(String, Msg),
    Apply(Apply),
    Highlight(String, u8),
}

pub struct Control {
    pub local: String,
    pub os: OsKind,
    pub map_mods: bool,
    pub reverse: bool,
    pub explicit: Vec<Explicit>,
    /// Saved arrangement `(device, x, y)`; empty means the ring.
    pub layout: Vec<(String, f32, f32)>,
    pub devices: Vec<Device>,
    pub mode: Mode,
    pub out_pressed: Pressed,
    pub in_pressed: Pressed,
    pub clips: ClipGuard,
    pub buttons: u8,
    /// Sharing paused from the tray: no edge crossing, no capture, no remote input.
    pub paused: bool,
    park: (f32, f32),
    /// Last point we placed on this machine while it was being driven.
    anchor: (f32, f32),
    /// One local motion can already be queued when a peer takes control. The
    /// network state changes before the backend applies Capture(false), so
    /// discard that first batch instead of treating it as a local takeover.
    ignore_first_driven_motion: bool,
    /// Accumulated Mac motion after the transition. Mac reports a per-sample
    /// delta, while the absolute cursor location may still reflect a queued
    /// remote relocation. Accumulating distance keeps the hand-off threshold
    /// without trusting that absolute location.
    driven_motion_px: f32,
    virt_screen: u8,
    virt_x: f32,
    virt_y: f32,
    /// Ignore another edge crossing until this instant. Stops a 1px wiggle
    /// from bouncing straight back onto the screen we just left.
    crossed_at: Option<Instant>,
    pub pending_offer: Option<Offer>,
    pub offer_from: Option<String>,
    pub outgoing: Vec<(String, PathBuf)>,
    pub outgoing_id: u64,
    /// Where the shared cursor is while this machine is neither driving nor
    /// driven: one of our screens, or the peer that just took control back.
    local_active: (String, u8),
    driven_screen: u8,
    /// Files being dragged onto the peer we drive, dropped on button release.
    drag: Option<Vec<PathBuf>>,
    /// When the left button came up on the peer with no drag known yet. The
    /// files can arrive slightly later (the Explorer fallback is slow).
    late_up: Option<Instant>,
    /// Driven side: the peer that took the cursor back mid-drag and asked
    /// for the files being dragged here (see on_drag_query).
    drag_back: Option<(String, Instant)>,
    /// Local side: we took the cursor back from this peer with the left
    /// button held, so a file drag there may be dropped here.
    remote_drag: Option<(String, Instant)>,
    /// That peer's DragOffer, held until the left button comes up here.
    held_drop: Option<(String, Offer)>,
    /// Last local cursor sample, and where a pulled-back drag was released.
    local_pos: (f32, f32),
    local_drop: Option<(f32, f32)>,
    /// Left button came up here before the pulled-back offer arrived.
    late_local_up: Option<Instant>,
}

/// How long a drag pulled back from a peer may stay pending.
const REMOTE_DRAG_TTL: Duration = Duration::from_secs(60);

impl Control {
    pub fn new(name: &str, os: OsKind) -> Self {
        Self {
            local: name.to_string(),
            os,
            map_mods: true,
            reverse: false,
            explicit: Vec::new(),
            layout: Vec::new(),
            devices: vec![Device {
                name: name.to_string(),
                os,
                online: true,
                screens: Vec::new(),
            }],
            mode: Mode::Local,
            out_pressed: Pressed::default(),
            in_pressed: Pressed::default(),
            clips: ClipGuard::default(),
            buttons: 0,
            paused: false,
            park: (0.0, 0.0),
            anchor: (0.0, 0.0),
            ignore_first_driven_motion: false,
            driven_motion_px: 0.0,
            virt_screen: 0,
            virt_x: 0.0,
            virt_y: 0.0,
            crossed_at: None,
            pending_offer: None,
            offer_from: None,
            outgoing: Vec::new(),
            outgoing_id: 0,
            local_active: (name.to_string(), 0),
            driven_screen: 0,
            drag: None,
            late_up: None,
            drag_back: None,
            remote_drag: None,
            held_drop: None,
            local_pos: (0.0, 0.0),
            local_drop: None,
            late_local_up: None,
        }
    }

    /// Device and screen the cursor is on right now, for the green tile.
    pub fn active_screen(&self) -> (String, u8) {
        match &self.mode {
            Mode::Driving(peer) => (peer.clone(), self.virt_screen),
            Mode::Driven => (self.local.clone(), self.driven_screen),
            Mode::Local => self.local_active.clone(),
        }
    }

    /// A peer that was driving us took the cursor back to itself.
    pub fn note_peer_active(&mut self, name: &str) {
        if self.mode == Mode::Local && name != self.local {
            let screen = self.primary(name).map(|s| s.index).unwrap_or(0);
            self.local_active = (name.to_string(), screen);
        }
    }

    pub fn set_local_screens(&mut self, screens: Vec<ScreenInfo>) {
        if let Some(dev) = self.devices.first_mut() {
            dev.screens = screens;
        }
    }

    pub fn upsert(&mut self, hello: &Hello) {
        if hello.name == self.local {
            self.set_local_screens(hello.screens.clone());
            return;
        }
        if let Some(dev) = self.devices.iter_mut().find(|d| d.name == hello.name) {
            dev.os = hello.os;
            dev.online = true;
            dev.screens = hello.screens.clone();
        } else {
            self.devices.push(Device {
                name: hello.name.clone(),
                os: hello.os,
                online: true,
                screens: hello.screens.clone(),
            });
        }
    }

    pub fn reorder(&mut self, names: &[String]) {
        if names.is_empty() {
            return;
        }
        let mut next = Vec::new();
        for name in names {
            if let Some(pos) = self.devices.iter().position(|d| &d.name == name) {
                next.push(self.devices.remove(pos));
            }
        }
        next.append(&mut self.devices);
        self.devices = next;
    }

    pub fn set_offline(&mut self, name: &str) -> Vec<Action> {
        if let Some(dev) = self.devices.iter_mut().find(|d| d.name == name) {
            dev.online = false;
        }
        if matches!(&self.mode, Mode::Driving(peer) if peer == name) {
            self.emergency()
        } else {
            Vec::new()
        }
    }

    pub fn on_key(&mut self, hid: u16, down: bool, mods: u8) -> Vec<Action> {
        if down && keys::is_emergency(hid, mods) {
            return self.emergency();
        }
        if down {
            if let Some(index) = keys::focus_hotkey(hid, mods, self.os) {
                if let Some(name) = self.devices.get(index as usize).map(|d| d.name.clone()) {
                    return self.jump(&name, 0);
                }
            }
        }
        match self.mode.clone() {
            Mode::Driving(peer) => {
                let to = self.os_of(&peer);
                let hid = keys::map_hid(hid, self.os, to, self.map_mods);
                let mods = keys::map_mods(mods, self.os, to, self.map_mods);
                self.out_pressed.set(hid, down);
                vec![Action::Send(peer, Msg::Key(KeyEv { hid, down, mods }))]
            }
            Mode::Local => {
                self.in_pressed.set(hid, down);
                Vec::new()
            }
            Mode::Driven if down => self.reclaim_local(),
            Mode::Driven => Vec::new(),
        }
    }

    /// Pause or resume sharing without dropping any connection.
    pub fn set_paused(&mut self, paused: bool) -> Vec<Action> {
        self.paused = paused;
        if paused {
            self.emergency()
        } else {
            Vec::new()
        }
    }

    #[track_caller]
    pub fn emergency(&mut self) -> Vec<Action> {
        eprintln!("mode: emergency ({})", std::panic::Location::caller());
        let mut actions = self.release_out();
        actions.extend(self.release_in());
        actions.push(Action::Apply(Apply::Capture(false)));
        self.mode = Mode::Local;
        self.local_active = (self.local.clone(), 0);
        actions.push(Action::Highlight(self.local.clone(), 0));
        actions
    }

    pub fn on_disconnect(&mut self) -> Vec<Action> {
        self.emergency()
    }

    pub fn jump(&mut self, device: &str, screen: u8) -> Vec<Action> {
        if self.paused && device != self.local {
            return Vec::new();
        }
        eprintln!("mode: jump to {device}/{screen}");
        let mut actions = self.release_out();
        actions.extend(self.release_in());
        if device == self.local || !self.is_online(device) {
            self.mode = Mode::Local;
            self.local_active = (self.local.clone(), screen);
            actions.push(Action::Apply(Apply::Capture(false)));
            if let Some((x, y)) = self.center(&self.local.clone(), screen) {
                actions.push(Action::Apply(Apply::Warp { x, y }));
            }
            actions.push(Action::Highlight(self.local.clone(), screen));
            return actions;
        }
        self.mode = Mode::Driving(device.to_string());
        actions.push(Action::Apply(Apply::Capture(true)));
        if let Some((x, y)) = self.center(&self.local.clone(), 0) {
            self.park = (x, y);
            actions.push(Action::Apply(Apply::Warp { x, y }));
        }
        if let Some(dest) = self.screen(device, screen).cloned() {
            self.virt_screen = dest.index;
            self.virt_x = dest.width as f32 / 2.0;
            self.virt_y = dest.height as f32 / 2.0;
            actions.push(Action::Send(device.to_string(), self.mouse_msg(0, 0)));
            actions.push(Action::Send(
                device.to_string(),
                Msg::FocusJump {
                    device: device.to_string(),
                    screen,
                },
            ));
        }
        actions.push(Action::Highlight(device.to_string(), screen));
        actions
    }

    pub fn on_motion(&mut self, x: f32, y: f32) -> Vec<Action> {
        self.on_pointer(x, y, None)
    }

    /// `delta` is the platform's movement for this sample, worked out from
    /// where the cursor really was (see `pointer`). When a platform leaves it
    /// empty while captured, `x`/`y` are taken as `park + this packet`.
    pub fn on_pointer(&mut self, x: f32, y: f32, delta: Option<(f32, f32)>) -> Vec<Action> {
        match self.mode.clone() {
            Mode::Driven => self.driven_motion(x, y, delta),
            Mode::Local => self.motion_local(x, y, delta),
            Mode::Driving(peer) => {
                let (dx, dy) = delta.unwrap_or((x - self.park.0, y - self.park.1));
                self.motion_drive(peer, dx, dy)
            }
        }
    }

    pub fn on_button(&mut self, button: u8, down: bool) -> Vec<Action> {
        if matches!(self.mode, Mode::Driven) && down {
            return self.reclaim_local();
        }
        let bit = 1u8 << button.min(7);
        if down {
            self.buttons |= bit;
        } else {
            self.buttons &= !bit;
        }
        if button == 0 && down {
            self.late_up = None;
        }
        if button == 0 && !down && matches!(self.mode, Mode::Local) {
            // Released here after taking the cursor back from a peer mid-drag:
            // this is where that peer's files are dropped.
            if let Some((peer, at)) = self.remote_drag.take() {
                if at.elapsed() < REMOTE_DRAG_TTL {
                    self.local_drop = Some(self.local_pos);
                    match self.held_drop.take() {
                        Some((from, offer)) if from == peer => {
                            return self.accept_drop(&from, offer);
                        }
                        _ => self.late_local_up = Some(Instant::now()),
                    }
                }
            }
        }
        if button == 0 && !down {
            if let Mode::Driving(peer) = self.mode.clone() {
                match self.drag.take() {
                    Some(paths) => {
                        // Dropped on the peer: offer the dragged files to it.
                        let offer = self.offer_drag(&peer, paths);
                        if !offer.is_empty() {
                            let mut actions =
                                vec![Action::Send(peer.clone(), self.mouse_msg(0, 0))];
                            actions.extend(offer);
                            return actions;
                        }
                    }
                    None => self.late_up = Some(Instant::now()),
                }
            }
        }
        match self.mode.clone() {
            Mode::Driving(peer) => vec![Action::Send(peer, self.mouse_msg(0, 0))],
            _ => Vec::new(),
        }
    }

    pub fn on_wheel(&mut self, dy: i16, dx: i16) -> Vec<Action> {
        match self.mode.clone() {
            Mode::Driving(peer) => vec![Action::Send(peer, self.mouse_msg(dy, dx))],
            _ => Vec::new(),
        }
    }

    pub fn on_remote_mouse(&mut self, mouse: &Mouse) -> Vec<Action> {
        if self.paused {
            return Vec::new();
        }
        // Capture(false) only on enter: every move used to enqueue a second apply
        // that contended with injection and cleared park atomics for nothing.
        let entering = !matches!(self.mode, Mode::Driven);
        self.mode = Mode::Driven;
        if entering {
            self.ignore_first_driven_motion = true;
            self.driven_motion_px = 0.0;
        }
        self.driven_screen = mouse.screen;
        self.buttons = mouse.buttons;
        let mut actions = Vec::with_capacity(2);
        if entering {
            actions.push(Action::Apply(Apply::Capture(false)));
        }
        if let Some(screen) = self.local_screen(mouse.screen).cloned() {
            let x = screen.x as f32 + topology::denormalize(mouse.nx, screen.width as f32);
            let y = screen.y as f32 + topology::denormalize(mouse.ny, screen.height as f32);
            self.anchor = (x, y);
            actions.push(Action::Apply(Apply::Mouse {
                x,
                y,
                buttons: mouse.buttons,
                wheel: mouse.wheel,
                wheel_h: mouse.wheel_h,
            }));
        }
        actions
    }

    pub fn on_remote_key(&mut self, ev: &KeyEv) -> Vec<Action> {
        if self.paused {
            return Vec::new();
        }
        let entering = !matches!(self.mode, Mode::Driven);
        self.mode = Mode::Driven;
        if entering {
            self.ignore_first_driven_motion = true;
            self.driven_motion_px = 0.0;
        }
        self.in_pressed.set(ev.hid, ev.down);
        let mut actions = Vec::with_capacity(2);
        if entering {
            actions.push(Action::Apply(Apply::Capture(false)));
        }
        actions.push(Action::Apply(Apply::Key {
            hid: ev.hid,
            down: ev.down,
        }));
        actions
    }

    pub fn on_release_all(&mut self) -> Vec<Action> {
        eprintln!("mode: peer released all");
        let mut actions = self.release_in();
        actions.push(Action::Apply(Apply::Capture(false)));
        self.mode = Mode::Local;
        self.ignore_first_driven_motion = false;
        self.driven_motion_px = 0.0;
        actions
    }

    pub fn on_focus_jump(&mut self, device: &str, screen: u8) -> Vec<Action> {
        if device != self.local {
            return Vec::new();
        }
        let entering = !matches!(self.mode, Mode::Driven);
        self.mode = Mode::Driven;
        if entering {
            self.ignore_first_driven_motion = true;
            self.driven_motion_px = 0.0;
        }
        self.driven_screen = screen;
        let mut actions = Vec::with_capacity(3);
        if entering {
            actions.push(Action::Apply(Apply::Capture(false)));
        }
        if let Some((x, y)) = self.center(&self.local.clone(), screen) {
            self.anchor = (x, y);
            actions.push(Action::Apply(Apply::Warp { x, y }));
            actions.push(Action::Apply(Apply::Mouse {
                x,
                y,
                buttons: 0,
                wheel: 0,
                wheel_h: 0,
            }));
        }
        actions.push(Action::Highlight(self.local.clone(), screen));
        actions
    }

    pub fn on_local_clip(&mut self, clip: Clip) -> Vec<Action> {
        if !self.clips.outgoing(&clip) {
            return Vec::new();
        }
        self.peers()
            .into_iter()
            .map(|name| Action::Send(name, Msg::Clip(clip.clone())))
            .collect()
    }

    pub fn on_remote_clip(&mut self, clip: Clip) -> Vec<Action> {
        if self.clips.incoming(&clip) {
            vec![Action::Apply(Apply::Clipboard(clip))]
        } else {
            Vec::new()
        }
    }

    pub fn on_local_files(&mut self, paths: &[PathBuf], id: u64) -> Vec<Action> {
        let Ok((offer, files)) = transfer::offer_paths(paths, id) else {
            return Vec::new();
        };
        if offer.entries.is_empty() {
            return Vec::new();
        }
        self.outgoing = files;
        self.outgoing_id = id;
        self.peers()
            .into_iter()
            .map(|name| Action::Send(name, Msg::FileOffer(offer.clone())))
            .collect()
    }

    /// The source machine saw an OS drag of files when the cursor left it.
    pub fn on_drag_files(&mut self, paths: Vec<PathBuf>) -> Vec<Action> {
        if paths.is_empty() {
            return Vec::new();
        }
        let Mode::Driving(peer) = self.mode.clone() else {
            // Files of a drag the driver pulled back from us (on_drag_query).
            if let Some((peer, at)) = self.drag_back.take() {
                if at.elapsed() < Duration::from_secs(5) {
                    return self.offer_drag(&peer, paths);
                }
            }
            return Vec::new();
        };
        // The button already came up over there: the drop is due now.
        if self
            .late_up
            .take()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
        {
            return self.offer_drag(&peer, paths);
        }
        self.drag = Some(paths);
        // Mask the left button on the peer now that we know this is a file drag.
        vec![Action::Send(peer, self.mouse_msg(0, 0))]
    }

    fn offer_drag(&mut self, peer: &str, paths: Vec<PathBuf>) -> Vec<Action> {
        let id = self.outgoing_id.wrapping_add(1) | 1 << 62;
        match transfer::offer_paths(&paths, id) {
            Ok((offer, files)) if !offer.entries.is_empty() => {
                self.outgoing = files;
                self.outgoing_id = id;
                vec![Action::Send(peer.to_string(), Msg::DragOffer(offer))]
            }
            _ => Vec::new(),
        }
    }

    /// Where received drag files land: the shared cursor's last point here
    /// while driven, or where the left button came up after a drag was
    /// pulled back from a peer.
    pub fn drop_point(&self) -> (f32, f32) {
        match (&self.mode, self.local_drop) {
            (Mode::Driven, _) | (_, None) => self.anchor,
            (_, Some(at)) => at,
        }
    }

    /// The driver took the cursor back while our left button was held.
    pub fn on_drag_query(&mut self, from: &str) -> Vec<Action> {
        if self.paused || from.is_empty() {
            return Vec::new();
        }
        self.drag_back = Some((from.to_string(), Instant::now()));
        vec![Action::Apply(Apply::QueryDrag)]
    }

    /// The receiver of a drop pulls the files straight away, unless the drag
    /// was pulled back here and the left button is still held.
    pub fn on_drag_offer(&mut self, from: &str, offer: Offer) -> Vec<Action> {
        if !matches!(self.mode, Mode::Driven) {
            let pulled = self
                .remote_drag
                .as_ref()
                .is_some_and(|(p, at)| p == from && at.elapsed() < REMOTE_DRAG_TTL);
            if pulled && self.buttons & 1 != 0 {
                self.held_drop = Some((from.to_string(), offer));
                return Vec::new();
            }
            self.late_local_up = None;
        }
        self.accept_drop(from, offer)
    }

    fn accept_drop(&mut self, from: &str, offer: Offer) -> Vec<Action> {
        let id = offer.id;
        self.offer_from = Some(from.to_string());
        self.pending_offer = Some(offer);
        vec![Action::Send(from.to_string(), Msg::FileAccept { id })]
    }

    pub fn on_offer(&mut self, from: &str, offer: Offer) -> Vec<Action> {
        let names = offer
            .entries
            .iter()
            .filter(|e| !e.dir)
            .map(|e| e.rel.clone())
            .collect();
        let id = offer.id;
        self.offer_from = Some(from.to_string());
        self.pending_offer = Some(offer);
        vec![Action::Apply(Apply::ArmFiles { id, names })]
    }

    pub fn on_paste(&mut self, id: u64) -> Vec<Action> {
        let Some(from) = self.offer_from.clone() else {
            return Vec::new();
        };
        if self.pending_offer.as_ref().map(|o| o.id) != Some(id) {
            return Vec::new();
        }
        vec![Action::Send(from, Msg::FileAccept { id })]
    }

    pub fn take_outgoing(&mut self, id: u64) -> Option<Vec<(String, PathBuf)>> {
        if self.outgoing_id != id || self.outgoing.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut self.outgoing))
    }

    fn motion_local(&mut self, x: f32, y: f32, delta: Option<(f32, f32)>) -> Vec<Action> {
        self.local_pos = (x, y);
        let screens = self.local_screens();
        if let Some(index) = screen_at(&screens, x, y) {
            self.local_active = (self.local.clone(), index);
        }
        if self.edge_blocked() {
            return Vec::new();
        }
        let Some((screen, edge, rx, ry)) = leaving(&screens, x, y, delta) else {
            return Vec::new();
        };
        let (names, online) = self.ring();
        let Some(next) = topology::neighbor(
            &names,
            &online,
            &self.local,
            edge,
            self.reverse,
            &self.explicit,
            &self.blocks(),
        ) else {
            return Vec::new();
        };
        let next = next.to_string();
        let Some(dest) = self.primary(&next).cloned() else {
            return Vec::new();
        };
        let (nx, ny, px, py) = topology::map_edge(
            edge,
            rx,
            ry,
            screen.width as f32,
            screen.height as f32,
            dest.width as f32,
            dest.height as f32,
        );
        let mut actions = self.release_in();
        self.mode = Mode::Driving(next.clone());
        self.drag_back = None;
        self.remote_drag = None;
        self.held_drop = None;
        self.local_drop = None;
        self.late_local_up = None;
        self.mark_crossed();
        self.virt_screen = dest.index;
        self.virt_x = px;
        self.virt_y = py;
        let park = center_of(&screen);
        self.park = park;
        actions.push(Action::Apply(Apply::Capture(true)));
        actions.push(Action::Apply(Apply::Warp {
            x: park.0,
            y: park.1,
        }));
        actions.push(Action::Send(
            next.clone(),
            Msg::Mouse(Mouse {
                seq: 0,
                screen: dest.index,
                nx,
                ny,
                x: px,
                y: py,
                buttons: self.buttons,
                wheel: 0,
                wheel_h: 0,
            }),
        ));
        actions.push(Action::Highlight(next, dest.index));
        actions
    }

    fn motion_drive(&mut self, peer: String, dx: f32, dy: f32) -> Vec<Action> {
        // `dx`/`dy` are this packet only (position-derived on both platforms),
        // so a cursor that has wandered away from park is not added again.
        if dx.abs() < 0.01 && dy.abs() < 0.01 {
            return Vec::new();
        }
        self.virt_x += dx;
        self.virt_y += dy;
        let Some(screen) = self.screen(&peer, self.virt_screen).cloned() else {
            return self.reclaim_local();
        };
        let w = screen.width as f32;
        let h = screen.height as f32;
        let edge = if self.virt_x < 0.0 {
            Some(Edge::Left)
        } else if self.virt_x >= w {
            Some(Edge::Right)
        } else if self.virt_y < 0.0 {
            Some(Edge::Top)
        } else if self.virt_y >= h {
            Some(Edge::Bottom)
        } else {
            None
        };
        if let Some(edge) = edge {
            if self.edge_blocked() {
                self.virt_x = self.virt_x.clamp(0.0, (w - 1.0).max(0.0));
                self.virt_y = self.virt_y.clamp(0.0, (h - 1.0).max(0.0));
                return vec![Action::Send(peer, self.mouse_msg(0, 0))];
            }
            let rx = self.virt_x.clamp(0.0, (w - 1.0).max(0.0));
            let ry = self.virt_y.clamp(0.0, (h - 1.0).max(0.0));
            return self.leave(peer, edge, &screen, rx, ry);
        }
        vec![Action::Send(peer, self.mouse_msg(0, 0))]
    }

    /// A person touched the machine that was being driven. Hand it back.
    #[track_caller]
    fn reclaim_local(&mut self) -> Vec<Action> {
        eprintln!("mode: reclaim local ({})", std::panic::Location::caller());
        let mut actions = self.release_in();
        self.buttons = 0;
        self.mode = Mode::Local;
        self.ignore_first_driven_motion = false;
        self.driven_motion_px = 0.0;
        self.local_active = (self.local.clone(), self.driven_screen);
        actions.push(Action::Apply(Apply::Capture(false)));
        actions
    }

    fn driven_motion(&mut self, x: f32, y: f32, delta: Option<(f32, f32)>) -> Vec<Action> {
        if self.ignore_first_driven_motion {
            self.ignore_first_driven_motion = false;
            return Vec::new();
        }
        // macOS reports a per-sample delta after Track has removed the cursor
        // relocation caused by a remote post. Use that delta to decide whether
        // a person moved locally. The absolute location can still be far from
        // the remote anchor while a queued relocation event is being drained,
        // so comparing x/y here hands control back to Windows spuriously.
        if self.os == OsKind::Mac {
            if let Some((dx, dy)) = delta {
                self.driven_motion_px += dx.hypot(dy);
                if self.driven_motion_px < 8.0 {
                    return Vec::new();
                }
                return self.reclaim_local();
            }
        }
        let (ax, ay) = self.anchor;
        if (x - ax).hypot(y - ay) < 8.0 {
            Vec::new()
        } else {
            self.reclaim_local()
        }
    }

    fn leave(
        &mut self,
        from: String,
        edge: Edge,
        screen: &ScreenInfo,
        rx: f32,
        ry: f32,
    ) -> Vec<Action> {
        let (names, online) = self.ring();
        let Some(next) = topology::neighbor(
            &names,
            &online,
            &from,
            edge,
            self.reverse,
            &self.explicit,
            &self.blocks(),
        )
        .map(str::to_string) else {
            self.virt_x = self.virt_x.clamp(0.0, (screen.width as f32 - 1.0).max(0.0));
            self.virt_y = self
                .virt_y
                .clamp(0.0, (screen.height as f32 - 1.0).max(0.0));
            return vec![
                Action::Apply(Apply::Warp {
                    x: self.park.0,
                    y: self.park.1,
                }),
                Action::Send(from, self.mouse_msg(0, 0)),
            ];
        };
        let mut actions = self.release_out();
        if next == self.local {
            eprintln!("mode: edge {edge:?} back to local");
            self.drag = None;
            if self.buttons & 1 != 0 {
                // Left button still held: the peer may be dragging files that
                // should land here. Ask it; the drop happens on our button-up.
                self.remote_drag = Some((from.clone(), Instant::now()));
                self.held_drop = None;
                self.local_drop = None;
                self.late_local_up = None;
                actions.push(Action::Send(from.clone(), Msg::DragQuery));
            }
            self.mode = Mode::Local;
            self.local_active = (self.local.clone(), 0);
            self.mark_crossed();
            actions.push(Action::Apply(Apply::Capture(false)));
            if let Some(local) = self.primary(&self.local.clone()).cloned() {
                let (_, _, px, py) = topology::map_edge(
                    edge,
                    rx,
                    ry,
                    screen.width as f32,
                    screen.height as f32,
                    local.width as f32,
                    local.height as f32,
                );
                actions.push(Action::Apply(Apply::Warp {
                    x: local.x as f32 + px,
                    y: local.y as f32 + py,
                }));
            }
            actions.push(Action::Highlight(self.local.clone(), 0));
            return actions;
        }
        let Some(dest) = self.primary(&next).cloned() else {
            self.mode = Mode::Local;
            self.mark_crossed();
            actions.push(Action::Apply(Apply::Capture(false)));
            return actions;
        };
        let (nx, ny, px, py) = topology::map_edge(
            edge,
            rx,
            ry,
            screen.width as f32,
            screen.height as f32,
            dest.width as f32,
            dest.height as f32,
        );
        self.mode = Mode::Driving(next.clone());
        self.mark_crossed();
        self.virt_screen = dest.index;
        self.virt_x = px;
        self.virt_y = py;
        actions.push(Action::Apply(Apply::Capture(true)));
        actions.push(Action::Send(
            next.clone(),
            Msg::Mouse(Mouse {
                seq: 0,
                screen: dest.index,
                nx,
                ny,
                x: px,
                y: py,
                buttons: self.buttons,
                wheel: 0,
                wheel_h: 0,
            }),
        ));
        actions.push(Action::Highlight(next, dest.index));
        actions
    }

    fn release_out(&mut self) -> Vec<Action> {
        let Mode::Driving(peer) = self.mode.clone() else {
            self.out_pressed.release_all();
            return Vec::new();
        };
        let mut actions = Vec::new();
        for hid in self.out_pressed.release_all() {
            actions.push(Action::Send(
                peer.clone(),
                Msg::Key(KeyEv {
                    hid,
                    down: false,
                    mods: 0,
                }),
            ));
        }
        actions.push(Action::Send(peer, Msg::ReleaseAll));
        actions
    }

    fn release_in(&mut self) -> Vec<Action> {
        self.in_pressed
            .release_all()
            .into_iter()
            .map(|hid| Action::Apply(Apply::Key { hid, down: false }))
            .collect()
    }

    fn mouse_msg(&self, wheel: i16, wheel_h: i16) -> Msg {
        let (w, h) = self.virt_size();
        // While files are dragged across, the peer must not see a held left
        // button (it would start a rubber-band selection there).
        let buttons = if self.drag.is_some() {
            self.buttons & !1
        } else {
            self.buttons
        };
        Msg::Mouse(Mouse {
            seq: 0,
            screen: self.virt_screen,
            nx: topology::normalize(self.virt_x, w),
            ny: topology::normalize(self.virt_y, h),
            x: self.virt_x,
            y: self.virt_y,
            buttons,
            wheel,
            wheel_h,
        })
    }

    fn virt_size(&self) -> (f32, f32) {
        let peer = match &self.mode {
            Mode::Driving(name) => name.clone(),
            _ => self.local.clone(),
        };
        self.screen(&peer, self.virt_screen)
            .map(|s| (s.width as f32, s.height as f32))
            .unwrap_or((1.0, 1.0))
    }

    fn peers(&self) -> Vec<String> {
        self.devices
            .iter()
            .filter(|d| d.online && d.name != self.local)
            .map(|d| d.name.clone())
            .collect()
    }

    fn os_of(&self, name: &str) -> OsKind {
        self.devices
            .iter()
            .find(|d| d.name == name)
            .map(|d| d.os)
            .unwrap_or(self.os)
    }

    fn is_online(&self, name: &str) -> bool {
        name == self.local || self.devices.iter().any(|d| d.name == name && d.online)
    }

    /// Arrangement blocks, or none when the user never arranged (ring fallback).
    pub fn blocks(&self) -> Vec<topology::Block> {
        if self.layout.is_empty() {
            return Vec::new();
        }
        let list: Vec<(String, usize)> = self
            .devices
            .iter()
            .map(|d| (d.name.clone(), d.screens.len()))
            .collect();
        topology::blocks(&list, &self.layout)
    }

    fn ring(&self) -> (Vec<String>, Vec<bool>) {
        (
            self.devices.iter().map(|d| d.name.clone()).collect(),
            self.devices
                .iter()
                .map(|d| d.name == self.local || d.online)
                .collect(),
        )
    }

    fn local_screens(&self) -> Vec<ScreenInfo> {
        self.devices
            .first()
            .map(|d| d.screens.clone())
            .unwrap_or_default()
    }

    fn local_screen(&self, index: u8) -> Option<&ScreenInfo> {
        self.screen(&self.local.clone(), index)
    }

    fn primary(&self, name: &str) -> Option<&ScreenInfo> {
        let screens = &self.devices.iter().find(|d| d.name == name)?.screens;
        screens
            .iter()
            .find(|s| s.index == 0)
            .or_else(|| screens.first())
    }

    fn screen(&self, name: &str, index: u8) -> Option<&ScreenInfo> {
        let screens = &self.devices.iter().find(|d| d.name == name)?.screens;
        screens
            .iter()
            .find(|s| s.index == index)
            .or_else(|| screens.first())
    }

    fn edge_blocked(&self) -> bool {
        self.paused
            || self
                .crossed_at
                .is_some_and(|at| at.elapsed() < EDGE_COOLDOWN)
    }

    fn mark_crossed(&mut self) {
        self.crossed_at = Some(Instant::now());
    }

    fn center(&self, name: &str, screen: u8) -> Option<(f32, f32)> {
        let s = self.screen(name, screen)?;
        Some((
            s.x as f32 + s.width as f32 / 2.0,
            s.y as f32 + s.height as f32 / 2.0,
        ))
    }
}

const EDGE_COOLDOWN: Duration = Duration::from_millis(120);

fn center_of(screen: &ScreenInfo) -> (f32, f32) {
    (
        screen.x as f32 + screen.width as f32 / 2.0,
        screen.y as f32 + screen.height as f32 / 2.0,
    )
}

/// Index of the local screen that contains a point.
fn screen_at(screens: &[ScreenInfo], x: f32, y: f32) -> Option<u8> {
    screens
        .iter()
        .find(|s| {
            x >= s.x as f32
                && y >= s.y as f32
                && x < s.x as f32 + s.width as f32
                && y < s.y as f32 + s.height as f32
        })
        .map(|s| s.index)
}

fn ranges_overlap(a: i32, a_len: u32, b: i32, b_len: u32) -> bool {
    let a1 = a + a_len as i32;
    let b1 = b + b_len as i32;
    a < b1 && b < a1
}

fn sibling(screens: &[ScreenInfo], screen: &ScreenInfo, edge: Edge) -> bool {
    screens.iter().any(|other| {
        if other.index == screen.index && other.x == screen.x && other.y == screen.y {
            return false;
        }
        match edge {
            Edge::Right => {
                other.x >= screen.x + screen.width as i32 - 1
                    && ranges_overlap(other.y, other.height, screen.y, screen.height)
            }
            Edge::Left => {
                other.x + other.width as i32 <= screen.x + 1
                    && ranges_overlap(other.y, other.height, screen.y, screen.height)
            }
            Edge::Bottom => {
                other.y >= screen.y + screen.height as i32 - 1
                    && ranges_overlap(other.x, other.width, screen.x, screen.width)
            }
            Edge::Top => {
                other.y + other.height as i32 <= screen.y + 1
                    && ranges_overlap(other.x, other.width, screen.x, screen.width)
            }
        }
    })
}

/// The cursor is leaving through an outer edge: within 2px of it AND moving
/// outward. delta is this event's raw movement: the OS clamps the position to
/// the last pixel, so a fast flick shows up as outward delta (or a repeated
/// event pinned on that last pixel), while hovering near an edge never does.
/// Backends that give no delta count any position inside the 2px band.
fn leaving(
    screens: &[ScreenInfo],
    x: f32,
    y: f32,
    delta: Option<(f32, f32)>,
) -> Option<(ScreenInfo, Edge, f32, f32)> {
    for screen in screens {
        let rx = x - screen.x as f32;
        let ry = y - screen.y as f32;
        let w = screen.width as f32;
        let h = screen.height as f32;
        // The Windows hook reports the unclamped position, so a fast flick can land
        // hundreds of px past the border. It still leaves this screen unless it
        // actually landed on another local one.
        let on_other = screens.iter().any(|o| {
            let (ox, oy) = (x - o.x as f32, y - o.y as f32);
            o.index != screen.index
                && ox >= 0.0
                && oy >= 0.0
                && ox < o.width as f32
                && oy < o.height as f32
        });
        if on_other {
            continue;
        }
        let px = rx.clamp(0.0, (w - 1.0).max(0.0));
        let py = ry.clamp(0.0, (h - 1.0).max(0.0));
        let Some(edge) = topology::outer_edge(px, py, w, h) else {
            continue;
        };
        let outward = match delta {
            None => true,
            Some((dx, dy)) => {
                let still = dx == 0.0 && dy == 0.0;
                match edge {
                    Edge::Right => dx > 0.0 || rx > w - 1.0 || (still && px >= w - 1.0),
                    Edge::Left => dx < 0.0 || rx < 0.0 || (still && px <= 0.0),
                    Edge::Bottom => dy > 0.0 || ry > h - 1.0 || (still && py >= h - 1.0),
                    Edge::Top => dy < 0.0 || ry < 0.0 || (still && py <= 0.0),
                }
            }
        };
        if !outward || sibling(screens, screen, edge) {
            continue;
        }
        return Some((screen.clone(), edge, px, py));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{HID_A, HID_LCTRL, HID_LSUPER, MOD_SUPER};

    fn screen(index: u8, w: u32, h: u32) -> ScreenInfo {
        ScreenInfo {
            index,
            x: 0,
            y: 0,
            width: w,
            height: h,
            dpi: 96.0,
            name: format!("s{index}"),
        }
    }

    #[test]
    fn edge_cross_normalizes_onto_neighbor() {
        let mut ctl = Control::new("a", OsKind::Linux);
        ctl.set_local_screens(vec![screen(0, 1000, 500)]);
        ctl.devices.push(Device {
            name: "b".into(),
            os: OsKind::Windows,
            online: true,
            screens: vec![screen(0, 2000, 2000)],
        });
        ctl.explicit.push(Explicit {
            from: "a".into(),
            edge: Edge::Right,
            to: "b".into(),
        });
        let actions = ctl.on_motion(999.0, 125.0);
        let mouse = actions.iter().find_map(|action| match action {
            Action::Send(name, Msg::Mouse(mouse)) => Some((name.as_str(), mouse)),
            _ => None,
        });
        let (name, mouse) = mouse.expect("edge cross sends a mouse move");
        assert_eq!(name, "b");
        assert!((mouse.ny - 0.25).abs() < 1e-4, "ny={}", mouse.ny);
        assert!((mouse.y - 500.0).abs() < 1e-2, "y={}", mouse.y);
        assert!(matches!(ctl.mode, Mode::Driving(ref peer) if peer == "b"));
    }

    fn peer(name: &str, os: OsKind, w: u32, h: u32) -> Device {
        Device {
            name: name.into(),
            os,
            online: true,
            screens: vec![screen(0, w, h)],
        }
    }

    fn sent_mouse(actions: &[Action]) -> &crate::proto::Mouse {
        actions
            .iter()
            .find_map(|action| match action {
                Action::Send(_, Msg::Mouse(mouse)) => Some(mouse),
                _ => None,
            })
            .expect("mouse move")
    }

    #[test]
    fn two_device_ring_crosses_right_and_returns_on_the_left() {
        let screens = vec![screen(0, 1920, 1080)];
        assert!(matches!(
            leaving(&screens, 1.0, 400.0, None),
            Some((_, Edge::Left, _, _))
        ));
        assert!(matches!(
            leaving(&screens, 1918.0, 400.0, None),
            Some((_, Edge::Right, _, _))
        ));
        assert!(leaving(&screens, 960.0, 540.0, None).is_none());

        // Windows on the left, Mac on the right.
        let mut win = Control::new("win", OsKind::Windows);
        win.set_local_screens(vec![screen(0, 1920, 1080)]);
        win.devices.push(peer("mac", OsKind::Mac, 1440, 900));

        let actions = win.on_motion(1919.0, 540.0);
        let mouse = sent_mouse(&actions);
        assert_eq!(mouse.screen, 0);
        assert!(
            (mouse.x - topology::EDGE_INSET).abs() < 1e-2,
            "land on the mac's left edge, inset: x={}",
            mouse.x
        );
        assert!((mouse.y - 450.0).abs() < 1e-2, "y={}", mouse.y);
        assert!(mouse.x > 2.0, "inset must clear the edge band");
        assert!(matches!(win.mode, Mode::Driving(ref name) if name == "mac"));

        // A hard left move in the same instant must not bounce back.
        let blocked = win.on_motion(900.0, 540.0);
        assert!(matches!(win.mode, Mode::Driving(ref name) if name == "mac"));
        assert!(blocked
            .iter()
            .any(|action| matches!(action, Action::Send(_, Msg::Mouse(_)))));

        win.crossed_at = None;
        let actions = win.on_motion(900.0, 540.0);
        assert!(matches!(win.mode, Mode::Local));
        let (x, y) = actions
            .iter()
            .find_map(|action| match action {
                Action::Apply(Apply::Warp { x, y }) => Some((*x, *y)),
                _ => None,
            })
            .expect("warp back onto windows");
        let right_inset = 1920.0 - 1.0 - topology::EDGE_INSET;
        assert!((x - right_inset).abs() < 1e-2, "x={x}");
        assert!((y - 540.0).abs() < 1e-2, "y={y}");
        assert!(
            leaving(&win.local_screens(), x, y, None).is_none(),
            "landing {x},{y} must sit inside the edge band"
        );

        // The mac, with itself first in the ring, leaves its left edge onto
        // the windows machine's right edge.
        let mut mac = Control::new("mac", OsKind::Mac);
        mac.set_local_screens(vec![screen(0, 1440, 900)]);
        mac.devices.push(peer("win", OsKind::Windows, 1920, 1080));
        let actions = mac.on_motion(0.0, 450.0);
        let mouse = sent_mouse(&actions);
        assert!(matches!(mac.mode, Mode::Driving(ref name) if name == "win"));
        assert!(
            (mouse.x - right_inset).abs() < 1e-2,
            "enter windows on the right, inset: x={}",
            mouse.x
        );
        assert!(mouse.x < 1920.0 - 2.0);
    }

    #[test]
    fn three_device_saved_layout_keeps_leftward_motion_on_mac() {
        let mut win = Control::new("DESKTOP-V5N9FSI", OsKind::Windows);
        win.set_local_screens(vec![screen(0, 2560, 1440)]);
        win.devices.push(peer("passany", OsKind::Mac, 1728, 1117));
        win.devices
            .push(peer("MS-YUJSKIIPJHEW", OsKind::Windows, 1920, 1080));
        win.layout = vec![
            ("DESKTOP-V5N9FSI".into(), 380.05872, 224.0),
            ("passany".into(), 208.05873, 224.0),
        ];

        let enter = win.on_motion(0.0, 720.0);
        assert!(matches!(win.mode, Mode::Driving(ref name) if name == "passany"));
        assert!(enter
            .iter()
            .any(|a| matches!(a, Action::Send(name, Msg::Mouse(_)) if name == "passany")));

        // Continue left across the entire Mac screen. The saved arrangement
        // has no device on that side, so the cursor must remain there.
        win.crossed_at = None;
        for _ in 0..20 {
            win.on_pointer(0.0, 720.0, Some((-100.0, 0.0)));
        }
        assert!(matches!(win.mode, Mode::Driving(ref name) if name == "passany"));
    }

    #[test]
    fn edge_needs_two_px_and_outward_motion() {
        let screens = vec![screen(0, 1920, 1080)];
        let hit = |x: f32, y: f32, d: Option<(f32, f32)>| leaving(&screens, x, y, d);
        // Slow hover or a scrollbar click 5px/17px from the edge never switches,
        // even while moving outward.
        assert!(hit(1914.0, 400.0, Some((3.0, 0.0))).is_none());
        assert!(hit(1902.0, 400.0, Some((30.0, 0.0))).is_none());
        assert!(hit(5.0, 400.0, Some((-30.0, 0.0))).is_none());
        // On the last two pixels: moving away, or only sliding along the edge, stays put.
        assert!(hit(1919.0, 400.0, Some((-4.0, 0.0))).is_none());
        assert!(hit(1919.0, 400.0, Some((0.0, 9.0))).is_none());
        assert!(hit(1918.0, 400.0, Some((0.0, -9.0))).is_none());
        assert!(hit(0.0, 400.0, Some((6.0, 0.0))).is_none());
        // Outward on the last two pixels crosses, in all four directions.
        assert!(matches!(
            hit(1918.0, 400.0, Some((1.0, 0.0))),
            Some((_, Edge::Right, _, _))
        ));
        assert!(matches!(
            hit(1.0, 400.0, Some((-1.0, 0.0))),
            Some((_, Edge::Left, _, _))
        ));
        assert!(matches!(
            hit(900.0, 1078.0, Some((0.0, 2.0))),
            Some((_, Edge::Bottom, _, _))
        ));
        assert!(matches!(
            hit(900.0, 1.0, Some((0.0, -2.0))),
            Some((_, Edge::Top, _, _))
        ));
        // A flick clamped to the last pixel carries its raw delta.
        assert!(matches!(
            hit(1919.0, 400.0, Some((140.0, 3.0))),
            Some((_, Edge::Right, _, _))
        ));
        // A flick that overshoots by hundreds of px (unclamped hook position) still crosses.
        assert!(matches!(
            hit(-255.0, 500.0, Some((-255.0, 0.0))),
            Some((_, Edge::Left, _, _))
        ));
        assert!(matches!(
            hit(2200.0, 500.0, None),
            Some((_, Edge::Right, _, _))
        ));
        // Overshoot past the last pixel is outward by itself; a pinned repeat is too.
        assert!(matches!(
            hit(1925.0, 400.0, Some((0.0, 0.0))),
            Some((_, Edge::Right, _, _))
        ));
        assert!(matches!(
            hit(1919.0, 400.0, Some((0.0, 0.0))),
            Some((_, Edge::Right, _, _))
        ));
        assert!(hit(1918.0, 400.0, Some((0.0, 0.0))).is_none());
    }

    #[test]
    fn slow_hover_does_not_cross_and_flick_does() {
        let mut win = Control::new("win", OsKind::Windows);
        win.set_local_screens(vec![screen(0, 1920, 1080)]);
        win.devices.push(peer("mac", OsKind::Mac, 1440, 900));
        assert!(win.on_pointer(1914.0, 540.0, Some((2.0, 0.0))).is_empty());
        assert!(matches!(win.mode, Mode::Local));
        let actions = win.on_pointer(1919.0, 540.0, Some((90.0, 0.0)));
        assert!(matches!(win.mode, Mode::Driving(_)), "{actions:?}");
    }

    #[test]
    fn relative_deltas_accumulate_and_ignore_absolute_position() {
        let mut mac = Control::new("mac", OsKind::Mac);
        mac.set_local_screens(vec![screen(0, 1440, 900)]);
        mac.devices.push(peer("win", OsKind::Windows, 1920, 1080));
        mac.mode = Mode::Driving("win".into());
        mac.park = (720.0, 450.0);
        mac.virt_screen = 0;
        mac.virt_x = 100.0;
        mac.virt_y = 80.0;

        let mut x = 100.0;
        let mut y = 80.0;
        for _ in 0..3 {
            let actions = mac.on_pointer(9_000.0, 9_000.0, Some((5.0, -2.0)));
            x += 5.0;
            y -= 2.0;
            let mouse = sent_mouse(&actions);
            assert!((mouse.x - x).abs() < 1e-3, "x={}", mouse.x);
            assert!((mouse.y - y).abs() < 1e-3, "y={}", mouse.y);
        }
        assert!((mac.virt_x - 115.0).abs() < 1e-3);
        assert!((mac.virt_y - 74.0).abs() < 1e-3);

        // No reported delta: one sample is park plus this packet, added once.
        let actions = mac.on_motion(724.0, 451.0);
        let mouse = sent_mouse(&actions);
        assert!((mouse.x - 119.0).abs() < 1e-3, "x={}", mouse.x);
        assert!((mouse.y - 75.0).abs() < 1e-3, "y={}", mouse.y);
    }

    #[test]
    fn focus_switch_disconnect_and_emergency_release_keys() {
        let mut ctl = Control::new("a", OsKind::Mac);
        ctl.devices.push(Device {
            name: "b".into(),
            os: OsKind::Windows,
            online: true,
            screens: vec![screen(0, 800, 600)],
        });
        ctl.mode = Mode::Driving("b".into());
        let sent = ctl.on_key(HID_LSUPER, true, MOD_SUPER);
        assert!(matches!(
            &sent[0],
            Action::Send(_, Msg::Key(ev)) if ev.hid == HID_LCTRL && ev.down && ev.mods & crate::keys::MOD_CTRL != 0
        ));
        ctl.on_key(HID_A, true, MOD_SUPER);
        assert!(!ctl.out_pressed.is_empty());

        let actions = ctl.emergency();
        assert!(ctl.out_pressed.is_empty());
        assert!(matches!(ctl.mode, Mode::Local));
        assert!(actions
            .iter()
            .any(|a| matches!(a, Action::Send(_, Msg::Key(ev)) if ev.hid == HID_A && !ev.down)));
        assert!(actions
            .iter()
            .any(|a| matches!(a, Action::Send(_, Msg::ReleaseAll))));
        assert!(actions
            .iter()
            .any(|a| matches!(a, Action::Apply(Apply::Capture(false)))));

        ctl.mode = Mode::Driven;
        ctl.on_remote_key(&KeyEv {
            hid: HID_A,
            down: true,
            mods: 0,
        });
        assert!(!ctl.in_pressed.is_empty());
        let actions = ctl.on_disconnect();
        assert!(ctl.in_pressed.is_empty());
        assert!(actions.iter().any(|a| matches!(
            a,
            Action::Apply(Apply::Key {
                hid: HID_A,
                down: false
            })
        )));
        assert!(matches!(ctl.mode, Mode::Local));
    }

    #[test]
    fn jump_targets_screen_center() {
        let mut ctl = Control::new("a", OsKind::Linux);
        ctl.set_local_screens(vec![screen(0, 100, 100)]);
        ctl.devices.push(Device {
            name: "b".into(),
            os: OsKind::Linux,
            online: true,
            screens: vec![screen(0, 400, 200)],
        });
        let actions = ctl.jump("b", 0);
        let mouse = actions
            .iter()
            .find_map(|a| match a {
                Action::Send(_, Msg::Mouse(m)) => Some(m),
                _ => None,
            })
            .expect("jump");
        assert!((mouse.nx - 0.5).abs() < 1e-4);
        assert!((mouse.ny - 0.5).abs() < 1e-4);
        assert!(actions
            .iter()
            .any(|a| matches!(a, Action::Highlight(n, 0) if n == "b")));
        assert!(actions
            .iter()
            .any(|a| matches!(a, Action::Send(_, Msg::FocusJump { .. }))));
    }

    fn captures(actions: &[Action], on: bool) -> bool {
        actions
            .iter()
            .any(|a| matches!(a, Action::Apply(Apply::Capture(v)) if *v == on))
    }

    #[test]
    fn driven_never_captures_local_input() {
        let mut ctl = Control::new("a", OsKind::Windows);
        ctl.set_local_screens(vec![screen(0, 1920, 1080)]);
        let mouse = Mouse {
            seq: 0,
            screen: 0,
            nx: 0.5,
            ny: 0.5,
            x: 0.0,
            y: 0.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        };
        let actions = ctl.on_remote_mouse(&mouse);
        assert!(
            captures(&actions, false),
            "first remote enter releases capture"
        );
        assert!(!captures(&actions, true));
        assert!(matches!(ctl.mode, Mode::Driven));

        // Follow-up packets must not enqueue Capture(false) again.
        let actions = ctl.on_remote_mouse(&Mouse {
            seq: 0,
            screen: 0,
            nx: 0.6,
            ny: 0.5,
            x: 0.0,
            y: 0.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        });
        assert!(!captures(&actions, false));
        assert!(!captures(&actions, true));
        assert!(actions
            .iter()
            .any(|a| matches!(a, Action::Apply(Apply::Mouse { .. }))));

        let actions = ctl.on_remote_key(&KeyEv {
            hid: HID_A,
            down: true,
            mods: 0,
        });
        assert!(!captures(&actions, false));
        assert!(!captures(&actions, true));
        assert!(!ctl.in_pressed.is_empty());

        let actions = ctl.on_focus_jump("a", 0);
        assert!(!captures(&actions, false));
        assert!(!captures(&actions, true));
        assert!(matches!(ctl.mode, Mode::Driven));
    }

    #[test]
    fn driven_local_input_returns_the_machine() {
        let mut ctl = Control::new("a", OsKind::Windows);
        ctl.set_local_screens(vec![screen(0, 1920, 1080)]);
        ctl.on_remote_key(&KeyEv {
            hid: HID_A,
            down: true,
            mods: 0,
        });
        ctl.on_remote_mouse(&Mouse {
            seq: 0,
            screen: 0,
            nx: 0.5,
            ny: 0.5,
            x: 0.0,
            y: 0.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        });
        assert!(ctl.on_motion(960.0, 540.0).is_empty());
        assert!(matches!(ctl.mode, Mode::Driven));

        let actions = ctl.on_motion(980.0, 540.0);
        assert!(matches!(ctl.mode, Mode::Local));
        assert!(captures(&actions, false));
        assert!(!captures(&actions, true));
        assert!(ctl.in_pressed.is_empty());
        assert!(actions.iter().any(|a| matches!(
            a,
            Action::Apply(Apply::Key {
                hid: HID_A,
                down: false
            })
        )));

        ctl.on_remote_mouse(&Mouse {
            seq: 0,
            screen: 0,
            nx: 0.5,
            ny: 0.5,
            x: 0.0,
            y: 0.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        });
        ctl.on_button(0, true);
        assert!(matches!(ctl.mode, Mode::Local));
    }

    #[test]
    fn driven_ignores_zero_delta_remote_echo_even_when_position_jumps() {
        let mut ctl = Control::new("a", OsKind::Mac);
        ctl.set_local_screens(vec![screen(0, 1920, 1080)]);
        ctl.on_remote_mouse(&Mouse {
            seq: 1,
            screen: 0,
            nx: 0.5,
            ny: 0.5,
            x: 960.0,
            y: 540.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        });
        // A marker-stripped CGEvent has already been classified as a cursor
        // relocation by Track, so its absolute location is not local motion.
        assert!(ctl.on_pointer(960.0, 540.0, Some((0.0, 0.0))).is_empty());
        let actions = ctl.on_pointer(120.0, 80.0, Some((0.0, 0.0)));
        assert!(actions.is_empty());
        assert!(matches!(ctl.mode, Mode::Driven));
    }

    #[test]
    fn driven_mac_uses_motion_delta_for_local_takeover() {
        let mut ctl = Control::new("a", OsKind::Mac);
        ctl.set_local_screens(vec![screen(0, 1920, 1080)]);
        ctl.on_remote_mouse(&Mouse {
            seq: 1,
            screen: 0,
            nx: 0.5,
            ny: 0.5,
            x: 960.0,
            y: 540.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        });
        // The cursor location may still be the old local location, but a
        // genuine local movement is represented by its per-sample delta.
        assert!(ctl.on_pointer(120.0, 80.0, Some((0.0, 0.0))).is_empty());
        assert!(ctl.on_pointer(120.0, 80.0, Some((4.0, 0.0))).is_empty());
        let actions = ctl.on_pointer(120.0, 80.0, Some((4.0, 0.0)));
        assert!(actions
            .iter()
            .any(|action| matches!(action, Action::Apply(Apply::Capture(false)))));
        assert!(matches!(ctl.mode, Mode::Local));
    }

    #[test]
    fn driven_windows_zero_delta_still_uses_absolute_reclaim_fallback() {
        let mut ctl = Control::new("a", OsKind::Windows);
        ctl.set_local_screens(vec![screen(0, 1920, 1080)]);
        ctl.on_remote_mouse(&Mouse {
            seq: 1,
            screen: 0,
            nx: 0.5,
            ny: 0.5,
            x: 960.0,
            y: 540.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        });
        assert!(ctl.on_pointer(960.0, 540.0, Some((2.0, 0.0))).is_empty());
        let actions = ctl.on_pointer(120.0, 80.0, Some((0.0, 0.0)));
        assert!(actions
            .iter()
            .any(|action| matches!(action, Action::Apply(Apply::Capture(false)))));
        assert!(matches!(ctl.mode, Mode::Local));
    }

    #[test]
    fn driven_discards_the_transition_motion_then_allows_local_takeover() {
        let mut ctl = Control::new("a", OsKind::Mac);
        ctl.set_local_screens(vec![screen(0, 1920, 1080)]);
        ctl.on_remote_mouse(&Mouse {
            seq: 1,
            screen: 0,
            nx: 0.5,
            ny: 0.5,
            x: 960.0,
            y: 540.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        });
        // This is a queued pre-transition sample and must not immediately
        // return control to the local machine.
        assert!(ctl.on_pointer(100.0, 100.0, Some((4.0, 0.0))).is_empty());
        assert!(matches!(ctl.mode, Mode::Driven));
        // The next real local sample still hands control back.
        let actions = ctl.on_pointer(100.0, 100.0, Some((8.0, 0.0)));
        assert!(actions
            .iter()
            .any(|action| matches!(action, Action::Apply(Apply::Capture(false)))));
        assert!(matches!(ctl.mode, Mode::Local));
    }

    #[test]
    fn active_screen_follows_the_cursor_across_machines() {
        let mut mac = Control::new("mac", OsKind::Mac);
        mac.set_local_screens(vec![screen(0, 1440, 900)]);
        mac.upsert(&Hello {
            version: crate::proto::VERSION,
            name: "win".into(),
            os: OsKind::Windows,
            code: String::new(),
            proof: Vec::new(),
            screens: vec![screen(0, 1920, 1080)],
        });
        assert_eq!(mac.active_screen(), ("mac".to_string(), 0));
        mac.on_motion(1439.0, 450.0);
        assert_eq!(mac.active_screen(), ("win".to_string(), 0));
        mac.crossed_at = None;
        mac.on_pointer(0.0, 0.0, Some((-5000.0, 0.0)));
        assert_eq!(mac.active_screen(), ("mac".to_string(), 0));

        let mut win = Control::new("win", OsKind::Windows);
        win.set_local_screens(vec![screen(0, 1920, 1080)]);
        win.upsert(&Hello {
            version: crate::proto::VERSION,
            name: "mac".into(),
            os: OsKind::Mac,
            code: String::new(),
            proof: Vec::new(),
            screens: vec![screen(0, 1440, 900)],
        });
        win.on_remote_mouse(&Mouse {
            seq: 0,
            screen: 0,
            nx: 0.5,
            ny: 0.5,
            x: 960.0,
            y: 540.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        });
        assert_eq!(win.active_screen(), ("win".to_string(), 0));
        win.on_release_all();
        win.note_peer_active("mac");
        assert_eq!(win.active_screen(), ("mac".to_string(), 0));
        win.on_motion(100.0, 100.0);
        assert_eq!(win.active_screen(), ("win".to_string(), 0));
    }

    #[test]
    fn drag_across_then_release_offers_the_files() {
        let dir = std::env::temp_dir().join(format!("passany-drag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("a.txt"), b"a").unwrap();
        std::fs::write(dir.join("folder/b.txt"), b"b").unwrap();
        let mut mac = Control::new("mac", OsKind::Mac);
        mac.set_local_screens(vec![screen(0, 1440, 900)]);
        mac.upsert(&Hello {
            version: crate::proto::VERSION,
            name: "win".into(),
            os: OsKind::Windows,
            code: String::new(),
            proof: Vec::new(),
            screens: vec![screen(0, 1920, 1080)],
        });
        mac.on_button(0, true);
        mac.on_motion(1439.0, 450.0);
        assert_eq!(mac.mode, Mode::Driving("win".into()));
        mac.on_drag_files(vec![dir.join("a.txt"), dir.join("folder")]);
        mac.crossed_at = None;
        let moved = mac.on_pointer(0.0, 0.0, Some((20.0, 0.0)));
        assert_eq!(
            sent_mouse(&moved).buttons & 1,
            0,
            "held button hidden from the peer"
        );
        let drop = mac.on_button(0, false);
        let offer = drop
            .iter()
            .find_map(|a| match a {
                Action::Send(to, Msg::DragOffer(o)) if to == "win" => Some(o.clone()),
                _ => None,
            })
            .expect("drag offer");
        assert!(offer.entries.iter().any(|e| e.rel == "a.txt"));
        assert!(offer.entries.iter().any(|e| e.rel.ends_with("b.txt")));
        assert!(mac.take_outgoing(offer.id).is_some());

        let mut win = Control::new("win", OsKind::Windows);
        let reply = win.on_drag_offer("mac", offer.clone());
        assert!(reply.iter().any(
            |a| matches!(a, Action::Send(to, Msg::FileAccept { id }) if to == "mac" && *id == offer.id)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drag_pulled_back_from_the_driven_peer_drops_here() {
        let dir = std::env::temp_dir().join(format!("passany-pull-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"a").unwrap();
        // win drives mac (mac sits left of win), presses on mac, drags back.
        let mut win = Control::new("win", OsKind::Windows);
        win.set_local_screens(vec![screen(0, 1920, 1080)]);
        win.upsert(&Hello {
            version: crate::proto::VERSION,
            name: "mac".into(),
            os: OsKind::Mac,
            code: String::new(),
            proof: Vec::new(),
            screens: vec![screen(0, 1440, 900)],
        });
        win.on_motion(0.0, 500.0);
        assert_eq!(win.mode, Mode::Driving("mac".into()));
        win.crossed_at = None;
        win.on_button(0, true);
        let back = win.on_pointer(0.0, 0.0, Some((4000.0, 0.0)));
        assert_eq!(win.mode, Mode::Local);
        assert!(back
            .iter()
            .any(|a| matches!(a, Action::Send(to, Msg::DragQuery) if to == "mac")));

        let mut mac = Control::new("mac", OsKind::Mac);
        mac.set_local_screens(vec![screen(0, 1440, 900)]);
        mac.upsert(&Hello {
            version: crate::proto::VERSION,
            name: "win".into(),
            os: OsKind::Windows,
            code: String::new(),
            proof: Vec::new(),
            screens: vec![screen(0, 1920, 1080)],
        });
        mac.on_release_all();
        let q = mac.on_drag_query("win");
        assert!(q
            .iter()
            .any(|a| matches!(a, Action::Apply(Apply::QueryDrag))));
        let offer = mac
            .on_drag_files(vec![dir.join("a.txt")])
            .iter()
            .find_map(|a| match a {
                Action::Send(to, Msg::DragOffer(o)) if to == "win" => Some(o.clone()),
                _ => None,
            })
            .expect("offer to the driver");

        // Still held on win: nothing is pulled yet.
        assert!(win.on_drag_offer("mac", offer.clone()).is_empty());
        win.on_motion(700.0, 300.0);
        let up = win.on_button(0, false);
        assert!(up.iter().any(
            |a| matches!(a, Action::Send(to, Msg::FileAccept { id }) if to == "mac" && *id == offer.id)
        ));
        assert_eq!(win.drop_point(), (700.0, 300.0));
        assert!(mac.take_outgoing(offer.id).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_captured_without_a_paired_peer() {
        let mut mac = Control::new("mac", OsKind::Mac);
        mac.set_local_screens(vec![screen(0, 1440, 900)]);
        for (x, y) in [(1439.0, 450.0), (0.0, 450.0), (700.0, 0.0), (700.0, 899.0)] {
            assert!(!captures(&mac.on_motion(x, y), true));
            assert!(!captures(&mac.on_pointer(x, y, Some((30.0, 0.0))), true));
        }
        assert!(!captures(&mac.jump("nobody", 0), true));
        assert_eq!(mac.mode, Mode::Local);
    }

    #[test]
    fn paused_sharing_never_crosses_or_captures() {
        let mut mac = Control::new("mac", OsKind::Mac);
        mac.set_local_screens(vec![screen(0, 1440, 900)]);
        mac.upsert(&Hello {
            version: crate::proto::VERSION,
            name: "win".into(),
            os: OsKind::Windows,
            code: String::new(),
            proof: Vec::new(),
            screens: vec![screen(0, 1920, 1080)],
        });
        mac.set_paused(true);
        assert!(!captures(&mac.on_motion(1439.0, 450.0), true));
        assert!(!captures(&mac.jump("win", 0), true));
        assert_eq!(mac.mode, Mode::Local);
        mac.set_paused(false);
        mac.crossed_at = None;
        assert!(captures(&mac.on_motion(1439.0, 450.0), true));
        let off = mac.set_paused(true);
        assert!(off
            .iter()
            .any(|a| matches!(a, Action::Apply(Apply::Capture(false)))));
        assert_eq!(mac.mode, Mode::Local);
    }

    #[test]
    fn files_arriving_after_the_release_are_still_dropped() {
        let dir = std::env::temp_dir().join(format!("passany-drag-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("a.txt"), b"a").unwrap();
        std::fs::write(dir.join("folder/b.txt"), b"b").unwrap();
        let mut mac = Control::new("mac", OsKind::Mac);
        mac.set_local_screens(vec![screen(0, 1440, 900)]);
        mac.upsert(&Hello {
            version: crate::proto::VERSION,
            name: "win".into(),
            os: OsKind::Windows,
            code: String::new(),
            proof: Vec::new(),
            screens: vec![screen(0, 1920, 1080)],
        });
        mac.on_button(0, true);
        mac.on_motion(1439.0, 450.0);
        assert_eq!(mac.mode, Mode::Driving("win".into()));
        mac.crossed_at = None;
        // The button came up before the slow fallback found the files.
        let up = mac.on_button(0, false);
        assert!(up
            .iter()
            .all(|a| !matches!(a, Action::Send(_, Msg::DragOffer(_)))));
        let late = mac.on_drag_files(vec![dir.join("a.txt"), dir.join("folder")]);
        let offer = late
            .iter()
            .find_map(|a| match a {
                Action::Send(to, Msg::DragOffer(o)) if to == "win" => Some(o.clone()),
                _ => None,
            })
            .expect("late drag offer");
        assert!(mac.take_outgoing(offer.id).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pointer_handling_throughput_excludes_process_startup() {
        let mut mac = Control::new("mac", OsKind::Mac);
        mac.set_local_screens(vec![screen(0, 1920, 1080)]);
        mac.devices.push(Device {
            name: "win".into(),
            os: OsKind::Windows,
            online: true,
            screens: vec![screen(0, 1920, 1080)],
        });
        // Warm
        for i in 0..1000 {
            let _ = mac.on_pointer(100.0 + (i % 50) as f32, 100.0, Some((1.0, 0.0)));
        }
        let start = std::time::Instant::now();
        let n = 200_000usize;
        let mut actions = 0usize;
        for i in 0..n {
            let out = mac.on_pointer(100.0 + (i % 50) as f32, 100.0, Some((1.0, 0.0)));
            actions += out.len();
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        eprintln!("BENCH control_on_pointer {n}: {ms:.3}ms actions={actions}");
        assert!(ms < 5_000.0, "pointer handling too slow: {ms}ms");
    }
}
