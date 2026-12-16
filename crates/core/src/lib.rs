// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0
#![forbid(unsafe_code)]

pub mod backend;
pub mod clipboard;
pub mod control;
pub mod discover;
pub mod keys;
pub mod mouse;
pub mod pairing;
pub mod pointer;
pub mod proto;
#[cfg(feature = "net")]
pub mod quic;
pub mod topology;
pub mod transfer;

pub use backend::{emit, set_sink, Apply, Backend, LocalEv, PasteSlot, INPUT_WAKE};
pub use control::{Action, Control, Device, Mode};
pub use discover::{choose_ip, parse_manual, Nic};
#[cfg(feature = "net")]
pub use discover::{Discovery, Peer};
pub use proto::*;
#[cfg(feature = "net")]
pub use quic::{
    codes_match, hex_fp, parse_fp, peer_fingerprint, read_frame, recv_dgram, recv_msg, send_dgram,
    send_msg, write_frame, Identity, Node,
};
#[cfg(feature = "net")]
pub use quinn::{Connection, RecvStream, SendStream};
