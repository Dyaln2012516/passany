// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver as StdReceiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use passany_core::topology::{layout_cards, ArrangeDevice, ArrangeScreen};
use passany_core::transfer::{self, IncomingTransfer};
use passany_core::{
    choose_ip, hex_fp, write_frame, Action, Apply, Control, Discovery, Hello, LocalEv, Msg, Nic,
    Node, OsKind, ScreenInfo, VERSION,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::config::Config;

#[derive(PartialEq)]
pub struct TileView {
    pub label: String,
    pub detail: String,
    pub edit: String,
    pub os: i32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub device: i32,
    pub name: String,
    pub screen: i32,
    pub hot: bool,
}

/// Set by the UI thread: schedules a refresh after publish changes the model.
pub static UI_KICK: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();

/// Sequence assigned to every locally-originated mouse datagram. QUIC
/// DATAGRAM is intentionally unreliable and unordered, so the peer uses this
/// value to discard an older coordinate that arrives after a newer one.
static NEXT_MOUSE_SEQ: AtomicU64 = AtomicU64::new(1);

pub struct UiModel {
    pub status: String,
    pub tiles: Vec<TileView>,
    /// Unscaled width of the screen row, in the same units as `TileView::x`.
    pub layout_w: f32,
    /// Unscaled height of the screen row, in the same units as `TileView::y`.
    pub layout_h: f32,
    pub fingerprint: String,
    pub code: String,
    pub permissions: String,
    pub permissions_ok: bool,
    pub device_count: i32,
    pub peer_count: i32,
    /// Localized result of the last pairing attempt, empty when idle.
    pub pair_msg: String,
    /// 0 working, 1 done, 2 failed: the colour of the status line.
    pub pair_kind: i32,
}

pub enum UiCmd {
    /// Dial an address. No UI any more; kept for tests and scripting.
    #[cfg_attr(not(test), allow(dead_code))]
    Connect(String),
    /// Pair with the peer whose code (and secret, if it set one) the user typed.
    Pair {
        code: String,
        secret: String,
    },
    /// Our own optional secret.
    Secret(String),
    /// Put our full pairing code on the local clipboard.
    CopyCode,
    Jump(String, i32),
    Map(bool),
    Reverse(bool),
    Rename(String, i32, String),
    Lang(String),
    /// Tray: stop edge crossing and capture without disconnecting.
    Pause(bool),
    /// A device tile was dragged by (dx, dy) card units on the arrangement canvas.
    Place(String, f32, f32),
}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    node: Node,
    mut control: Control,
    mut config: Config,
    config_dir: PathBuf,
    nics: Vec<Nic>,
    screens: Vec<ScreenInfo>,
    mut local_rx: UnboundedReceiver<LocalEv>,
    apply_tx: std::sync::mpsc::Sender<Apply>,
    mut ui_rx: UnboundedReceiver<UiCmd>,
    paste_rx: StdReceiver<u64>,
    paste_slot: Arc<passany_core::PasteSlot>,
    model: Arc<Mutex<UiModel>>,
    permissions: String,
) {
    control.set_local_screens(screens);
    if !config.ring.is_empty() {
        control.reorder(&config.ring);
    }
    control.layout = config.layout.clone();
    control.explicit = config
        .edges
        .iter()
        .map(|(f, e, t)| passany_core::topology::Explicit {
            from: f.clone(),
            edge: *e,
            to: t.clone(),
        })
        .collect();
    for (fp, _) in &config.trusted {
        node.trust(*fp);
    }
    // TLS: pinned fingerprints are fully trusted. Any other certificate may
    // finish the (mutual) handshake only into a pairing-only state: the only
    // messages handled are the SPAKE2 pairing exchange, and the link is
    // dropped after PAIRING_WINDOW unless it pairs.
    node.set_pairing(true);
    let me = node.fingerprint();
    // Keep the user-entered secret for the UI, while deriving the Argon2id
    // value used by the pairing protocol. Older configs may have a plaintext
    // secret without a derived value, so derive it on first startup.
    if !config.secret.is_empty() {
        let key = hex_bytes(&passany_core::pairing::secret_key(&config.secret, &me));
        if config.secret_key != key {
            config.secret_key = key;
            config.save(&config_dir);
        }
    }
    let mut pair = PairState::default();
    let mut seen: HashMap<[u8; 32], SocketAddr> = config.last_addr.iter().copied().collect();
    let mut discovery = choose_ip(&nics).and_then(|ip| {
        Discovery::start(
            &config.name,
            ip,
            node.local_addr()
                .map(|a| a.port())
                .unwrap_or(passany_core::PORT),
            &hex_fp(&node.fingerprint()),
        )
        .ok()
    });
    let mut advertised = choose_ip(&nics);
    let mut peers: HashMap<String, passany_core::Connection> = HashMap::new();
    let mut by_fp: HashMap<[u8; 32], String> = HashMap::new();
    let mut greeted: HashSet<usize> = HashSet::new();
    let mut last_mouse_seq: HashMap<usize, u64> = HashMap::new();
    let mut dialing: HashMap<SocketAddr, Dial> = HashMap::new();
    let (peer_tx, mut peer_rx) = tokio::sync::mpsc::unbounded_channel::<PeerEvent>();
    let mut highlight_until: Option<(String, u8, Instant)> = None;
    // Drag-transfer id → cursor point on this machine when the drop was offered.
    let mut pending_drops: HashMap<u64, (f32, f32)> = HashMap::new();
    let (drop_tx, mut drop_rx) =
        tokio::sync::mpsc::unbounded_channel::<(u64, Vec<std::path::PathBuf>)>();
    // File offers still waiting for the peer's FileAccept, resent on the
    // current session until they time out.
    let mut pending_offers: HashMap<u64, PendingOffer> = HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    publish(&control, &model, &config, &node, &permissions, &pair);
    loop {
        tokio::select! {
            Some(ev) = local_rx.recv() => {
                // Collapse consecutive Motion samples so Wi-Fi jitter cannot
                // backlog hundreds of absolute positions on the peer.
                for ev in drain_local(&mut local_rx, ev) {
                    let actions = match ev {
                        LocalEv::Motion { x, y, delta } => control.on_pointer(x, y, delta),
                        LocalEv::Button { button, down } => {
                            let actions = control.on_button(button, down);
                            track_offers(&actions, &mut pending_offers);
                            for action in &actions {
                                // A drag pulled back from a peer lands where the button came up.
                                if let Action::Send(_, Msg::FileAccept { id }) = action {
                                    pending_drops.insert(*id, control.drop_point());
                                }
                            }
                            actions
                        }
                        LocalEv::Wheel { dy, dx } => control.on_wheel(dy, dx),
                        LocalEv::Key { hid, down, mods } => control.on_key(hid, down, mods),
                        LocalEv::Clipboard(clip) => control.on_local_clip(clip),
                        LocalEv::Files(paths) => {
                            let actions = control.on_local_files(&paths, rand_id());
                            track_offers(&actions, &mut pending_offers);
                            actions
                        }
                        LocalEv::DragFiles { paths } => control.on_drag_files(paths),
                        LocalEv::Paste(id) => control.on_paste(id),
                    };
                    dispatch(&mut control, actions, &peers, &apply_tx, &mut highlight_until);
                }
            }
            Some(cmd) = ui_rx.recv() => match cmd {
                UiCmd::Connect(text) => {
                    if let Some(addr) = passany_core::parse_manual(&text) {
                        schedule_dial(&node, addr, &mut dialing, &peer_tx);
                        if !config.manual.iter().any(|m| m == &text) {
                            config.manual.push(text);
                            config.save(&config_dir);
                        }
                    }
                }
                UiCmd::Pair { code, secret } => {
                    let code = code.trim().to_string();
                    if !passany_core::pairing::valid_code(&code) {
                        pair.say("err-code");
                    } else if code == config.code {
                        pair.say("err-self");
                    } else {
                        pair.target = Some((code, secret, Instant::now() + PAIR_TIMEOUT));
                        pair.pending.clear();
                        pair.contacted = false;
                        pair.say_for("pairing", PAIR_TIMEOUT);
                        for (fp, addr) in &seen {
                            if !node.is_trusted(*fp) {
                                schedule_dial(&node, *addr, &mut dialing, &peer_tx);
                            }
                        }
                        for addr in config.manuals() {
                            schedule_dial(&node, addr, &mut dialing, &peer_tx);
                        }
                    }
                }
                UiCmd::Secret(secret) => {
                    config.secret = secret;
                    config.secret_key = hex_bytes(&passany_core::pairing::secret_key(&config.secret, &node.fingerprint()));
                    config.save(&config_dir);
                }
                UiCmd::CopyCode => {
                    let clip = passany_core::Clip { text: Some(config.code.clone()), ..passany_core::Clip::default() };
                    // Mark it as incoming so the code is not synced to peers.
                    control.clips.incoming(&clip);
                    let _ = apply_tx.send(Apply::Clipboard(clip));
                }
                UiCmd::Jump(device, screen) => {
                    if control.devices.iter().any(|d| d.name == device) {
                        let actions = control.jump(&device, screen as u8);
                        dispatch(&mut control, actions, &peers, &apply_tx, &mut highlight_until);
                    }
                }
                UiCmd::Pause(on) => {
                    let actions = control.set_paused(on);
                    dispatch(&mut control, actions, &peers, &apply_tx, &mut highlight_until);
                }
                UiCmd::Map(on) => {
                    control.map_mods = on;
                    config.map_modifiers = on;
                    config.save(&config_dir);
                }
                UiCmd::Reverse(on) => {
                    control.reverse = on;
                    config.reverse_ring = on;
                    config.save(&config_dir);
                }
                UiCmd::Rename(device, screen, name) => {
                    // Exactly the tile that was picked: its owner stores the label.
                    let screen = u8::try_from(screen).unwrap_or(0);
                    if device == control.local {
                        rename_local(&control, &mut config, &config_dir, &node, &peers, screen, &name);
                    } else if let Some(conn) = peers.get(&device).cloned() {
                        tokio::spawn(async move {
                            let _ = passany_core::send_msg(&conn, &Msg::Rename { screen, name }).await;
                        });
                    }
                }
                UiCmd::Place(name, dx, dy) => {
                    let list: Vec<(String, usize)> = control.devices.iter().map(|d| (d.name.clone(), d.screens.len())).collect();
                    let mut blocks = passany_core::topology::blocks(&list, &control.layout);
                    if let Some(b) = blocks.iter().find(|b| b.name == name).cloned() {
                        let (x, y) = passany_core::topology::snap(&blocks, &name, b.x + dx, b.y + dy);
                        blocks.iter_mut().filter(|b| b.name == name).for_each(|b| (b.x, b.y) = (x, y));
                        let items = blocks.into_iter().map(|b| (b.name, b.x, b.y)).collect();
                        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64);
                        set_layout(&mut control, &mut config, &config_dir, items, stamp);
                        let msg = Msg::Layout { stamp, items: config.layout.clone() };
                        for conn in peers.values() {
                            let conn = conn.clone();
                            let msg = msg.clone();
                            tokio::spawn(async move { let _ = passany_core::send_msg(&conn, &msg).await; });
                        }
                    }
                }
                UiCmd::Lang(code) => {
                    config.lang = crate::i18n::normalize(&code).to_string();
                    config.save(&config_dir);
                }
            },
            Some(event) = peer_rx.recv() => match event {
                PeerEvent::Failed { addr } => {
                    if let Some(state) = dialing.get_mut(&addr) {
                        state.inflight = false;
                    }
                }
                PeerEvent::Connected { addr, conn } => {
                    if let Some(state) = dialing.get_mut(&addr) {
                        state.inflight = false;
                    }
                    if conn.close_reason().is_none() {
                        greet(&conn, &control, &config, &node, &mut pair, &mut greeted).await;
                        spawn_link(conn, peer_tx.clone(), paste_slot.clone(), node.clone(), drop_tx.clone());
                    }
                }
                PeerEvent::Incoming { conn, msg } => {
                    if let Msg::FileAccept { id } = &msg {
                        pending_offers.remove(id);
                    }
                    on_peer(&mut control, &mut config, &config_dir, &node, conn, msg, &mut peers, &mut by_fp, &mut greeted, &apply_tx, &mut highlight_until, &mut pair, &mut pending_drops, &mut last_mouse_seq).await;
                }
            },
            // Only take the attempt here. Awaiting the handshake inside select!
            // would drop it half-way whenever another branch fires first.
            Some(incoming) = node.accept_incoming() => {
                let (tx, slot, node, drop_tx) = (peer_tx.clone(), paste_slot.clone(), node.clone(), drop_tx.clone());
                tokio::spawn(async move {
                    if let Ok(conn) = incoming.await {
                        spawn_link(conn, tx, slot, node, drop_tx);
                    }
                });
            }
            Some((id, paths)) = drop_rx.recv() => {
                let (x, y) = pending_drops.remove(&id).unwrap_or((0.0, 0.0));
                if !paths.is_empty() {
                    let _ = apply_tx.send(Apply::DropFiles { paths, x, y });
                }
            }
            _ = tick.tick() => {
                reap_dead(&mut control, &mut peers, &mut by_fp, &mut greeted, &apply_tx, &mut highlight_until, &mut last_mouse_seq);
                retry_offers(&mut pending_offers, &peers, &mut control, &mut pair);
                if XFER_FAILED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    pair.say_for("err-transfer", Duration::from_secs(10));
                }
                while let Ok(id) = paste_rx.try_recv() {
                    let actions = control.on_paste(id);
                    dispatch(&mut control, actions, &peers, &apply_tx, &mut highlight_until);
                }
                pair.expire();
                if let Some(disc) = discovery.as_ref() {
                    for peer in disc.poll() {
                        if let Some(fp) = passany_core::parse_fp(&peer.fingerprint) {
                            if fp != me {
                                seen.insert(fp, peer.addr);
                            }
                        }
                    }
                }
                let pairing = pair.active();
                for (fp, addr) in &seen {
                    let alive = by_fp.get(fp).and_then(|name| peers.get(name)).is_some_and(|conn| conn.close_reason().is_none());
                    if !alive && (pairing || node.is_trusted(*fp)) {
                        schedule_dial(&node, *addr, &mut dialing, &peer_tx);
                    }
                }
                let best = choose_ip(&nics_now());
                if best != advertised {
                    if let (Some(ip), Some(disc)) = (best, discovery.as_mut()) {
                        let port = node.local_addr().map(|a| a.port()).unwrap_or(passany_core::PORT);
                        let _ = disc.register(&config.name, ip, port, &hex_fp(&node.fingerprint()));
                        advertised = best;
                    }
                }
                for addr in config.manuals() {
                    let alive = peers.values().any(|conn| conn.remote_address() == addr && conn.close_reason().is_none());
                    if !alive {
                        schedule_dial(&node, addr, &mut dialing, &peer_tx);
                    }
                }
                if highlight_until.as_ref().is_some_and(|(_, _, t)| Instant::now() > *t) {
                    highlight_until = None;
                }
                publish(&control, &model, &config, &node, &permissions, &pair);
            }
        }
    }
}

