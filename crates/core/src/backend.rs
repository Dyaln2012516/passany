// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use crate::proto::{Clip, ScreenInfo};

/// Blocks a platform paste callback until the network thread has the files on disk.
#[derive(Default)]
pub struct PasteSlot {
    inner: Mutex<Option<Vec<PathBuf>>>,
    cv: Condvar,
}

impl PasteSlot {
    pub fn reset(&self) {
        *self.inner.lock().expect("paste lock") = None;
    }

    pub fn finish(&self, paths: Vec<PathBuf>) {
        *self.inner.lock().expect("paste lock") = Some(paths);
        self.cv.notify_one();
    }

    pub fn wait(&self) -> Vec<PathBuf> {
        let mut guard = self.inner.lock().expect("paste lock");
        let start = std::time::Instant::now();
        while guard.is_none() {
            let (next, timeout) = self
                .cv
                .wait_timeout(guard, Duration::from_secs(30))
                .expect("paste lock");
            guard = next;
            if timeout.timed_out() || start.elapsed() > Duration::from_secs(120) {
                return Vec::new();
            }
        }
        guard.take().unwrap_or_default()
    }
}

/// What the local machine should do with a remote or routed event.
#[derive(Clone, Debug)]
pub enum Apply {
    Mouse {
        x: f32,
        y: f32,
        buttons: u8,
        wheel: i16,
        wheel_h: i16,
    },
    Key {
        hid: u16,
        down: bool,
    },
    Warp {
        x: f32,
        y: f32,
    },
    /// When true, the platform swallows local hardware input (it is still reported).
    Capture(bool),
    Clipboard(Clip),
    ArmFiles {
        id: u64,
        names: Vec<String>,
    },
    /// Place received drag files at (x, y) if a folder is under the cursor;
    /// otherwise leave them in Downloads/passany.
    DropFiles {
        paths: Vec<PathBuf>,
        x: f32,
        y: f32,
    },
    /// The driver left this machine with the (injected) left button held:
    /// report an OS file drag in progress as LocalEv::DragFiles and cancel it.
    QueryDrag,
}

#[derive(Clone, Debug)]
pub enum LocalEv {
    /// `delta` is this sample's movement. When it is set, `x` and `y` are not
    /// turned into a delta from the parked cursor.
    Motion {
        x: f32,
        y: f32,
        delta: Option<(f32, f32)>,
    },
    Button {
        button: u8,
        down: bool,
    },
    /// Vertical and horizontal wheel deltas (Windows WHEEL_DELTA units).
    Wheel {
        dy: i16,
        dx: i16,
    },
    Key {
        hid: u16,
        down: bool,
        mods: u8,
    },
    Clipboard(Clip),
    Files(Vec<PathBuf>),
    /// An OS file drag was in progress when the cursor crossed to a peer.
    DragFiles {
        paths: Vec<PathBuf>,
    },
    Paste(u64),
}

type Sink = Box<dyn Fn(LocalEv) -> Result<(), LocalEv> + Send + Sync>;
static SINK: std::sync::OnceLock<Sink> = std::sync::OnceLock::new();

/// Lets hooks hand input straight to the network loop instead of waking the
/// poll thread first.
pub fn set_sink(sink: Sink) {
    let _ = SINK.set(sink);
}

/// Err(ev) when no sink is set, so the caller can queue it the old way.
pub fn emit(ev: LocalEv) -> Result<(), LocalEv> {
    match SINK.get() {
        Some(sink) => sink(ev),
        None => Err(ev),
    }
}

pub trait Backend: Send {
    fn screens(&mut self) -> Vec<ScreenInfo>;
    fn poll(&mut self, wait: Duration) -> Vec<LocalEv>;
    fn apply(&mut self, ev: Apply);
    fn permissions(&self) -> String;
    /// True when the backend signals INPUT_WAKE for every queued event, so the
    /// input loop can block instead of polling.
    fn wakes(&self) -> bool {
        false
    }
}

/// Wakes the input loop when a backend queues an event.
pub struct Wake {
    flag: Mutex<bool>,
    cv: Condvar,
}

pub static INPUT_WAKE: Wake = Wake {
    flag: Mutex::new(false),
    cv: Condvar::new(),
};

impl Wake {
    pub fn notify(&self) {
        *self.flag.lock().unwrap() = true;
        self.cv.notify_one();
    }

    /// Block until notified or the timeout passes.
    pub fn wait(&self, max: Duration) {
        let flag = self.flag.lock().unwrap();
        let (mut flag, _) = self.cv.wait_timeout_while(flag, max, |f| !*f).unwrap();
        *flag = false;
    }
}
