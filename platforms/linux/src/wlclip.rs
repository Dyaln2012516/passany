// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Wayland clipboard source for file-manager paste.
//!
//! `text/uri-list` is written only when the compositor sends `send`, which is
//! the paste. `ext-data-control` covers current GNOME, KDE, and wlroots.
//! `wlr-data-control` covers older wlroots compositors. The core data device
//! is the last fallback.

use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use passany_core::transfer::{gnome_copied, uri_list};
use passany_core::PasteSlot;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_data_device, wl_data_device_manager, wl_data_source, wl_registry, wl_seat,
};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1, ext_data_control_manager_v1, ext_data_control_offer_v1,
    ext_data_control_source_v1,
};

pub mod wlr {
    use wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocol/wlr-data-control-unstable-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocol/wlr-data-control-unstable-v1.xml");
}

use wlr::{
    zwlr_data_control_device_v1, zwlr_data_control_manager_v1, zwlr_data_control_offer_v1,
    zwlr_data_control_source_v1,
};

struct State {
    cmds: Receiver<u64>,
    tx: Sender<u64>,
    slot: Arc<PasteSlot>,
    offer: u64,
    cached: Option<Vec<std::path::PathBuf>>,
    ext_mgr: Option<ext_data_control_manager_v1::ExtDataControlManagerV1>,
    ext_dev: Option<ext_data_control_device_v1::ExtDataControlDeviceV1>,
    ext_src: Option<ext_data_control_source_v1::ExtDataControlSourceV1>,
    wlr_mgr: Option<zwlr_data_control_manager_v1::ZwlrDataControlManagerV1>,
    wlr_dev: Option<zwlr_data_control_device_v1::ZwlrDataControlDeviceV1>,
    wlr_src: Option<zwlr_data_control_source_v1::ZwlrDataControlSourceV1>,
    core_mgr: Option<wl_data_device_manager::WlDataDeviceManager>,
    core_dev: Option<wl_data_device::WlDataDevice>,
    core_src: Option<wl_data_source::WlDataSource>,
}

pub fn start(tx: Sender<u64>, slot: Arc<PasteSlot>) -> Sender<u64> {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("passany-wlclip".into())
        .spawn(move || {
            if let Err(err) = run(cmd_rx, tx, slot) {
                eprintln!("wayland clipboard: {err}");
            }
        })
        .ok();
    cmd_tx
}

fn run(cmds: Receiver<u64>, tx: Sender<u64>, slot: Arc<PasteSlot>) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=9, ()).map_err(|e| e.to_string())?;
    let mut state = State {
        cmds,
        tx,
        slot,
        offer: 0,
        cached: None,
        ext_mgr: globals.bind(&qh, 1..=1, ()).ok(),
        ext_dev: None,
        ext_src: None,
        wlr_mgr: globals.bind(&qh, 1..=2, ()).ok(),
        wlr_dev: None,
        wlr_src: None,
        core_mgr: globals.bind(&qh, 1..=3, ()).ok(),
        core_dev: None,
        core_src: None,
    };
    if let Some(mgr) = &state.ext_mgr {
        state.ext_dev = Some(mgr.get_data_device(&seat, &qh, ()));
    } else if let Some(mgr) = &state.wlr_mgr {
        state.wlr_dev = Some(mgr.get_data_device(&seat, &qh, ()));
    } else if let Some(mgr) = &state.core_mgr {
        state.core_dev = Some(mgr.get_data_device(&seat, &qh, ()));
    } else {
        return Err("no wayland data-control or data-device".into());
    }
    let _ = (globals, seat);
    loop {
        if let Some(guard) = queue.prepare_read() {
            let fd = guard.connection_fd();
            let mut pollfd = libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe {
                libc::poll(&mut pollfd, 1, 30);
            }
            if pollfd.revents != 0 {
                let _ = guard.read();
            }
        }
        queue
            .dispatch_pending(&mut state)
            .map_err(|e| e.to_string())?;
        while let Ok(id) = state.cmds.try_recv() {
            arm(&mut state, &qh, id);
        }
        let _ = queue.flush();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn arm(state: &mut State, qh: &QueueHandle<State>, id: u64) {
    state.offer = id;
    state.cached = None;
    if state.ext_mgr.is_some() {
        let Some(mgr) = &state.ext_mgr else { return };
        let source = mgr.create_data_source(qh, ());
        source.offer("text/uri-list".into());
        source.offer("x-special/gnome-copied-files".into());
        if let Some(dev) = &state.ext_dev {
            dev.set_selection(Some(&source));
        }
        state.ext_src = Some(source);
    } else if state.wlr_mgr.is_some() {
        let Some(mgr) = &state.wlr_mgr else { return };
        let source = mgr.create_data_source(qh, ());
        source.offer("text/uri-list".into());
        source.offer("x-special/gnome-copied-files".into());
        if let Some(dev) = &state.wlr_dev {
            dev.set_selection(Some(&source));
        }
        state.wlr_src = Some(source);
    } else if let Some(mgr) = &state.core_mgr {
        let source = mgr.create_data_source(qh, ());
        source.offer("text/uri-list".into());
        source.offer("x-special/gnome-copied-files".into());
        if let Some(dev) = &state.core_dev {
            dev.set_selection(Some(&source), 0);
        }
        state.core_src = Some(source);
    }
}

fn paths_for(state: &mut State) -> Vec<std::path::PathBuf> {
    if let Some(paths) = &state.cached {
        return paths.clone();
    }
    let _ = state.tx.send(state.offer);
    let paths = state.slot.wait();
    state.cached = Some(paths.clone());
    paths
}

fn write_fd(fd: OwnedFd, mime: &str, paths: &[std::path::PathBuf]) {
    let body = if mime.contains("gnome-copied-files") {
        gnome_copied(paths)
    } else {
        uri_list(paths)
    };
    let mut file = File::from(fd);
    let _ = file.write_all(body.as_bytes());
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_data_control_manager_v1::ExtDataControlManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ext_data_control_manager_v1::ExtDataControlManagerV1,
        _: ext_data_control_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_data_control_device_v1::ExtDataControlDeviceV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ext_data_control_device_v1::ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_device_v1::Event::Selection { id: Some(offer) } = event {
            offer.destroy();
        }
    }

    fn event_created_child(
        opcode: u16,
        qhandle: &QueueHandle<Self>,
    ) -> Arc<dyn wayland_client::backend::ObjectData> {
        let _ = opcode;
        qhandle.make_data::<ext_data_control_offer_v1::ExtDataControlOfferV1, ()>(())
    }
}

