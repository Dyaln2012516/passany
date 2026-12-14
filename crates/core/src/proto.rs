// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use serde::{Deserialize, Serialize};

pub const VERSION: u8 = 2;
pub const PORT: u16 = 24800;
pub const CHUNK: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum OsKind {
    Mac,
    Windows,
    Linux,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ScreenInfo {
    pub index: u8,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub dpi: f32,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Mouse {
    pub screen: u8,
    /// Horizontal position on the destination screen, 0.0–1.0.
    pub nx: f32,
    /// Vertical position on the destination screen, 0.0–1.0.
    pub ny: f32,
    pub x: f32,
    pub y: f32,
    pub buttons: u8,
    pub wheel: i16,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeyEv {
    pub hid: u16,
    pub down: bool,
    pub mods: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Clip {
    pub text: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<String>,
    pub png: Option<Vec<u8>>,
    pub private: bool,
}

impl Clip {
    pub fn empty(&self) -> bool {
        self.text.as_ref().map(|s| s.is_empty()).unwrap_or(true)
            && self.html.is_none()
            && self.rtf.is_none()
            && self.png.is_none()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEntry {
    pub rel: String,
    pub size: u64,
    pub dir: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Offer {
    pub id: u64,
    pub entries: Vec<FileEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileChunk {
    pub id: u64,
    pub rel: String,
    pub offset: u64,
    pub data: Vec<u8>,
    pub last: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Hello {
    pub version: u8,
    pub name: String,
    pub os: OsKind,
    /// The peer code this side is pairing with. Empty when not pairing.
    pub code: String,
    /// SPAKE2 message when pairing (see `pairing::PAKE_MARK`), else empty.
    pub proof: Vec<u8>,
    pub screens: Vec<ScreenInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Msg {
    Hello(Hello),
    PairOk,
    Mouse(Mouse),
    Key(KeyEv),
    FocusJump {
        device: String,
        screen: u8,
    },
    ReleaseAll,
    Clip(Clip),
    FileOffer(Offer),
    FileAccept {
        id: u64,
    },
    FileChunk(FileChunk),
    FileDone {
        id: u64,
        rel: String,
        sha256: [u8; 32],
    },
    Bye,
    /// Pairing refused. 0 = wrong code, 1 = missing or wrong secret.
    PairDenied {
        reason: u8,
    },
    /// Files dropped on the receiver after a drag crossed onto it. The
    /// receiver answers with FileAccept and the files stream as for paste.
    DragOffer(Offer),
    /// SPAKE2 reply from the code owner plus its key confirmation.
    PairPake {
        msg: Vec<u8>,
        confirm: Vec<u8>,
    },
    /// The requester's key confirmation; the owner pins it only if this matches.
    PairConfirm {
        confirm: Vec<u8>,
    },
    /// Rename one of the receiver's own screens. The owner stores the label and
    /// re-announces it, so both machines show the same name.
    Rename {
        screen: u8,
        name: String,
    },
    /// The user's device arrangement '(device, x, y)'. Newer stamp wins on both sides.
    Layout {
        stamp: u64,
        items: Vec<(String, f32, f32)>,
    },
    /// Latency probe. The peer echoes it as Pong over the same path
    /// (dgram = mouse path, else the ordered stream keys use).
    Ping {
        t: u64,
        dgram: bool,
    },
    Pong {
        t: u64,
        dgram: bool,
    },
}

pub fn encode(msg: &Msg) -> Result<Vec<u8>, String> {
    postcard::to_allocvec(msg).map_err(|e| e.to_string())
}

pub fn decode(bytes: &[u8]) -> Result<Msg, String> {
    postcard::from_bytes(bytes).map_err(|e| e.to_string())
}
