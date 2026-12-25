// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! File transfers in flight, for the tray dot and the task list.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use passany_core::Offer;

struct Task {
    id: u64,
    name: String,
    peer: String,
    outgoing: bool,
    total: u64,
    done: Arc<AtomicU64>,
}

#[derive(Default)]
struct State {
    tasks: Vec<Task>,
    /// Offers we received, keyed by id, until their bytes start arriving.
    expected: HashMap<u64, (String, String, u64)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(State::default))
}

/// "a.txt", or "a.txt +2" for several top-level items.
pub fn label<'a>(rels: impl Iterator<Item = &'a str>) -> String {
    let mut tops: Vec<&str> = Vec::new();
    for rel in rels {
        let top = rel.split(['/', '\\']).next().unwrap_or(rel);
        if !tops.contains(&top) {
            tops.push(top);
        }
    }
    match tops.len() {
        0 => String::new(),
        1 => tops[0].to_string(),
        n => format!("{} +{}", tops[0], n - 1),
    }
}

pub fn expect(offer: &Offer, peer: &str) {
    let total = offer
        .entries
        .iter()
        .filter(|e| !e.dir)
        .map(|e| e.size)
        .sum();
    let name = label(offer.entries.iter().map(|e| e.rel.as_str()));
    with(|s| {
        // Clipboard offers that are never pasted would pile up otherwise.
        if s.expected.len() > 16 {
            s.expected.clear();
        }
        s.expected.insert(offer.id, (name, peer.to_string(), total));
    });
}

pub fn start(id: u64, name: String, peer: String, outgoing: bool, total: u64) -> Arc<AtomicU64> {
    let done = Arc::new(AtomicU64::new(0));
    with(|s| {
        s.tasks.retain(|t| !(t.id == id && t.outgoing == outgoing));
        s.tasks.push(Task {
            id,
            name,
            peer,
            outgoing,
            total,
            done: done.clone(),
        });
    });
    done
}

pub fn begin_incoming(id: u64) -> Arc<AtomicU64> {
    let (name, peer, total) = with(|s| s.expected.remove(&id)).unwrap_or_default();
    start(id, name, peer, false, total)
}

pub fn finish(id: u64, outgoing: bool) {
    with(|s| s.tasks.retain(|t| !(t.id == id && t.outgoing == outgoing)));
}

/// One line per task: "↑ name → peer  42%".
pub fn lines() -> Vec<String> {
    with(|s| {
        s.tasks
            .iter()
            .map(|t| {
                let done = t.done.load(Ordering::Relaxed);
                let pct = done
                    .saturating_mul(100)
                    .checked_div(t.total)
                    .unwrap_or(0)
                    .min(100);
                let (arrow, dir) = if t.outgoing {
                    ("↑", "→")
                } else {
                    ("↓", "←")
                };
                format!("{arrow} {}  {dir} {}  {pct}%", t.name, t.peer)
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use passany_core::FileEntry;

    #[test]
    fn offer_to_task_line() {
        let offer = Offer {
            id: 7,
            entries: vec![
                FileEntry {
                    rel: "pics".into(),
                    size: 0,
                    dir: true,
                },
                FileEntry {
                    rel: "pics/a.png".into(),
                    size: 300,
                    dir: false,
                },
                FileEntry {
                    rel: "b.zip".into(),
                    size: 100,
                    dir: false,
                },
            ],
        };
        expect(&offer, "mac");
        let done = begin_incoming(7);
        done.store(100, Ordering::Relaxed);
        assert_eq!(lines(), vec!["↓ pics +1  ← mac  25%".to_string()]);
        finish(7, false);
        assert!(lines().is_empty());
    }
}