/// Set when a file stream died after the peer accepted the offer.
static XFER_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const OFFER_RETRY: Duration = Duration::from_secs(2);
const OFFER_TRIES: u8 = 5;

struct PendingOffer {
    peer: String,
    msg: Msg,
    last: Instant,
    tries: u8,
}

fn track_offers(actions: &[Action], pending: &mut HashMap<u64, PendingOffer>) {
    for action in actions {
        if let Action::Send(peer, msg) = action {
            let id = match msg {
                Msg::DragOffer(o) | Msg::FileOffer(o) => o.id,
                _ => continue,
            };
            pending.insert(
                id,
                PendingOffer {
                    peer: peer.clone(),
                    msg: msg.clone(),
                    last: Instant::now(),
                    tries: 1,
                },
            );
        }
    }
}

/// Resend offers nobody answered, on whatever session the peer has now.
/// After OFFER_TRIES the transfer is dropped and the user is told.
fn retry_offers(
    pending: &mut HashMap<u64, PendingOffer>,
    peers: &HashMap<String, passany_core::Connection>,
    control: &mut Control,
    pair: &mut PairState,
) {
    let now = Instant::now();
    let mut failed = Vec::new();
    for (id, offer) in pending.iter_mut() {
        if now.saturating_duration_since(offer.last) < OFFER_RETRY {
            continue;
        }
        if offer.tries >= OFFER_TRIES {
            failed.push(*id);
            continue;
        }
        offer.tries += 1;
        offer.last = now;
        if let Some(conn) = peers.get(&offer.peer) {
            eprintln!("offer {id:x}: no answer, resending (try {})", offer.tries);
            let (conn, msg) = (conn.clone(), offer.msg.clone());
            tokio::spawn(async move {
                let _ = passany_core::send_msg(&conn, &msg).await;
            });
        }
    }
    for id in failed {
        pending.remove(&id);
        let _ = control.take_outgoing(id);
        eprintln!("offer {id:x}: peer never answered, giving up");
        pair.say_for("err-transfer", Duration::from_secs(10));
    }
}

/// Which of two live sessions with the same peer to keep. Both machines see
/// the same pair, so both pick the same one. A session the same side opened
/// again replaces its predecessor; otherwise the one dialed by the machine with
/// the lower fingerprint wins.
fn prefer_new(
    old: &passany_core::Connection,
    new: &passany_core::Connection,
    me: [u8; 32],
    peer: [u8; 32],
) -> bool {
    let dialer = |c: &passany_core::Connection| if c.side().is_client() { me } else { peer };
    // A peer only dials when it thinks the session is gone. Against an
    // established session that means the old one is dead (a restart), so the
    // new one wins whoever dialed it. Two links born together are a
    // simultaneous dial, settled by fingerprint.
    let settled = born(old).is_some_and(|t| t.elapsed() >= Duration::from_secs(3));
    settled || dialer(old) == dialer(new) || dialer(new) == me.min(peer)
}

static BORN: std::sync::Mutex<Option<HashMap<usize, Instant>>> = std::sync::Mutex::new(None);

fn born(conn: &passany_core::Connection) -> Option<Instant> {
    BORN.lock().ok()?.as_ref()?.get(&conn.stable_id()).copied()
}

fn note_born(conn: &passany_core::Connection, alive: bool) {
    if let Ok(mut map) = BORN.lock() {
        let map = map.get_or_insert_with(HashMap::new);
        if alive {
            map.insert(conn.stable_id(), Instant::now());
        } else {
            map.remove(&conn.stable_id());
        }
    }
}

struct Dial {
    started: Instant,
    inflight: bool,
}

