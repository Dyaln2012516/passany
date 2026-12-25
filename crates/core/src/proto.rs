// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use serde::{Deserialize, Serialize};

/// Wire version 4 adds a monotonic sequence to unreliable mouse datagrams.
pub const VERSION: u8 = 4;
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
    /// Monotonic sender sequence for unreliable mouse datagrams. The receiver
    /// drops an older packet that arrives after a newer one.
    pub seq: u64,
    pub screen: u8,
    /// Horizontal position on the destination screen, 0.0–1.0.
    pub nx: f32,
    /// Vertical position on the destination screen, 0.0–1.0.
    pub ny: f32,
    pub x: f32,
    pub y: f32,
    pub buttons: u8,
    pub wheel: i16,
    /// Horizontal wheel (Windows WHEEL_DELTA units). Axis 2 / WM_MOUSEHWHEEL.
    pub wheel_h: i16,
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
    /// The driver took the cursor back while the left button was held on the
    /// receiver. If an OS file drag is in progress there, the receiver cancels
    /// it and answers with DragOffer; the driver accepts on its button-up.
    DragQuery,
}

pub fn encode(msg: &Msg) -> Result<Vec<u8>, String> {
    postcard::to_allocvec(msg).map_err(|e| e.to_string())
}

/// Encode into a thread-local slice; mouse/key datagrams stay tiny (<=512).
pub fn encode_cached(msg: &Msg) -> Result<Vec<u8>, String> {
    thread_local! {
        static BUF: std::cell::RefCell<[u8; 512]> = const { std::cell::RefCell::new([0u8; 512]) };
    }
    BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        let written = postcard::to_slice(msg, &mut *buf).map_err(|e| e.to_string())?;
        Ok(written.to_vec())
    })
}

pub fn decode(bytes: &[u8]) -> Result<Msg, String> {
    postcard::from_bytes(bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod proto_tests {
    use super::*;

    #[test]
    fn version_is_four_and_mouse_side_hwheel_roundtrip() {
        assert_eq!(VERSION, 4);
        let mouse = Mouse {
            seq: 42,
            screen: 1,
            nx: 0.25,
            ny: 0.75,
            x: 100.0,
            y: 200.0,
            buttons: 8 | 16,
            wheel: -120,
            wheel_h: 240,
        };
        let msg = Msg::Mouse(mouse);
        let bytes = encode(&msg).expect("encode");
        let bytes2 = encode_cached(&msg).expect("cached");
        assert_eq!(bytes, bytes2);
        match decode(&bytes).expect("decode") {
            Msg::Mouse(got) => {
                assert_eq!(got.seq, 42);
                assert_eq!(got.buttons, 8 | 16);
                assert_eq!(got.wheel, -120);
                assert_eq!(got.wheel_h, 240);
                assert_eq!(got.screen, 1);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn encode_cached_throughput_excludes_process_startup() {
        for _ in 0..10_000 {
            let m = Msg::Mouse(Mouse {
                seq: 1,
                screen: 0,
                nx: 0.5,
                ny: 0.5,
                x: 1.0,
                y: 1.0,
                buttons: 1,
                wheel: 0,
                wheel_h: 0,
            });
            let _ = encode_cached(&m).unwrap();
        }
        let start = std::time::Instant::now();
        let n = 500_000u32;
        let mut bytes = 0usize;
        for i in 0..n {
            let m = Msg::Mouse(Mouse {
                seq: i as u64 + 1,
                screen: 0,
                nx: (i as f32) * 1e-6,
                ny: 0.5,
                x: i as f32,
                y: 1.0,
                buttons: 1,
                wheel: 0,
                wheel_h: 0,
            });
            bytes += encode_cached(&m).unwrap().len();
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        eprintln!("BENCH encode_cached 500k: {ms:.3}ms bytes={bytes}");
        assert!(ms > 0.0 && bytes > 0);
    }
}