impl Dispatch<ext_data_control_offer_v1::ExtDataControlOfferV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ext_data_control_offer_v1::ExtDataControlOfferV1,
        _: ext_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_data_control_source_v1::ExtDataControlSourceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ext_data_control_source_v1::ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_source_v1::Event::Send { mime_type, fd } = event {
            let paths = paths_for(state);
            write_fd(fd, &mime_type, &paths);
        }
    }
}

impl Dispatch<zwlr_data_control_manager_v1::ZwlrDataControlManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
        _: zwlr_data_control_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_data_control_device_v1::ZwlrDataControlDeviceV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_device_v1::Event::Selection { id: Some(offer) } = event {
            offer.destroy();
        }
    }

    fn event_created_child(
        opcode: u16,
        qhandle: &QueueHandle<Self>,
    ) -> Arc<dyn wayland_client::backend::ObjectData> {
        let _ = opcode;
        qhandle.make_data::<zwlr_data_control_offer_v1::ZwlrDataControlOfferV1, ()>(())
    }
}

impl Dispatch<zwlr_data_control_offer_v1::ZwlrDataControlOfferV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &zwlr_data_control_offer_v1::ZwlrDataControlOfferV1,
        _: zwlr_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_data_control_source_v1::ZwlrDataControlSourceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &zwlr_data_control_source_v1::ZwlrDataControlSourceV1,
        event: zwlr_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_source_v1::Event::Send { mime_type, fd } = event {
            let paths = paths_for(state);
            write_fd(fd, &mime_type, &paths);
        }
    }
}

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_data_device_manager::WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_data_device::WlDataDevice,
        _: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    fn event_created_child(
        opcode: u16,
        qhandle: &QueueHandle<Self>,
    ) -> Arc<dyn wayland_client::backend::ObjectData> {
        let _ = opcode;
        qhandle.make_data::<wl_data_source::WlDataSource, ()>(())
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_source::Event::Send { mime_type, fd } = event {
            let paths = paths_for(state);
            write_fd(fd, &mime_type, &paths);
        }
    }
}

static CLIP: Mutex<Option<Sender<u64>>> = Mutex::new(None);

pub fn offer(id: u64, tx: Sender<u64>, slot: Arc<PasteSlot>) {
    let mut guard = CLIP.lock().expect("clip");
    if guard.is_none() {
        *guard = Some(start(tx, slot));
    }
    if let Some(cmd) = guard.as_ref() {
        let _ = cmd.send(id);
    }
}