enum PeerEvent {
    Incoming {
        conn: passany_core::Connection,
        msg: Msg,
    },
    Connected {
        addr: SocketAddr,
        conn: passany_core::Connection,
    },
    Failed {
        addr: SocketAddr,
    },
}

#[allow(clippy::too_many_arguments)]
async fn on_peer(
    control: &mut Control,
    config: &mut Config,
    dir: &Path,
    node: &Node,
    conn: passany_core::Connection,
    msg: Msg,
    peers: &mut HashMap<String, passany_core::Connection>,
    by_fp: &mut HashMap<[u8; 32], String>,
    greeted: &mut HashSet<usize>,
    apply_tx: &std::sync::mpsc::Sender<Apply>,
    highlight: &mut Option<(String, u8, Instant)>,
    pair: &mut PairState,
    pending_drops: &mut HashMap<u64, (f32, f32)>,
    last_mouse_seq: &mut HashMap<usize, u64>,
) {
    let Some(fp) = peer_fp(&conn) else {
        return;
    };
    if fp == node.fingerprint() {
        conn.close(0u32.into(), b"self");
        return;
    }
    let trusted = node.is_trusted(fp);
    match msg {
        Msg::Hello(hello) => {
            if hello.version != VERSION {
                return;
            }
            if !trusted {
                if hello.code == passany_core::pairing::PAKE_MARK {
                    owner_pake(config, node, &conn, fp, &hello, pair);
                    return;
                }
                if pair.active() {
                    // We asked to pair. Wait for its PairOk before trusting it.
                    pair.pending.insert(conn.stable_id(), hello);
                    if greeted.insert(conn.stable_id()) {
                        let ours = our_hello(control, config, node, pair, Some(&conn));
                        let _ = passany_core::send_msg(&conn, &Msg::Hello(ours)).await;
                        note_hello();
                    }
                } else {
                    conn.close(0u32.into(), b"unpaired");
                }
                return;
            }
            // A peer that restarts reconnects before the old session times
            // out. Keep one session per peer and close the other, by a rule
            // both sides evaluate the same way (see prefer_new).
            let known = by_fp
                .get(&fp)
                .cloned()
                .unwrap_or_else(|| hello.name.clone());
            if let Some(old) = peers.get(&known).cloned() {
                if old.stable_id() != conn.stable_id() && old.close_reason().is_none() {
                    if prefer_new(&old, &conn, node.fingerprint(), fp) {
                        eprintln!("session: replacing old link to {known}");
                        greeted.remove(&old.stable_id());
                        last_mouse_seq.remove(&old.stable_id());
                        old.close(0u32.into(), b"replaced");
                        // The old process is gone with whatever it was doing
                        // (driving us, being driven): reset, as for a dropped link.
                        let actions = control.set_offline(&known);
                        dispatch(control, actions, peers, apply_tx, highlight);
                    } else {
                        eprintln!("session: duplicate link to {known} closed");
                        conn.close(0u32.into(), b"duplicate");
                        return;
                    }
                }
            }
            by_fp.insert(fp, hello.name.clone());
            peers.insert(hello.name.clone(), conn.clone());
            control.upsert(&hello);
            remember_addr(config, dir, fp, conn.remote_address());
            // The dialer already sent Hello. Only the acceptor replies, once,
            // so the two Hellos cannot ping-pong.
            if greeted.insert(conn.stable_id()) {
                let ours = our_hello(control, config, node, pair, Some(&conn));
                let _ = passany_core::send_msg(&conn, &Msg::Hello(ours)).await;
                let _ = passany_core::send_msg(&conn, &Msg::PairOk).await;
                note_hello();
            }
            // Offer our arrangement; the side with the older one adopts it.
            if !config.layout.is_empty() {
                let msg = Msg::Layout {
                    stamp: config.layout_stamp,
                    items: config.layout.clone(),
                };
                let _ = passany_core::send_msg(&conn, &msg).await;
            }
        }
        Msg::PairPake { msg, confirm } => {
            let id = conn.stable_id();
            if trusted || !pair.active() {
                return;
            }
            let Some(state) = pair.pake.remove(&id) else {
                return;
            };
            let exp = exporter(&conn);
            match passany_core::pairing::pake_finish(state, &msg) {
                Some(key) => {
                    use passany_core::pairing::{confirm as conf, ct_eq};
                    if ct_eq(&confirm, &conf(&key, b"owner", &exp)) {
                        pair.verified.insert(id);
                    }
                    // Always answer, so the owner counts a wrong guess.
                    let reply = Msg::PairConfirm {
                        confirm: conf(&key, b"req", &exp),
                    };
                    let _ = passany_core::send_msg(&conn, &reply).await;
                }
                None => conn.close(0u32.into(), b"pake"),
            }
        }
        Msg::PairConfirm { confirm } => {
            let id = conn.stable_id();
            if trusted {
                return;
            }
            let Some((key, hello)) = pair.owner_keys.remove(&id) else {
                return;
            };
            let ip = conn.remote_address().ip();
            let exp = exporter(&conn);
            let want = passany_core::pairing::confirm(&key, b"req", &exp);
            if passany_core::pairing::ct_eq(&confirm, &want) {
                pair.limiter.success(ip);
                eprintln!("pairing: {} paired from {ip}", passany_core::hex_fp(&fp));
                admit(control, config, dir, node, &conn, fp, &hello, peers, by_fp);
                if greeted.insert(id) {
                    let ours = our_hello(control, config, node, pair, Some(&conn));
                    let _ = passany_core::send_msg(&conn, &Msg::Hello(ours)).await;
                    note_hello();
                }
                let _ = passany_core::send_msg(&conn, &Msg::PairOk).await;
                pair.say("paired");
            } else {
                let n = pair.limiter.fail(ip, Instant::now());
                eprintln!("pairing: failed attempt {n} from {ip} (wrong code or secret)");
                deny(&conn, if config.secret_key.is_empty() { 0 } else { 1 });
            }
        }
        Msg::PairOk => {
            if let Some(hello) = pair.pending.remove(&conn.stable_id()) {
                // Only a peer that proved the SPAKE2 key may be pinned.
                if !trusted && pair.active() && pair.verified.remove(&conn.stable_id()) {
                    admit(control, config, dir, node, &conn, fp, &hello, peers, by_fp);
                    pair.target = None;
                    pair.say("paired");
                }
            }
        }
        Msg::PairDenied { reason } => {
            if !trusted && pair.active() {
                pair.pending.remove(&conn.stable_id());
                pair.target = None;
                pair.say(if reason == 2 {
                    "err-locked"
                } else if reason == 1 {
                    "err-secret"
                } else {
                    "err-code"
                });
                conn.close(0u32.into(), b"denied");
            }
        }
        _ if !trusted => {}
        Msg::Mouse(mouse) => {
            if !accept_mouse_seq(last_mouse_seq, conn.stable_id(), mouse.seq) {
                return;
            }
            let actions = control.on_remote_mouse(&mouse);
            dispatch(control, actions, peers, apply_tx, highlight);
        }
        Msg::Key(ev) => {
            let actions = control.on_remote_key(&ev);
            dispatch(control, actions, peers, apply_tx, highlight);
        }
        Msg::ReleaseAll => {
            let actions = control.on_release_all();
            dispatch(control, actions, peers, apply_tx, highlight);
            if let Some(name) = by_fp.get(&fp) {
                control.note_peer_active(&name.clone());
            }
        }
        Msg::Layout { stamp, items } => {
            if stamp > config.layout_stamp {
                set_layout(control, config, dir, items, stamp);
            }
        }
        Msg::Rename { screen, name } => {
            rename_local(control, config, dir, node, peers, screen, &name);
        }
        Msg::FocusJump { device, screen } => {
            let actions = control.on_focus_jump(&device, screen);
            dispatch(control, actions, peers, apply_tx, highlight);
        }
        Msg::Clip(clip) => {
            let actions = control.on_remote_clip(clip);
            dispatch(control, actions, peers, apply_tx, highlight);
        }
        Msg::DragOffer(offer) => {
            let from = by_fp.get(&fp).cloned().unwrap_or_default();
            let id = offer.id;
            let at = control.drop_point();
            pending_drops.insert(id, at);
            crate::transfers::expect(&offer, &from);
            let actions = control.on_drag_offer(&from, offer);
            dispatch(control, actions, peers, apply_tx, highlight);
        }
        Msg::DragQuery => {
            let from = by_fp.get(&fp).cloned().unwrap_or_default();
            let actions = control.on_drag_query(&from);
            dispatch(control, actions, peers, apply_tx, highlight);
        }
        Msg::FileOffer(offer) => {
            let from = by_fp
                .get(&peer_fp(&conn).unwrap_or([0; 32]))
                .cloned()
                .unwrap_or_default();
            crate::transfers::expect(&offer, &from);
            let actions = control.on_offer(&from, offer);
            dispatch(control, actions, peers, apply_tx, highlight);
        }
        Msg::FileAccept { id } => {
            if let Some(files) = control.take_outgoing(id) {
                let conn = conn.clone();
                let peer = by_fp
                    .get(&peer_fp(&conn).unwrap_or([0; 32]))
                    .cloned()
                    .unwrap_or_default();
                let total = files
                    .iter()
                    .filter_map(|(_, p)| std::fs::metadata(p).ok())
                    .map(|m| m.len())
                    .sum();
                let name = crate::transfers::label(files.iter().map(|(rel, _)| rel.as_str()));
                let done = crate::transfers::start(id, name, peer, true, total);
                tokio::spawn(async move {
                    let sent = async {
                        let (mut send, _recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
                        // Keys and clicks are their own streams at priority 0; file data
                        // only gets what they leave.
                        let _ = send.set_priority(-1);
                        let mut pacer = Pacer::new(conn.clone());
                        for (rel, path) in files {
                            send_tree(&mut send, &path, &rel, id, &done, &mut pacer).await?;
                        }
                        send.finish().map_err(|e| e.to_string())
                    };
                    if let Err(err) = sent.await {
                        eprintln!("transfer {id:x}: {err}");
                        XFER_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    crate::transfers::finish(id, true);
                });
            }
        }
        Msg::Bye => {
            if let Some(fp) = peer_fp(&conn) {
                // A Bye from a replaced session must not drop the live one.
                let current = by_fp
                    .get(&fp)
                    .and_then(|name| peers.get(name))
                    .is_some_and(|c| c.stable_id() == conn.stable_id());
                if !current {
                    return;
                }
                if let Some(name) = by_fp.remove(&fp) {
                    peers.remove(&name);
                    last_mouse_seq.remove(&conn.stable_id());
                    let actions = control.set_offline(&name);
                    dispatch(control, actions, peers, apply_tx, highlight);
                }
            }
        }
        _ => {}
    }
}

#[derive(Default)]
struct PairState {
    /// Peer code and secret the user typed, until the attempt times out.
    target: Option<(String, String, Instant)>,
    /// Hellos from peers we asked to pair with, waiting for their PairOk.
    pending: HashMap<usize, Hello>,
    /// Requester: SPAKE2 state per connection, and links whose owner proved the key.
    pake: HashMap<usize, passany_core::pairing::PakeState>,
    verified: HashSet<usize>,
    /// Owner: session key and Hello per connection, until the requester confirms.
    owner_keys: HashMap<usize, (Vec<u8>, Hello)>,
    limiter: passany_core::pairing::Limiter,
    /// A peer answered this attempt, so a timeout is not "nobody found".
    contacted: bool,
    msg: &'static str,
    msg_until: Option<Instant>,
}

const PAIR_TIMEOUT: Duration = Duration::from_secs(10);

impl PairState {
    fn active(&self) -> bool {
        self.target.as_ref().is_some_and(|t| Instant::now() < t.2)
    }

    fn say(&mut self, key: &'static str) {
        self.say_for(key, Duration::from_secs(8));
    }

    fn say_for(&mut self, key: &'static str, long: Duration) {
        eprintln!("pair-status: {key}");
        self.msg = key;
        self.msg_until = Some(Instant::now() + long);
    }

    fn expire(&mut self) {
        if self.target.as_ref().is_some_and(|t| Instant::now() >= t.2) {
            self.target = None;
            self.pending.clear();
            self.pake.clear();
            self.verified.clear();
            self.say(if self.contacted {
                "pair-timeout"
            } else {
                "no-peer"
            });
        }
        if self.msg_until.is_some_and(|t| Instant::now() >= t) {
            self.msg = "";
            self.msg_until = None;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn admit(
    control: &mut Control,
    config: &mut Config,
    dir: &Path,
    node: &Node,
    conn: &passany_core::Connection,
    fp: [u8; 32],
    hello: &Hello,
    peers: &mut HashMap<String, passany_core::Connection>,
    by_fp: &mut HashMap<[u8; 32], String>,
) {
    config.trusted.retain(|(t, _)| *t != fp);
    config.trusted.push((fp, hello.name.clone()));
    node.trust(fp);
    config.last_addr.retain(|(f, _)| *f != fp);
    config.last_addr.push((fp, conn.remote_address()));
    config.save(dir);
    by_fp.insert(fp, hello.name.clone());
    peers.insert(hello.name.clone(), conn.clone());
    control.upsert(hello);
}

/// Reliable messages (keys, clicks) go through one writer per link, so a key
/// up can never overtake its key down.
fn send_ordered(conn: &passany_core::Connection, msg: Msg) {
    type Queues = std::sync::Mutex<HashMap<usize, UnboundedSender<Msg>>>;
    static QUEUES: std::sync::OnceLock<Queues> = std::sync::OnceLock::new();
    let mut queues = QUEUES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    queues.retain(|_, q| !q.is_closed());
    let queue = queues.entry(conn.stable_id()).or_insert_with(|| {
        let (queue, mut rx) = tokio::sync::mpsc::unbounded_channel::<Msg>();
        let conn = conn.clone();
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if passany_core::send_msg(&conn, &msg).await.is_err() {
                    break;
                }
            }
        });
        queue
    });
    let _ = queue.send(msg);
}

fn set_layout(
    control: &mut Control,
    config: &mut Config,
    dir: &Path,
    items: Vec<(String, f32, f32)>,
    stamp: u64,
) {
    control.layout = items.clone();
    config.layout = items;
    config.layout_stamp = stamp;
    config.save(dir);
}

/// Saves where a paired peer answered, for a fast reconnect after restart.
fn remember_addr(config: &mut Config, dir: &Path, fp: [u8; 32], addr: SocketAddr) {
    if config.last_addr.iter().any(|(f, a)| *f == fp && *a == addr) {
        return;
    }
    config.last_addr.retain(|(f, _)| *f != fp);
    config.last_addr.push((fp, addr));
    config.save(dir);
}

/// Owner side of SPAKE2: rate-limit, answer with our message and confirmation.
fn owner_pake(
    config: &Config,
    node: &Node,
    conn: &passany_core::Connection,
    fp: [u8; 32],
    hello: &Hello,
    pair: &mut PairState,
) {
    let ip = conn.remote_address().ip();
    if let Some(wait) = pair.limiter.locked(ip, Instant::now()) {
        eprintln!("pairing: {ip} locked out for {wait}s after repeated failures");
        deny(conn, 2);
        return;
    }
    let me = node.fingerprint();
    let key = parse_hex(&config.secret_key);
    let pw = passany_core::pairing::pake_password(&config.code, &key);
    let (state, msg) = passany_core::pairing::pake_start_owner(&pw, &fp, &me);
    let Some(session) = passany_core::pairing::pake_finish(state, &hello.proof) else {
        let n = pair.limiter.fail(ip, Instant::now());
        eprintln!("pairing: malformed SPAKE2 message {n} from {ip}");
        deny(conn, 0);
        return;
    };
    let confirm = passany_core::pairing::confirm(&session, b"owner", &exporter(conn));
    pair.owner_keys
        .insert(conn.stable_id(), (session, hello.clone()));
    let conn = conn.clone();
    tokio::spawn(async move {
        let _ = passany_core::send_msg(&conn, &Msg::PairPake { msg, confirm }).await;
    });
}

/// TLS exporter for this QUIC session; binds the pairing to this very channel.
fn exporter(conn: &passany_core::Connection) -> Vec<u8> {
    let mut out = vec![0u8; 32];
    if conn
        .export_keying_material(&mut out, b"EXPORTER-passany-pair-v3", b"")
        .is_err()
    {
        out.clear();
    }
    out
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .filter_map(|i| u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok())
        .collect()
}

fn deny(conn: &passany_core::Connection, reason: u8) {
    let conn = conn.clone();
    tokio::spawn(async move {
        let _ = passany_core::send_msg(&conn, &Msg::PairDenied { reason }).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        conn.close(0u32.into(), b"denied");
    });
}

/// Drain the local input channel and merge each run of consecutive moves into
/// one. Relative deltas are summed so no step is lost while driving a peer;
/// the latest absolute position wins. Buttons/keys/wheel stay in order at
/// motion boundaries.
const MAX_LOCAL_DRAIN: usize = 256;

fn drain_local(rx: &mut UnboundedReceiver<LocalEv>, first: LocalEv) -> Vec<LocalEv> {
    let mut raw = vec![first];
    // A high-polling-rate mouse can keep this channel non-empty forever. Do
    // not let one select! branch monopolize the network task, otherwise peer
    // traffic, keepalive bookkeeping, and reconnect checks stop being polled.
    while raw.len() < MAX_LOCAL_DRAIN {
        let Ok(ev) = rx.try_recv() else { break };
        raw.push(ev);
    }
    let mut out = Vec::with_capacity(raw.len());
    for ev in raw {
        match (out.last_mut(), ev) {
            (
                Some(LocalEv::Motion {
                    delta: Some((px, py)),
                    ..
                }),
                LocalEv::Motion {
                    x,
                    y,
                    delta: Some((dx, dy)),
                },
            ) => {
                let (sx, sy) = (*px + dx, *py + dy);
                *out.last_mut().unwrap() = LocalEv::Motion {
                    x,
                    y,
                    delta: Some((sx, sy)),
                };
            }
            (Some(LocalEv::Motion { .. }), ev @ LocalEv::Motion { .. }) => {
                *out.last_mut().unwrap() = ev;
            }
            (_, ev) => out.push(ev),
        }
    }
    out
}

fn dispatch(
    control: &mut Control,
    actions: Vec<Action>,
    peers: &HashMap<String, passany_core::Connection>,
    apply_tx: &std::sync::mpsc::Sender<Apply>,
    highlight: &mut Option<(String, u8, Instant)>,
) {
    for action in actions {
        match action {
            Action::Send(name, mut msg) => {
                if let Some(conn) = peers.get(&name) {
                    if let Msg::Mouse(mouse) = &mut msg {
                        mouse.seq = NEXT_MOUSE_SEQ.fetch_add(1, Ordering::Relaxed);
                        // Absolute positions, so a dropped datagram is caught by
                        // the next one. The sequence also lets the receiver
                        // discard an older packet delivered after a newer one.
                        let _ = passany_core::send_dgram(conn, &msg);
                    } else {
                        send_ordered(conn, msg);
                    }
                }
            }
            Action::Apply(ev) => {
                #[cfg(target_os = "macos")]
                if let Apply::Capture(on) = &ev {
                    // The Mac event tap is independent of the backend apply
                    // thread. Publish the desired capture state before the
                    // command enters that queue so a transition cannot expose
                    // one frame of local input or swallow the first remote
                    // frame while the backend lock is busy.
                    passany_macos::prepare_capture(*on);
                }
                let _ = apply_tx.send(ev);
            }
            Action::Highlight(name, screen) => {
                let _ = control;
                *highlight = Some((name, screen, Instant::now() + Duration::from_millis(450)));
            }
        }
    }
}

fn accept_mouse_seq(last: &mut HashMap<usize, u64>, conn_id: usize, seq: u64) -> bool {
    // Sequence zero is reserved for malformed or locally constructed test
    // messages. Every production datagram is assigned a positive sequence in
    // dispatch before it is sent.
    if seq == 0 {
        return false;
    }
    if let Some(previous) = last.get(&conn_id) {
        if seq <= *previous {
            return false;
        }
    }
    last.insert(conn_id, seq);
    true
}

/// How long an unpinned certificate may stay connected to try pairing.
const PAIRING_WINDOW: Duration = Duration::from_secs(20);

fn spawn_link(
    conn: passany_core::Connection,
    tx: UnboundedSender<PeerEvent>,
    slot: Arc<passany_core::PasteSlot>,
    node: Node,
    drop_tx: UnboundedSender<(u64, Vec<std::path::PathBuf>)>,
) {
    note_born(&conn, true);
    tokio::spawn(async move {
        // An unpinned certificate gets PAIRING_WINDOW to finish pairing.
        let mut deadline = (!peer_fp(&conn).is_some_and(|fp| node.is_trusted(fp)))
            .then(|| tokio::time::Instant::now() + PAIRING_WINDOW);
        // Streams are read in their own task: inside select! a datagram would
        // cancel a half-read stream and its message (a key, a click) was lost.
        let (rel_conn, rel_tx) = (conn.clone(), tx.clone());
        let mut reliable = tokio::spawn(async move {
            loop {
                match passany_core::recv_msg(&rel_conn).await {
                    Ok(msg) => {
                        if rel_tx
                            .send(PeerEvent::Incoming {
                                conn: rel_conn.clone(),
                                msg,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(err) => {
                        // A malformed or truncated reliable stream should not
                        // strand an otherwise healthy link. `recv_msg` handles
                        // one stream at a time, so discard that stream and keep
                        // accepting the next one. Only leave when QUIC reports
                        // the connection itself has closed.
                        if rel_conn.close_reason().is_some() {
                            break;
                        }
                        eprintln!("reliable receive: {err}");
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                }
            }
        });
        loop {
            tokio::select! {
                _ = async { tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)).await }, if deadline.is_some() => {
                    if peer_fp(&conn).is_some_and(|fp| node.is_trusted(fp)) {
                        deadline = None;
                    } else {
                        eprintln!("pairing: dropping unpaired link from {}", conn.remote_address());
                        conn.close(0u32.into(), b"pairing timeout");
                        break;
                    }
                }
                msg = passany_core::recv_dgram(&conn) => {
                    match msg {
                        Ok(msg) => { if tx.send(PeerEvent::Incoming { conn: conn.clone(), msg }).is_err() { break; } }
                        Err(err) => {
                            // A bad or obsolete datagram is isolated to that
                            // packet. Keep the reliable/control channel alive
                            // unless QUIC itself has closed the connection.
                            if conn.close_reason().is_some() {
                                break;
                            }
                            eprintln!("datagram receive: {err}");
                        }
                    }
                }
                _ = &mut reliable => break,
                bi = conn.accept_bi() => {
                    // Files only from paired peers.
                    let allowed = peer_fp(&conn).is_some_and(|fp| node.is_trusted(fp));
                    if let (true, Ok((_send, mut recv))) = (allowed, bi) {
                        let dir = downloads();
                        let slot = slot.clone();
                        let drop_tx = drop_tx.clone();
                        tokio::spawn(async move {
                            let (id, paths) = receive_files(&mut recv, &dir).await.unwrap_or((0, Vec::new()));
                            if id & DRAG_BIT != 0 {
                                // Move whole top-level items (folders stay intact).
                                let stage = drop_dir(&dir, id);
                                let mut tops: Vec<std::path::PathBuf> = Vec::new();
                                for path in &paths {
                                    let first = path.strip_prefix(&stage).ok().and_then(|r| r.components().next());
                                    if let Some(first) = first {
                                        let top = stage.join(first);
                                        if !tops.contains(&top) {
                                            tops.push(top);
                                        }
                                    }
                                }
                                let _ = drop_tx.send((id, tops));
                            } else {
                                slot.finish(paths);
                            }
                        });
                    }
                }
            }
        }
        reliable.abort();
        note_born(&conn, false);
    });
}

fn schedule_dial(
    node: &Node,
    addr: SocketAddr,
    dialing: &mut HashMap<SocketAddr, Dial>,
    tx: &UnboundedSender<PeerEvent>,
) {
    let now = Instant::now();
    if let Some(state) = dialing.get(&addr) {
        if state.inflight || now.saturating_duration_since(state.started) < Duration::from_secs(1) {
            return;
        }
    }
    dialing.insert(
        addr,
        Dial {
            started: now,
            inflight: true,
        },
    );
    let node = node.clone();
    let tx = tx.clone();
    tokio::spawn(async move {
        match node.connect(addr).await {
            Ok(conn) => {
                let _ = tx.send(PeerEvent::Connected { addr, conn });
            }
            Err(err) => {
                eprintln!("connect {addr}: {err}");
                let _ = tx.send(PeerEvent::Failed { addr });
            }
        }
    });
}

async fn greet(
    conn: &passany_core::Connection,
    control: &Control,
    config: &Config,
    node: &Node,
    pair: &mut PairState,
    greeted: &mut HashSet<usize>,
) {
    greeted.insert(conn.stable_id());
    let hello = our_hello(control, config, node, pair, Some(conn));
    let _ = passany_core::send_msg(conn, &Msg::Hello(hello)).await;
    note_hello();
}

fn our_hello(
    control: &Control,
    config: &Config,
    node: &Node,
    pair: &mut PairState,
    conn: Option<&passany_core::Connection>,
) -> Hello {
    // A pairing request carries a SPAKE2 message keyed on the peer's code and
    // secret. The code itself never goes on the wire.
    let (code, proof) = match (&pair.target, conn) {
        (Some((code, secret, until)), Some(conn))
            if Instant::now() < *until && !peer_fp(conn).is_some_and(|f| node.is_trusted(f)) =>
        {
            let peer = peer_fp(conn).unwrap_or_default();
            let key = passany_core::pairing::secret_key(secret, &peer);
            let pw = passany_core::pairing::pake_password(code, &key);
            let (state, msg) =
                passany_core::pairing::pake_start_requester(&pw, &node.fingerprint(), &peer);
            pair.pake.insert(conn.stable_id(), state);
            pair.contacted = true;
            (passany_core::pairing::PAKE_MARK.to_string(), msg)
        }
        _ => (String::new(), Vec::new()),
    };
    Hello {
        version: VERSION,
        name: control.local.clone(),
        os: control.os,
        code,
        proof,
        screens: hello_screens(control, config),
    }
}

fn reap_dead(
    control: &mut Control,
    peers: &mut HashMap<String, passany_core::Connection>,
    by_fp: &mut HashMap<[u8; 32], String>,
    greeted: &mut HashSet<usize>,
    apply_tx: &std::sync::mpsc::Sender<Apply>,
    highlight: &mut Option<(String, u8, Instant)>,
    last_mouse_seq: &mut HashMap<usize, u64>,
) {
    let dead: Vec<(String, usize)> = peers
        .iter()
        .filter(|(_, conn)| conn.close_reason().is_some())
        .map(|(name, conn)| (name.clone(), conn.stable_id()))
        .collect();
    for (name, id) in dead {
        peers.remove(&name);
        greeted.remove(&id);
        last_mouse_seq.remove(&id);
        by_fp.retain(|_, peer| peer != &name);
        let actions = control.set_offline(&name);
        dispatch(control, actions, peers, apply_tx, highlight);
    }
}

#[cfg(test)]
static HELLO_SENDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn note_hello() {
    #[cfg(test)]
    {
        HELLO_SENDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

async fn send_tree(
    send: &mut passany_core::SendStream,
    path: &Path,
    rel: &str,
    id: u64,
    done: &std::sync::atomic::AtomicU64,
    pacer: &mut Pacer,
) -> Result<(), String> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let path = path.to_path_buf();
    let rel_owned = rel.to_string();
    let worker = tokio::task::spawn_blocking(move || {
        transfer::stream_file(&path, &rel_owned, id, passany_core::CHUNK, |chunk| {
            tx.blocking_send(chunk)
                .map_err(|e| std::io::Error::other(e.to_string()))
        })
    });
    while let Some(chunk) = rx.recv().await {
        let rel = chunk.rel.clone();
        let last = chunk.last;
        let len = chunk.data.len() as u64;
        write_frame(send, &Msg::FileChunk(chunk)).await?;
        done.fetch_add(len, std::sync::atomic::Ordering::Relaxed);
        pacer.sent(len).await;
        if last {
            let hash = worker
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            write_frame(
                send,
                &Msg::FileDone {
                    id,
                    rel,
                    sha256: hash,
                },
            )
            .await?;
            return Ok(());
        }
    }
    Ok(())
}

/// Paces file data by delay, LEDBAT style. Priority alone only orders our
/// own send queue; a full Wi-Fi or router queue still holds mouse packets
/// back. So watch the RTT: when it climbs well above the quiet value, the
/// transfer is building a queue and backs off; otherwise it speeds up.
struct Pacer {
    conn: passany_core::Connection,
    /// Lowest RTT in the current and previous few-second window. Windows
    /// roll over so one lucky sample on a jittery Wi-Fi link doesn't pin
    /// the target forever.
    floor: (Duration, Duration),
    window: Instant,
    rate: f64,
    debt: Duration,
    checked: Instant,
}

impl Pacer {
    const MIN_RATE: f64 = 3.0 * 1024.0 * 1024.0;
    const MAX_RATE: f64 = 1024.0 * 1024.0 * 1024.0;

    fn new(conn: passany_core::Connection) -> Self {
        let rtt = conn.rtt();
        Pacer {
            conn,
            floor: (rtt, rtt),
            window: Instant::now(),
            rate: 8.0 * 1024.0 * 1024.0,
            debt: Duration::ZERO,
            checked: Instant::now(),
        }
    }

    async fn sent(&mut self, bytes: u64) {
        if self.checked.elapsed() >= Duration::from_millis(50) {
            self.checked = Instant::now();
            let rtt = self.conn.rtt();
            if self.window.elapsed() >= Duration::from_secs(4) {
                self.window = Instant::now();
                self.floor = (rtt, self.floor.0);
            }
            self.floor.0 = self.floor.0.min(rtt);
            let base = self.floor.0.min(self.floor.1);
            // Allow a few ms of queue, more on links that are slow anyway.
            let target = base + Duration::from_millis(4).max(base / 2);
            self.rate = if rtt > target {
                (self.rate * 0.8).max(Self::MIN_RATE)
            } else {
                (self.rate * 1.1).min(Self::MAX_RATE)
            };
        }
        self.debt += Duration::from_secs_f64(bytes as f64 / self.rate);
        // Timers are millisecond-grained; sleep in a few-ms steps.
        if self.debt >= Duration::from_millis(4) {
            let start = Instant::now();
            tokio::time::sleep(self.debt).await;
            self.debt = self.debt.saturating_sub(start.elapsed());
        }
    }
}

async fn receive_files(
    recv: &mut passany_core::RecvStream,
    dir: &Path,
) -> Result<(u64, Vec<PathBuf>), String> {
    // Disk writes and hashing run on a blocking thread so they never hold up
    // the runtime that carries input. The small channel is the back-pressure:
    // a slow disk slows this stream down, nothing else.
    let (tx, rx) = tokio::sync::mpsc::channel::<Msg>(8);
    let dir = dir.to_path_buf();
    let writer = tokio::task::spawn_blocking(move || write_files(rx, &dir));
    while let Ok(msg) = passany_core::read_frame(recv).await {
        if !matches!(msg, Msg::FileChunk(_) | Msg::FileDone { .. }) || tx.send(msg).await.is_err() {
            break;
        }
    }
    drop(tx);
    writer.await.map_err(|e| e.to_string())?
}

fn write_files(
    mut rx: tokio::sync::mpsc::Receiver<Msg>,
    dir: &Path,
) -> Result<(u64, Vec<PathBuf>), String> {
    let mut incoming = IncomingTransfer::new(dir);
    let mut progress: Option<std::sync::Arc<std::sync::atomic::AtomicU64>> = None;
    let mut pending: HashMap<String, [u8; 32]> = HashMap::new();
    let mut ready = Vec::new();
    let mut id = 0u64;
    let result = (|| {
        while let Some(msg) = rx.blocking_recv() {
            match msg {
                Msg::FileChunk(chunk) => {
                    id = chunk.id;
                    if progress.is_none() {
                        if chunk.id & DRAG_BIT != 0 {
                            // Fresh folder per drag, so names don't collide with
                            // older downloads and only this drop gets moved.
                            incoming = IncomingTransfer::new(drop_dir(dir, chunk.id));
                        }
                        incoming
                            .begin(&passany_core::Offer {
                                id: chunk.id,
                                entries: vec![],
                            })
                            .map_err(|e| e.to_string())?;
                        progress = Some(crate::transfers::begin_incoming(chunk.id));
                    }
                    let len = chunk.data.len() as u64;
                    let rel = chunk.rel.clone();
                    if let Some(hash) = incoming.push(&chunk).map_err(|e| e.to_string())? {
                        pending.insert(rel, hash);
                    }
                    if let Some(p) = &progress {
                        p.fetch_add(len, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Msg::FileDone { rel, sha256, .. } => {
                    let Some(path) = incoming.path_of(&rel).map(|p| p.to_path_buf()) else {
                        continue;
                    };
                    let actual = pending
                        .remove(&rel)
                        .or_else(|| transfer::sha256_file(&path).ok());
                    if actual == Some(sha256) {
                        ready.push(path);
                    } else {
                        eprintln!("sha256 mismatch for {rel}");
                        let _ = std::fs::remove_file(&path);
                    }
                }
                _ => break,
            }
        }
        Ok::<(), String>(())
    })();
    if progress.is_some() {
        crate::transfers::finish(id, false);
    }
    result.map(|_| (id, ready))
}

/// High bit of a transfer id marks a cross-screen drag drop.
const DRAG_BIT: u64 = 1 << 62;

fn drop_dir(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!(".drop-{id:x}"))
}

fn peer_fp(conn: &passany_core::Connection) -> Option<[u8; 32]> {
    passany_core::peer_fingerprint(conn)
}

fn publish(
    control: &Control,
    model: &Arc<Mutex<UiModel>>,
    config: &Config,
    node: &Node,
    permissions: &str,
    pair: &PairState,
) {
    let (hot, hot_screen) = control.active_screen();
    let devices: Vec<ArrangeDevice> = control
        .devices
        .iter()
        .enumerate()
        .filter(|(_, device)| device.online || device.name == control.local)
        .map(|(index, device)| ArrangeDevice {
            device: index,
            name: device.name.clone(),
            os: match device.os {
                passany_core::OsKind::Mac => 0,
                passany_core::OsKind::Windows => 1,
                passany_core::OsKind::Linux => 2,
            },
            screens: if device.screens.is_empty() {
                vec![ArrangeScreen {
                    index: 0,
                    x: 0,
                    y: 0,
                    width: 1280,
                    height: 800,
                    name: "screen".into(),
                    alias: String::new(),
                    dpi: 96.0,
                }]
            } else {
                device
                    .screens
                    .iter()
                    .map(|screen| ArrangeScreen {
                        index: screen.index,
                        x: screen.x,
                        y: screen.y,
                        width: screen.width,
                        height: screen.height,
                        name: (device.name == control.local)
                            .then(|| config.screen_name(&device.name, screen.index))
                            .flatten()
                            .unwrap_or(&screen.name)
                            .to_string(),
                        alias: String::new(),
                        dpi: screen.dpi,
                    })
                    .collect()
            },
        })
        .collect();
    // Equal cards. The window scales and centers the row from the live canvas size.
    let row = layout_cards(&devices, &control.layout);
    let tiles = row
        .tiles
        .into_iter()
        .map(|placed| TileView {
            hot: control
                .devices
                .get(placed.device)
                .is_some_and(|d| d.name == hot)
                && placed.screen == hot_screen,
            label: placed.label,
            detail: placed.detail,
            edit: placed.edit,
            os: placed.os as i32,
            x: placed.x,
            y: placed.y,
            w: placed.w,
            h: placed.h,
            device: placed.device as i32,
            name: control
                .devices
                .get(placed.device)
                .map(|d| d.name.clone())
                .unwrap_or_default(),
            screen: placed.screen as i32,
        })
        .collect();
    let mode = match &control.mode {
        passany_core::Mode::Local => crate::i18n::tr(&config.lang, "local").to_string(),
        passany_core::Mode::Driving(name) => crate::i18n::driving(&config.lang, name),
        passany_core::Mode::Driven => crate::i18n::tr(&config.lang, "driven").to_string(),
    };
    let linked = control
        .devices
        .iter()
        .filter(|device| device.online && device.name != control.local)
        .count();
    let status = if linked == 0 {
        format!("{}  {mode}", config.name)
    } else {
        format!(
            "{}  {mode} · {}",
            config.name,
            crate::i18n::peers(&config.lang, linked)
        )
    };
    let pair_msg = if pair.msg.is_empty() {
        String::new()
    } else {
        let text = crate::i18n::tr(&config.lang, pair.msg);
        if pair.msg == "no-peer" {
            format!("{} · {text}", crate::i18n::tr(&config.lang, "pair-timeout"))
        } else {
            text.to_string()
        }
    };
    let pair_kind = match pair.msg {
        "pairing" => 0,
        "paired" => 1,
        _ => 2,
    };
    let (devices, peers) = (control.devices.len() as i32, linked as i32);
    if let Ok(mut ui) = model.lock() {
        if ui.status == status
            && ui.tiles == tiles
            && (ui.layout_w, ui.layout_h) == (row.width, row.height)
            && ui.code == config.code
            && ui.permissions == permissions
            && (ui.device_count, ui.peer_count) == (devices, peers)
            && ui.pair_msg == pair_msg
            && ui.pair_kind == pair_kind
        {
            return;
        }
        ui.status = status;
        ui.tiles = tiles;
        ui.layout_w = row.width;
        ui.layout_h = row.height;
        ui.fingerprint = hex_fp(&node.fingerprint());
        ui.code = config.code.clone();
        ui.permissions = permissions.to_string();
        ui.device_count = devices;
        ui.peer_count = peers;
        ui.pair_msg = pair_msg;
        ui.pair_kind = pair_kind;
    }
    if let Some(kick) = UI_KICK.get() {
        kick();
    }
}

/// Store a label for one of our screens and tell every peer.
fn rename_local(
    control: &Control,
    config: &mut Config,
    dir: &Path,
    node: &Node,
    peers: &HashMap<String, passany_core::Connection>,
    screen: u8,
    name: &str,
) {
    config.set_screen_name(&control.local, screen, name);
    config.save(dir);
    let hello = Msg::Hello(our_hello(
        control,
        config,
        node,
        &mut PairState::default(),
        None,
    ));
    for conn in peers.values() {
        let conn = conn.clone();
        let msg = hello.clone();
        tokio::spawn(async move {
            let _ = passany_core::send_msg(&conn, &msg).await;
        });
    }
}

fn hello_screens(control: &Control, config: &Config) -> Vec<ScreenInfo> {
    control
        .devices
        .iter()
        .find(|device| device.name == control.local)
        .map(|device| {
            device
                .screens
                .iter()
                .map(|screen| {
                    let mut screen = screen.clone();
                    if let Some(name) = config.screen_name(&device.name, screen.index) {
                        screen.name = name.to_string();
                    }
                    screen
                })
                .collect()
        })
        .unwrap_or_default()
}

fn downloads() -> PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    let dir = PathBuf::from(home).join("Downloads").join("passany");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn rand_id() -> u64 {
    let mut buf = [0u8; 8];
    let _ = getrandom::getrandom(&mut buf);
    // Clear the drag bit, or a clipboard paste could be taken for a drag.
    u64::from_le_bytes(buf) & !DRAG_BIT
}

/// Interfaces, re-read at most every 5s (the net tick runs every 100ms, and
/// macOS needs a networksetup process to tell Wi-Fi from wired).
fn nics_now() -> Vec<Nic> {
    static CACHE: Mutex<Option<(Instant, Vec<Nic>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap();
    match &*cache {
        Some((at, nics)) if at.elapsed() < Duration::from_secs(5) => nics.clone(),
        _ => {
            let nics = nics_uncached();
            *cache = Some((Instant::now(), nics.clone()));
            nics
        }
    }
}

fn nics_uncached() -> Vec<Nic> {
    #[cfg(target_os = "linux")]
    {
        return passany_linux::nics();
    }
    #[cfg(target_os = "macos")]
    {
        return passany_macos::nics();
    }
    #[cfg(target_os = "windows")]
    {
        return passany_windows::nics();
    }
    #[allow(unreachable_code)]
    Vec::new()
}

pub fn local_os() -> OsKind {
    #[cfg(target_os = "macos")]
    {
        OsKind::Mac
    }
    #[cfg(target_os = "windows")]
    {
        OsKind::Windows
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        OsKind::Linux
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pairing_times_out_after_ten_seconds_with_the_right_text() {
        for (contacted, want) in [(false, "no-peer"), (true, "pair-timeout")] {
            let mut pair = PairState {
                target: Some((
                    "abcdefgh".into(),
                    String::new(),
                    Instant::now() + PAIR_TIMEOUT,
                )),
                contacted,
                ..Default::default()
            };
            assert_eq!(PAIR_TIMEOUT, Duration::from_secs(10));
            pair.expire();
            assert!(pair.active(), "still pairing before the deadline");
            pair.target = Some(("abcdefgh".into(), String::new(), Instant::now()));
            pair.expire();
            assert!(!pair.active() && pair.msg == want, "{} vs {want}", pair.msg);
        }
    }

    use super::*;
    use passany_core::{
        Apply, Clip, Control, Identity, LocalEv, Node, OsKind, PasteSlot, ScreenInfo,
    };
    use std::sync::mpsc;
    use std::time::Duration;

    /// The two-node tests share global counters; run them one at a time.
    static NET_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn screen(name: &str, width: u32, height: u32) -> ScreenInfo {
        ScreenInfo {
            index: 0,
            x: 0,
            y: 0,
            width,
            height,
            dpi: 1.0,
            name: name.into(),
        }
    }

    fn model(name: &str) -> UiModel {
        UiModel {
            status: name.into(),
            tiles: Vec::new(),
            layout_w: 1.0,
            layout_h: 1.0,
            fingerprint: String::new(),
            code: "Ab3dE59z".into(),
            permissions: String::new(),
            permissions_ok: true,
            device_count: 0,
            peer_count: 0,
            pair_msg: String::new(),
            pair_kind: 0,
        }
    }

    async fn wait_apply(rx: &mpsc::Receiver<Apply>, mut pred: impl FnMut(&Apply) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        let mut seen = Vec::new();
        loop {
            if tokio::time::Instant::now() > deadline {
                panic!("timed out waiting for the peer to apply an event. saw {seen:?}");
            }
            match rx.try_recv() {
                Ok(ev) if pred(&ev) => return,
                Ok(ev) => seen.push(format!("{ev:?}")),
                Err(mpsc::TryRecvError::Empty) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(err) => panic!("{err}"),
            }
        }
    }

    #[tokio::test]
    async fn two_nodes_handshake_then_clipboard_and_keys() {
        let _serial = NET_TESTS.lock().await;
        HELLO_SENDS.store(0, std::sync::atomic::Ordering::Relaxed);
        let dir_a = std::env::temp_dir().join(format!("passany-hs-a-{}", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("passany-hs-b-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
        let mut cfg_a = Config::load(&dir_a);
        cfg_a.name = "mac".into();
        cfg_a.code = "Zz9yXw8V".into();
        cfg_a.lang = "zh-CN".into();
        let mut cfg_b = Config::load(&dir_b);
        cfg_b.name = "win".into();
        cfg_b.code = "Ab3dE59z".into();
        cfg_b.secret = "pw".into();
        cfg_b.lang = "zh-CN".into();

        let node_a = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .expect("bind a");
        let node_b = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .expect("bind b");
        node_a.set_pairing(true);
        node_b.set_pairing(true);
        let addr_b = node_b.local_addr().unwrap();

        let model_a = Arc::new(Mutex::new(model("mac")));
        let model_b = Arc::new(Mutex::new(model("win")));
        let (ui_tx_a, ui_rx_a) = tokio::sync::mpsc::unbounded_channel();
        let (local_tx_a, local_rx_a) = tokio::sync::mpsc::unbounded_channel();
        let (apply_tx_a, _apply_rx_a) = mpsc::channel();
        let (apply_tx_b, apply_rx_b) = mpsc::channel();
        let (_paste_tx_a, paste_rx_a) = mpsc::channel();
        let (_paste_tx_b, paste_rx_b) = mpsc::channel();
        let slot_a = Arc::new(PasteSlot::default());
        let slot_b = Arc::new(PasteSlot::default());

        tokio::spawn(run(
            node_a,
            Control::new("mac", OsKind::Mac),
            cfg_a,
            dir_a.clone(),
            Vec::new(),
            vec![screen("mbp", 1440, 900)],
            local_rx_a,
            apply_tx_a,
            ui_rx_a,
            paste_rx_a,
            slot_a,
            model_a.clone(),
            "ok".into(),
        ));
        tokio::spawn(run(
            node_b,
            Control::new("win", OsKind::Windows),
            cfg_b,
            dir_b.clone(),
            Vec::new(),
            vec![screen("panel", 1920, 1080)],
            tokio::sync::mpsc::unbounded_channel().1,
            apply_tx_b,
            tokio::sync::mpsc::unbounded_channel().1,
            paste_rx_b,
            slot_b,
            model_b.clone(),
            "ok".into(),
        ));

        ui_tx_a
            .send(UiCmd::Pair {
                code: "Ab3dE59z".into(),
                secret: "pw".into(),
            })
            .expect("pair");
        ui_tx_a
            .send(UiCmd::Connect(addr_b.to_string()))
            .expect("connect");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let peer_device = loop {
            if tokio::time::Instant::now() > deadline {
                let status_a = model_a.lock().unwrap().status.clone();
                let status_b = model_b.lock().unwrap().status.clone();
                panic!("handshake did not finish\nmac: {status_a}\nwin: {status_b}");
            }
            let ready = {
                let ui_a = model_a.lock().unwrap();
                let ui_b = model_b.lock().unwrap();
                let mac_sees_win = ui_a.tiles.iter().any(|tile| tile.name.contains("win"));
                let win_sees_mac = ui_b.tiles.iter().any(|tile| tile.name.contains("mac"));
                if mac_sees_win && win_sees_mac {
                    assert!(
                        ui_a.status.contains("已连接 1"),
                        "status should count the peer: {}",
                        ui_a.status
                    );
                    assert!(ui_a.tiles.iter().any(|tile| tile.label.contains("panel")));
                    assert!(ui_b.tiles.iter().any(|tile| tile.label.contains("mbp")));
                    ui_a.tiles
                        .iter()
                        .find(|tile| tile.name.contains("win"))
                        .map(|tile| tile.device)
                } else {
                    None
                }
            };
            if ready.is_some() {
                break ready;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(
            HELLO_SENDS.load(std::sync::atomic::Ordering::Relaxed),
            2,
            "dialer Hello plus one acceptor reply, and no ping-pong"
        );

        peer_device.expect("win tile");
        ui_tx_a.send(UiCmd::Jump("win".into(), 0)).expect("jump");
        let drive_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            if tokio::time::Instant::now() > drive_deadline {
                panic!(
                    "jump did not start driving: {}",
                    model_a.lock().unwrap().status
                );
            }
            if model_a.lock().unwrap().status.contains("正在控制") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        local_tx_a
            .send(LocalEv::Key {
                hid: 4,
                down: true,
                mods: 0,
            })
            .expect("key");
        local_tx_a
            .send(LocalEv::Clipboard(Clip {
                text: Some("ping-from-mac".into()),
                ..Clip::default()
            }))
            .expect("clip");

        wait_apply(&apply_rx_b, |ev| {
            matches!(ev, Apply::Key { hid: 4, down: true })
        })
        .await;
        wait_apply(&apply_rx_b, |ev| {
            matches!(ev, Apply::Clipboard(clip) if clip.text.as_deref() == Some("ping-from-mac"))
        })
        .await;
        // Parked cursor is the mac screen center (720, 450). +10px is one move,
        // carried on an unreliable datagram rather than a spawned stream task.
        local_tx_a
            .send(LocalEv::Motion {
                x: 730.0,
                y: 450.0,
                delta: None,
            })
            .expect("move");
        wait_apply(
            &apply_rx_b,
            |ev| matches!(ev, Apply::Mouse { x, .. } if (*x - 970.0).abs() < 1.0),
        )
        .await;
        assert_eq!(
            HELLO_SENDS.load(std::sync::atomic::Ordering::Relaxed),
            2,
            "traffic must not start another Hello loop"
        );
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    /// An unpinned certificate only gets the pairing exchange: a wrong guess is
    /// denied, input and clipboard are ignored, and 5 failures lock it out.
    #[tokio::test]
    async fn unknown_cert_is_pairing_only_and_rate_limited() {
        let _serial = NET_TESTS.lock().await;
        let dir_b = std::env::temp_dir().join(format!("passany-sec-b-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir_b);
        let mut cfg_b = Config::load(&dir_b);
        cfg_b.name = "win".into();
        cfg_b.code = "Ab3dE59z".into();
        cfg_b.secret = "pw".into();
        let node_b = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .unwrap();
        node_b.set_pairing(true);
        let fp_b = node_b.fingerprint();
        let addr_b = node_b.local_addr().unwrap();
        let (apply_tx_b, apply_rx_b) = mpsc::channel();
        let (_paste_tx_b, paste_rx_b) = mpsc::channel();
        tokio::spawn(run(
            node_b,
            Control::new("win", OsKind::Windows),
            cfg_b,
            dir_b.clone(),
            Vec::new(),
            vec![screen("panel", 1920, 1080)],
            tokio::sync::mpsc::unbounded_channel().1,
            apply_tx_b,
            tokio::sync::mpsc::unbounded_channel().1,
            paste_rx_b,
            Arc::new(PasteSlot::default()),
            Arc::new(Mutex::new(model("win"))),
            "ok".into(),
        ));
        let evil = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .unwrap();
        evil.set_pairing(true);
        let me = evil.fingerprint();
        let mut reasons = Vec::new();
        for attempt in 0..6 {
            let conn = evil
                .connect(addr_b)
                .await
                .expect("TLS completes into pairing-only state");
            // Right code, wrong secret.
            let key = passany_core::pairing::secret_key("nope", &fp_b);
            let pw = passany_core::pairing::pake_password("Ab3dE59z", &key);
            let (state, msg) = passany_core::pairing::pake_start_requester(&pw, &me, &fp_b);
            let hello = Hello {
                version: VERSION,
                name: "evil".into(),
                os: OsKind::Linux,
                code: passany_core::pairing::PAKE_MARK.into(),
                proof: msg,
                screens: Vec::new(),
            };
            passany_core::send_msg(&conn, &Msg::Hello(hello))
                .await
                .unwrap();
            if attempt == 0 {
                // Input and clipboard from an unpinned cert must be ignored.
                let clip = passany_core::Clip {
                    text: Some("pwned".into()),
                    ..Default::default()
                };
                let _ = passany_core::send_msg(&conn, &Msg::Clip(clip)).await;
                let _ = passany_core::send_dgram(&conn, &Msg::ReleaseAll);
            }
            let mut state = Some(state);
            let reason = loop {
                let reply =
                    tokio::time::timeout(Duration::from_secs(3), passany_core::recv_msg(&conn))
                        .await
                        .expect("owner answers")
                        .expect("message");
                match reply {
                    Msg::PairPake { msg, confirm } => {
                        let key = passany_core::pairing::pake_finish(state.take().unwrap(), &msg)
                            .unwrap();
                        let exp = exporter(&conn);
                        assert_ne!(
                            confirm,
                            passany_core::pairing::confirm(&key, b"owner", &exp)
                        );
                        let mine = passany_core::pairing::confirm(&key, b"req", &exp);
                        passany_core::send_msg(&conn, &Msg::PairConfirm { confirm: mine })
                            .await
                            .unwrap();
                    }
                    Msg::PairDenied { reason } => break reason,
                    Msg::PairOk | Msg::Hello(_) => panic!("unpinned cert must not pair"),
                    _ => {}
                }
            };
            reasons.push(reason);
            conn.close(0u32.into(), b"bye");
        }
        assert_eq!(
            reasons,
            vec![1, 1, 1, 1, 1, 2],
            "secret errors, then lockout"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        while let Ok(ev) = apply_rx_b.try_recv() {
            assert!(
                !matches!(ev, Apply::Clipboard(_)),
                "clipboard from unpinned cert applied"
            );
        }
        let saved = std::fs::read_to_string(dir_b.join("passany.conf")).unwrap();
        assert!(!saved.contains("trust="), "nothing pinned");
        assert!(saved.contains("secret_key=") && saved.contains("secret=pw"));
        let _ = std::fs::remove_dir_all(&dir_b);
    }
}

#[cfg(test)]
mod drain_local_tests {
    use super::*;

    fn mv(x: f32, d: Option<(f32, f32)>) -> LocalEv {
        LocalEv::Motion {
            x,
            y: 10.0,
            delta: d,
        }
    }

    #[test]
    fn relative_moves_are_summed_and_the_latest_position_kept() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        for x in [2.0, 3.0] {
            tx.send(mv(x, Some((1.0, -0.5)))).unwrap();
        }
        tx.send(LocalEv::Button {
            button: 0,
            down: true,
        })
        .unwrap();
        tx.send(mv(9.0, Some((5.0, 0.0)))).unwrap();
        let out = drain_local(&mut rx, mv(1.0, Some((1.0, -0.5))));
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(matches!(out[0], LocalEv::Motion { x, delta: Some((3.0, -1.5)), .. } if x == 3.0));
        assert!(matches!(
            out[1],
            LocalEv::Button {
                button: 0,
                down: true
            }
        ));
        assert!(matches!(out[2], LocalEv::Motion { x, delta: Some((5.0, 0.0)), .. } if x == 9.0));
    }

    #[test]
    fn absolute_moves_keep_only_the_latest() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(mv(5.0, None)).unwrap();
        tx.send(mv(7.0, None)).unwrap();
        let out = drain_local(&mut rx, mv(1.0, None));
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(matches!(out[0], LocalEv::Motion { x, delta: None, .. } if x == 7.0));
    }

    #[test]
    fn local_drain_yields_after_a_large_motion_burst() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        for x in 0..300 {
            tx.send(mv(x as f32, Some((1.0, 0.0)))).unwrap();
        }
        let out = drain_local(&mut rx, mv(-1.0, Some((1.0, 0.0))));
        assert_eq!(out.len(), 1, "consecutive motion should still coalesce");
        assert!(
            rx.try_recv().is_ok(),
            "the bounded drain must leave work for select!"
        );
    }
}

#[cfg(test)]
mod mouse_sequence_tests {
    use super::accept_mouse_seq;
    use std::collections::HashMap;

    #[test]
    fn accepts_only_strictly_new_positive_sequences_per_connection() {
        let mut last = HashMap::new();
        assert!(!accept_mouse_seq(&mut last, 7, 0));
        assert!(accept_mouse_seq(&mut last, 7, 1));
        assert!(!accept_mouse_seq(&mut last, 7, 1));
        assert!(!accept_mouse_seq(&mut last, 7, 0));
        assert!(accept_mouse_seq(&mut last, 7, 2));
        assert!(!accept_mouse_seq(&mut last, 7, 1));
        assert!(accept_mouse_seq(&mut last, 8, 1));
    }
}
