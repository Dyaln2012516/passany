// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explicit {
    pub from: String,
    pub edge: Edge,
    pub to: String,
}

pub fn normalize(pos: f32, extent: f32) -> f32 {
    if extent <= f32::EPSILON {
        0.0
    } else {
        (pos / extent).clamp(0.0, 1.0)
    }
}

pub fn denormalize(t: f32, extent: f32) -> f32 {
    t.clamp(0.0, 1.0) * extent
}

/// How far inside the entered edge a crossing lands, so a 1px wiggle does not
/// immediately trip the opposite border.
pub const EDGE_INSET: f32 = 20.0;

fn edge_inset(extent: f32) -> f32 {
    let room = ((extent - 1.0).max(0.0)) * 0.5;
    EDGE_INSET.min(room)
}

/// Map a point that is leaving `edge` of a screen onto the destination screen.
/// `nx`/`ny` are normalized to 0.0–1.0. `x`/`y` are pixels on the destination,
/// inset by [`EDGE_INSET`] from the edge that was entered.
pub fn map_edge(
    edge: Edge,
    x: f32,
    y: f32,
    from_w: f32,
    from_h: f32,
    to_w: f32,
    to_h: f32,
) -> (f32, f32, f32, f32) {
    match edge {
        Edge::Right | Edge::Left => {
            let ny = normalize(y, from_h);
            let py = denormalize(ny, to_h);
            let px = if edge == Edge::Right {
                edge_inset(to_w)
            } else {
                (to_w - 1.0 - edge_inset(to_w)).max(0.0)
            };
            (normalize(px, to_w), ny, px, py)
        }
        Edge::Top | Edge::Bottom => {
            let nx = normalize(x, from_w);
            let px = denormalize(nx, to_w);
            let py = if edge == Edge::Bottom {
                edge_inset(to_h)
            } else {
                (to_h - 1.0 - edge_inset(to_h)).max(0.0)
            };
            (nx, normalize(py, to_h), px, py)
        }
    }
}

/// Next online device in clockwise order. `reverse` walks the other way.
/// Offline entries are skipped. Returns None when no other device is online.
pub fn next_clockwise(online: &[bool], idx: usize, reverse: bool) -> Option<usize> {
    let n = online.len();
    if n == 0 || idx >= n {
        return None;
    }
    for step in 1..n {
        let j = if reverse {
            (idx + n - step) % n
        } else {
            (idx + step) % n
        };
        if online[j] {
            return Some(j);
        }
    }
    None
}

pub fn neighbor<'a>(
    names: &'a [String],
    online: &[bool],
    from: &str,
    edge: Edge,
    reverse: bool,
    explicit: &[Explicit],
    blocks: &[Block],
) -> Option<&'a str> {
    let is_online = |name: &str| {
        names
            .iter()
            .position(|n| n == name)
            .is_some_and(|i| online.get(i).copied().unwrap_or(false))
    };
    if let Some(link) = explicit.iter().find(|e| e.from == from && e.edge == edge) {
        let idx = names.iter().position(|n| n == &link.to)?;
        return is_online(&link.to).then_some(names[idx].as_str());
    }
    // A user arrangement replaces the ring: the nearest overlapping block on that side.
    if !blocks.is_empty() {
        let to = layout_neighbor(blocks, from, edge, &is_online)?;
        return names.iter().find(|n| *n == to).map(String::as_str);
    }
    let clockwise = match edge {
        Edge::Right => !reverse,
        Edge::Left => reverse,
        Edge::Top | Edge::Bottom => return None,
    };
    let idx = names.iter().position(|n| n == from)?;
    let j = next_clockwise(online, idx, !clockwise)?;
    Some(names[j].as_str())
}

#[derive(Clone, Debug)]
pub struct ArrangeScreen {
    pub index: u8,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub name: String,
    /// Display name chosen by the user. When set, it replaces `name` on the tile.
    pub alias: String,
    pub dpi: f32,
}

#[derive(Clone, Debug)]
pub struct ArrangeDevice {
    pub device: usize,
    pub name: String,
    /// 0 macOS, 1 Windows, 2 Linux.
    pub os: u8,
    pub screens: Vec<ArrangeScreen>,
}

#[derive(Clone, Debug)]
pub struct PlacedScreen {
    pub device: usize,
    pub screen: u8,
    pub label: String,
    /// `1920×1080 · 96 DPI`, empty when the row is only used for geometry.
    pub detail: String,
    /// Single-line name for the rename field: the alias, or the raw screen name.
    pub edit: String,
    /// 0 macOS, 1 Windows, 2 Linux.
    pub os: u8,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Unscaled row: tile `x`/`y`/`w`/`h` are in screen pixels (plus the gap
/// between devices). `width` and `height` are the row's bounding box.
#[derive(Clone, Debug)]
pub struct RowLayout {
    pub tiles: Vec<PlacedScreen>,
    pub width: f32,
    pub height: f32,
}

/// Place each device's screens in a row without scaling. Aspect ratios are
/// the real screen sizes. Offline devices are omitted by the caller.
pub fn layout_row(devices: &[ArrangeDevice]) -> RowLayout {
    const GAP: f32 = 48.0;
    let mut cursor = 0.0f32;
    let mut max_h = 1.0f32;
    let mut raw = Vec::new();
    for dev in devices {
        if dev.screens.is_empty() {
            continue;
        }
        let min_x = dev.screens.iter().map(|s| s.x).min().unwrap_or(0);
        let min_y = dev.screens.iter().map(|s| s.y).min().unwrap_or(0);
        let max_x = dev
            .screens
            .iter()
            .map(|s| s.x + s.width.max(1) as i32)
            .max()
            .unwrap_or(1);
        let max_y = dev
            .screens
            .iter()
            .map(|s| s.y + s.height.max(1) as i32)
            .max()
            .unwrap_or(1);
        max_h = max_h.max((max_y - min_y).max(1) as f32);
        for screen in &dev.screens {
            let w = screen.width.max(1) as f32;
            let h = screen.height.max(1) as f32;
            let (label, edit) = if !screen.alias.is_empty() {
                (screen.alias.clone(), screen.alias.clone())
            } else if screen.name.is_empty() {
                (dev.name.clone(), String::new())
            } else {
                (screen.name.clone(), screen.name.clone())
            };
            raw.push((
                dev.device,
                screen.index,
                label,
                edit,
                dev.os,
                cursor + (screen.x - min_x) as f32,
                (screen.y - min_y) as f32,
                w,
                h,
            ));
        }
        cursor += (max_x - min_x).max(1) as f32 + GAP;
    }
    if raw.is_empty() {
        return RowLayout {
            tiles: Vec::new(),
            width: 1.0,
            height: 1.0,
        };
    }
    let total_w = (cursor - GAP).max(1.0);
    RowLayout {
        width: total_w,
        height: max_h.max(1.0),
        tiles: raw
            .into_iter()
            .map(
                |(device, screen, label, edit, os, x, y, w, h)| PlacedScreen {
                    device,
                    screen,
                    label,
                    detail: String::new(),
                    edit,
                    os,
                    x,
                    y,
                    w,
                    h,
                },
            )
            .collect(),
    }
}

/// Lay screens out like the OS display pane: each device keeps its own
/// screen geometry, devices sit in a row, and the whole row is scaled into
/// the canvas. Offline devices are omitted by the caller.
pub fn arrange(devices: &[ArrangeDevice], canvas_w: f32, canvas_h: f32) -> Vec<PlacedScreen> {
    let row = layout_row(devices);
    if row.tiles.is_empty() {
        return Vec::new();
    }
    let total_w = row.width.max(1.0);
    let max_h = row.height.max(1.0);
    let margin = 8.0;
    let avail_w = (canvas_w - margin * 2.0).max(1.0);
    let avail_h = (canvas_h - margin * 2.0).max(1.0);
    let scale = (avail_w / total_w).min(avail_h / max_h).max(0.0);
    let mut placed: Vec<PlacedScreen> = row
        .tiles
        .into_iter()
        .map(|tile| PlacedScreen {
            x: tile.x * scale,
            y: tile.y * scale,
            w: (tile.w * scale).max(24.0),
            h: (tile.h * scale).max(18.0),
            ..tile
        })
        .collect();
    let min_x = placed.iter().map(|p| p.x).fold(f32::MAX, f32::min);
    let max_x = placed.iter().map(|p| p.x + p.w).fold(0.0, f32::max);
    let min_y = placed.iter().map(|p| p.y).fold(f32::MAX, f32::min);
    let max_y = placed.iter().map(|p| p.y + p.h).fold(0.0, f32::max);
    let x_off = (canvas_w - (max_x - min_x)) / 2.0 - min_x;
    let y_off = (canvas_h - (max_y - min_y)) / 2.0 - min_y;
    for tile in &mut placed {
        tile.x += x_off;
        tile.y += y_off;
    }
    placed
}

pub const CARD_W: f32 = 160.0;
pub const CARD_H: f32 = 100.0;
/// Space between cards of one device, and between snapped devices.
pub const CARD_GAP: f32 = 12.0;

/// One device on the arrangement canvas, in card units (unscaled).
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Width of a device's block: its screens side by side.
pub fn block_w(screens: usize) -> f32 {
    let n = screens.max(1) as f32;
    n * CARD_W + (n - 1.0) * CARD_GAP
}

/// Blocks for `(name, screen count)` in order. Saved positions win; the rest
/// follow in a row to the right, which is also the default layout.
pub fn blocks(devices: &[(String, usize)], saved: &[(String, f32, f32)]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    for (name, n) in devices {
        if let Some((_, x, y)) = saved.iter().find(|(s, _, _)| s == name) {
            out.push(Block {
                name: name.clone(),
                x: *x,
                y: *y,
                w: block_w(*n),
                h: CARD_H,
            });
        }
    }
    for (name, n) in devices {
        if out.iter().any(|b| &b.name == name) {
            continue;
        }
        let x = out.iter().map(|b| b.x + b.w + CARD_GAP).fold(0.0, f32::max);
        let y = out.first().map_or(0.0, |b| b.y);
        out.push(Block {
            name: name.clone(),
            x,
            y,
            w: block_w(*n),
            h: CARD_H,
        });
    }
    out
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    a1.min(b1) - a0.max(b0)
}

/// The nearest online block on `edge` of `from` that overlaps it across that edge.
pub fn layout_neighbor<'a>(
    blocks: &'a [Block],
    from: &str,
    edge: Edge,
    online: &dyn Fn(&str) -> bool,
) -> Option<&'a str> {
    let a = blocks.iter().find(|b| b.name == from)?;
    const EPS: f32 = 1.0;
    blocks
        .iter()
        .filter(|b| b.name != a.name && online(&b.name))
        .filter_map(|b| {
            let (gap, ov) = match edge {
                Edge::Right => (b.x - (a.x + a.w), overlap(a.y, a.y + a.h, b.y, b.y + b.h)),
                Edge::Left => (a.x - (b.x + b.w), overlap(a.y, a.y + a.h, b.y, b.y + b.h)),
                Edge::Bottom => (b.y - (a.y + a.h), overlap(a.x, a.x + a.w, b.x, b.x + b.w)),
                Edge::Top => (a.y - (b.y + b.h), overlap(a.x, a.x + a.w, b.x, b.x + b.w)),
            };
            (gap > -EPS && ov > EPS).then_some((gap, -ov, b.name.as_str()))
        })
        .min_by(|p, q| p.partial_cmp(q).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, _, name)| name)
}

/// Drop `name` near (x, y) and snap it flush against the closest side of another
/// block, aligned with its edge or centre when close. Returns the new top-left.
pub fn snap(blocks: &[Block], name: &str, x: f32, y: f32) -> (f32, f32) {
    let Some(m) = blocks.iter().find(|b| b.name == name) else {
        return (x, y);
    };
    let others: Vec<&Block> = blocks.iter().filter(|b| b.name != name).collect();
    if others.is_empty() {
        return (0.0, 0.0);
    }
    const NEAR: f32 = 24.0;
    // Slide along the side, keep at least a quarter overlapping, snap to aligned spots.
    let along = |v: f32, o0: f32, olen: f32, mlen: f32| {
        let min_ov = 0.25 * olen.min(mlen);
        let v = v.clamp(o0 - mlen + min_ov, o0 + olen - min_ov);
        [o0, o0 + olen - mlen, o0 + (olen - mlen) / 2.0]
            .into_iter()
            .find(|t| (v - t).abs() < NEAR)
            .unwrap_or(v)
    };
    let mut best: Option<(f32, f32, f32)> = None;
    for o in &others {
        let ys = along(y, o.y, o.h, m.h);
        let xs = along(x, o.x, o.w, m.w);
        for (cx, cy) in [
            (o.x + o.w + CARD_GAP, ys),
            (o.x - CARD_GAP - m.w, ys),
            (xs, o.y - CARD_GAP - m.h),
            (xs, o.y + o.h + CARD_GAP),
        ] {
            let clash = others.iter().any(|b| {
                overlap(cx, cx + m.w, b.x, b.x + b.w) > 1.0
                    && overlap(cy, cy + m.h, b.y, b.y + b.h) > 1.0
            });
            let d = (cx - x).powi(2) + (cy - y).powi(2);
            if !clash && best.is_none_or(|(bd, _, _)| d < bd) {
                best = Some((d, cx, cy));
            }
        }
    }
    best.map_or((x, y), |(_, cx, cy)| (cx, cy))
}

/// Equal 16:10 cards per screen, each device a block placed by `saved` (or in a
/// row by default). Real pixel size stays in `detail`. Coordinates are shifted
/// so the bounding box starts at 0,0.
pub fn layout_cards(devices: &[ArrangeDevice], saved: &[(String, f32, f32)]) -> RowLayout {
    let list: Vec<(String, usize)> = devices
        .iter()
        .map(|d| (d.name.clone(), d.screens.len()))
        .collect();
    let placed = blocks(&list, saved);
    let mut tiles = Vec::new();
    for (dev, block) in devices.iter().zip(&placed) {
        for (k, screen) in dev.screens.iter().enumerate() {
            let (label, edit) = if !screen.alias.is_empty() {
                (screen.alias.clone(), screen.alias.clone())
            } else if screen.name.is_empty() {
                (dev.name.clone(), String::new())
            } else {
                (screen.name.clone(), screen.name.clone())
            };
            tiles.push(PlacedScreen {
                device: dev.device,
                screen: screen.index,
                label,
                detail: resolution_line(screen.width, screen.height, screen.dpi),
                edit,
                os: dev.os,
                x: block.x + k as f32 * (CARD_W + CARD_GAP),
                y: block.y,
                w: CARD_W,
                h: CARD_H,
            });
        }
    }
    if tiles.is_empty() {
        return RowLayout {
            tiles,
            width: 1.0,
            height: 1.0,
        };
    }
    let x0 = tiles.iter().map(|t| t.x).fold(f32::MAX, f32::min);
    let y0 = tiles.iter().map(|t| t.y).fold(f32::MAX, f32::min);
    let x1 = tiles.iter().map(|t| t.x + t.w).fold(f32::MIN, f32::max);
    let y1 = tiles.iter().map(|t| t.y + t.h).fold(f32::MIN, f32::max);
    for t in &mut tiles {
        t.x -= x0;
        t.y -= y0;
    }
    RowLayout {
        tiles,
        width: x1 - x0,
        height: y1 - y0,
    }
}

/// Map a pixel on the virtual desktop into Win32's `0..=65535` absolute range.
pub fn absolute_desktop(
    x: f32,
    y: f32,
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
) -> (i32, i32) {
    fn axis(value: f32, origin: i32, span: i32) -> i32 {
        let span = span.max(2);
        let t = ((value - origin as f32) / (span - 1) as f32).clamp(0.0, 1.0);
        (t * 65535.0).round() as i32
    }
    (axis(x, origin_x, width), axis(y, origin_y, height))
}

pub fn resolution_line(width: u32, height: u32, dpi: f32) -> String {
    format!(
        "{}×{} · {} DPI",
        width.max(1),
        height.max(1),
        dpi.round() as u32
    )
}

/// Which border the point sits on: within 2px (the last two pixels) of it.
/// Whether the cursor is really leaving is the caller's call (outward motion).
pub fn outer_edge(x: f32, y: f32, w: f32, h: f32) -> Option<Edge> {
    if w <= 1.0 || h <= 1.0 {
        return None;
    }
    const BAND: f32 = 2.0;
    if x >= w - BAND {
        Some(Edge::Right)
    } else if x <= BAND - 1.0 {
        Some(Edge::Left)
    } else if y >= h - BAND {
        Some(Edge::Bottom)
    } else if y <= BAND - 1.0 {
        Some(Edge::Top)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_resolution_edge_uses_normalized_position() {
        let (nx, ny, x, y) = map_edge(Edge::Right, 0.0, 250.0, 800.0, 1000.0, 2000.0, 2000.0);
        assert!((nx - EDGE_INSET / 2000.0).abs() < 1e-5, "nx={nx}");
        assert!((ny - 0.25).abs() < 1e-5, "ny={ny}");
        assert!((x - EDGE_INSET).abs() < 1e-3, "x={x}");
        assert!((y - 500.0).abs() < 1e-3, "y={y}");

        let (_, _, x, _) = map_edge(Edge::Left, 0.0, 0.0, 800.0, 1000.0, 2000.0, 2000.0);
        assert!((x - (2000.0 - 1.0 - EDGE_INSET)).abs() < 1e-3, "x={x}");

        let (_, _, x, y) = map_edge(Edge::Bottom, 100.0, 0.0, 200.0, 100.0, 50.0, 80.0);
        assert!((x - 25.0).abs() < 1e-3);
        assert!((y - EDGE_INSET).abs() < 1e-3, "y={y}");
    }

    #[test]
    fn clockwise_ring_skips_offline_and_can_reverse() {
        let online = [true, false, true, true];
        assert_eq!(next_clockwise(&online, 0, false), Some(2));
        assert_eq!(next_clockwise(&online, 2, false), Some(3));
        assert_eq!(next_clockwise(&online, 3, false), Some(0));
        assert_eq!(next_clockwise(&online, 0, true), Some(3));
        assert_eq!(next_clockwise(&[true, false, false], 0, false), None);

        let names: Vec<String> = ["a", "b", "c", "d"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(
            neighbor(&names, &online, "a", Edge::Right, false, &[], &[]),
            Some("c")
        );
        assert_eq!(
            neighbor(&names, &online, "a", Edge::Left, false, &[], &[]),
            Some("d")
        );
        assert_eq!(
            neighbor(&names, &online, "a", Edge::Right, true, &[], &[]),
            Some("d")
        );
        assert_eq!(
            neighbor(&names, &online, "a", Edge::Top, false, &[], &[]),
            None
        );

        let explicit = [Explicit {
            from: "a".into(),
            edge: Edge::Top,
            to: "d".into(),
        }];
        assert_eq!(
            neighbor(&names, &online, "a", Edge::Top, false, &explicit, &[]),
            Some("d")
        );
        let offline_top = [Explicit {
            from: "a".into(),
            edge: Edge::Top,
            to: "b".into(),
        }];
        assert_eq!(
            neighbor(&names, &online, "a", Edge::Top, false, &offline_top, &[]),
            None
        );
    }

    #[test]
    fn six_screens_are_drawn_to_scale_without_stacking() {
        let mut screens = Vec::new();
        for i in 0..6u8 {
            screens.push(ArrangeScreen {
                index: i,
                x: i as i32 * 1920,
                y: 0,
                width: 1920,
                height: 1080,
                name: format!("s{i}"),
                alias: String::new(),
                dpi: 96.0,
            });
        }
        let placed = arrange(
            &[ArrangeDevice {
                device: 3,
                name: "desk".into(),
                os: 2,
                screens,
            }],
            560.0,
            220.0,
        );
        assert_eq!(placed.len(), 6);
        assert!(placed
            .iter()
            .all(|p| p.device == 3 && p.w >= 24.0 && p.h >= 18.0));
        for pair in placed.windows(2) {
            assert!(
                pair[1].x >= pair[0].x + 8.0,
                "screens should sit side by side"
            );
        }
        assert!(placed
            .iter()
            .all(|p| p.x + p.w <= 560.0 + 24.0 && p.y + p.h <= 220.0 + 18.0));
        let left = placed[0].x;
        let last = placed.last().unwrap();
        let right = 560.0 - (last.x + last.w);
        assert!(
            (left - right).abs() < 2.0,
            "row should be centered, left {left} right {right}"
        );
    }

    #[test]
    fn short_row_is_centered_on_the_canvas() {
        let placed = arrange(
            &[ArrangeDevice {
                device: 0,
                name: "desk".into(),
                os: 2,
                screens: vec![ArrangeScreen {
                    index: 0,
                    x: 0,
                    y: 0,
                    width: 1000,
                    height: 1000,
                    name: "s".into(),
                    alias: String::new(),
                    dpi: 96.0,
                }],
            }],
            560.0,
            220.0,
        );
        let tile = &placed[0];
        let right = 560.0 - (tile.x + tile.w);
        assert!(
            (tile.x - right).abs() < 1.5,
            "left {} right {right}",
            tile.x
        );
    }

    #[test]
    fn custom_alias_replaces_the_raw_screen_label() {
        let raw = one_screen("DESKTOP-V5N9FSI", "monitor-0", "");
        assert_eq!(raw.label, "monitor-0");
        assert_eq!(raw.edit, "monitor-0");

        let named = one_screen("DESKTOP-V5N9FSI", "monitor-0", "Office");
        assert_eq!(named.label, "Office");
        assert_eq!(named.edit, "Office");
        assert!(!named.label.contains("monitor-0"));
    }

    #[test]
    fn unscaled_row_keeps_each_screen_aspect() {
        let row = layout_row(&[ArrangeDevice {
            device: 0,
            name: "desk".into(),
            os: 2,
            screens: vec![
                ArrangeScreen {
                    index: 0,
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                    name: "wide".into(),
                    alias: String::new(),
                    dpi: 96.0,
                },
                ArrangeScreen {
                    index: 1,
                    x: 1920,
                    y: 0,
                    width: 1200,
                    height: 1920,
                    name: "tall".into(),
                    alias: String::new(),
                    dpi: 110.0,
                },
            ],
        }]);
        assert_eq!(row.tiles.len(), 2);
        let wide = &row.tiles[0];
        let tall = &row.tiles[1];
        assert!((wide.w / wide.h - 1920.0 / 1080.0).abs() < 1e-4);
        assert!((tall.w / tall.h - 1200.0 / 1920.0).abs() < 1e-4);
        assert!(tall.x >= wide.x + wide.w - 1.0);
        assert!((row.width - (tall.x + tall.w)).abs() < 1.0);
        assert!((row.height - tall.h).abs() < 1.0);
    }

    #[test]
    fn cards_are_equal_and_show_resolution() {
        let row = layout_cards(
            &[
                ArrangeDevice {
                    device: 0,
                    name: "mac".into(),
                    os: 0,
                    screens: vec![ArrangeScreen {
                        index: 0,
                        x: 0,
                        y: 0,
                        width: 1512,
                        height: 982,
                        name: "mbp".into(),
                        alias: String::new(),
                        dpi: 144.0,
                    }],
                },
                ArrangeDevice {
                    device: 1,
                    name: "DESKTOP-V5N9FSI".into(),
                    os: 1,
                    screens: vec![ArrangeScreen {
                        index: 0,
                        x: 0,
                        y: 0,
                        width: 1920,
                        height: 1080,
                        name: "monitor-0".into(),
                        alias: "Office".into(),
                        dpi: 96.4,
                    }],
                },
            ],
            &[],
        );
        assert_eq!(row.tiles.len(), 2);
        assert!((row.tiles[0].w - row.tiles[1].w).abs() < 0.1);
        assert!((row.tiles[0].h - row.tiles[1].h).abs() < 0.1);
        assert!((row.tiles[0].w / row.tiles[0].h - 1.6).abs() < 0.01);
        assert!(row.tiles[1].x > row.tiles[0].x);
        assert_eq!(row.tiles[0].detail, "1512×982 · 144 DPI");
        assert_eq!(row.tiles[1].label, "Office");
        assert_eq!(row.tiles[1].detail, "1920×1080 · 96 DPI");
        assert_eq!(row.tiles[0].os, 0);
        assert_eq!(row.tiles[1].os, 1);
    }

    #[test]
    fn absolute_desktop_covers_one_and_two_monitors() {
        assert_eq!(absolute_desktop(0.0, 0.0, 0, 0, 1920, 1080), (0, 0));
        assert_eq!(
            absolute_desktop(1919.0, 1079.0, 0, 0, 1920, 1080),
            (65535, 65535)
        );
        let (mid_x, mid_y) = absolute_desktop(960.0, 540.0, 0, 0, 1920, 1080);
        assert!((mid_x - 32768).abs() < 40, "{mid_x}");
        assert!((mid_y - 32768).abs() < 80, "{mid_y}");

        assert_eq!(absolute_desktop(-1920.0, 0.0, -1920, 0, 3840, 1080).0, 0);
        assert_eq!(
            absolute_desktop(1919.0, 1079.0, -1920, 0, 3840, 1080),
            (65535, 65535)
        );
        let (seam, _) = absolute_desktop(0.0, 100.0, -1920, 0, 3840, 1080);
        assert!((seam - 32768).abs() < 40, "{seam}");
    }

    fn one_screen(device: &str, name: &str, alias: &str) -> PlacedScreen {
        arrange(
            &[ArrangeDevice {
                device: 0,
                name: device.into(),
                os: 1,
                screens: vec![ArrangeScreen {
                    index: 0,
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                    name: name.into(),
                    alias: alias.into(),
                    dpi: 96.0,
                }],
            }],
            560.0,
            220.0,
        )
        .into_iter()
        .next()
        .unwrap()
    }

    fn plus() -> Vec<Block> {
        // Centre C with N, S, W, E around it, flush.
        let b = |n: &str, x: f32, y: f32| Block {
            name: n.into(),
            x,
            y,
            w: CARD_W,
            h: CARD_H,
        };
        let (dx, dy) = (CARD_W + CARD_GAP, CARD_H + CARD_GAP);
        vec![
            b("C", dx, dy),
            b("N", dx, 0.0),
            b("S", dx, 2.0 * dy),
            b("W", 0.0, dy),
            b("E", 2.0 * dx, dy),
        ]
    }

    #[test]
    fn five_machine_plus_maps_every_side() {
        let blocks = plus();
        let all = |_: &str| true;
        let n = |from: &str, e: Edge| layout_neighbor(&blocks, from, e, &all);
        assert_eq!(n("C", Edge::Top), Some("N"));
        assert_eq!(n("C", Edge::Bottom), Some("S"));
        assert_eq!(n("C", Edge::Left), Some("W"));
        assert_eq!(n("C", Edge::Right), Some("E"));
        assert_eq!(n("N", Edge::Bottom), Some("C"));
        assert_eq!(n("S", Edge::Top), Some("C"));
        assert_eq!(n("W", Edge::Right), Some("C"));
        assert_eq!(n("E", Edge::Left), Some("C"));
        // No wrap-around and no diagonal hops.
        assert_eq!(n("N", Edge::Top), None);
        assert_eq!(n("N", Edge::Left), None);
        assert_eq!(n("W", Edge::Left), None);
        assert_eq!(n("E", Edge::Bottom), None);
        // Offline neighbours are skipped.
        let no_c = |name: &str| name != "C";
        assert_eq!(
            layout_neighbor(&blocks, "N", Edge::Bottom, &no_c),
            Some("S")
        );
    }

    #[test]
    fn layout_beats_ring_and_explicit_beats_layout() {
        let names: Vec<String> = ["C", "N", "S", "W", "E"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let online = vec![true; 5];
        let blocks = plus();
        assert_eq!(
            neighbor(&names, &online, "C", Edge::Top, false, &[], &blocks),
            Some("N")
        );
        assert_eq!(
            neighbor(&names, &online, "C", Edge::Top, false, &[], &[]),
            None
        );
        assert_eq!(
            neighbor(&names, &online, "C", Edge::Right, false, &[], &[]),
            Some("N")
        );
        let ex = [Explicit {
            from: "C".into(),
            edge: Edge::Top,
            to: "E".into(),
        }];
        assert_eq!(
            neighbor(&names, &online, "C", Edge::Top, false, &ex, &blocks),
            Some("E")
        );
    }

    #[test]
    fn default_row_and_snapping_flush() {
        let list = vec![("a".to_string(), 1), ("b".to_string(), 2)];
        let row = blocks(&list, &[]);
        assert_eq!(row[1].x, CARD_W + CARD_GAP);
        assert_eq!(row[1].w, block_w(2));
        let all = |_: &str| true;
        assert_eq!(layout_neighbor(&row, "a", Edge::Right, &all), Some("b"));
        // Drop b roughly under a: it snaps flush below, left-aligned.
        let (x, y) = snap(&row, "b", 10.0, 130.0);
        assert_eq!((x, y), (0.0, CARD_H + CARD_GAP));
        let moved = vec![
            row[0].clone(),
            Block {
                x,
                y,
                ..row[1].clone()
            },
        ];
        assert_eq!(layout_neighbor(&moved, "a", Edge::Bottom, &all), Some("b"));
        assert_eq!(layout_neighbor(&moved, "b", Edge::Top, &all), Some("a"));
        // Dropped above and to the left: snaps flush on top.
        let (x, y) = snap(&row, "b", -30.0, -140.0);
        assert_eq!(y, -(CARD_H + CARD_GAP));
        assert!(x <= 0.0 && x + block_w(2) > 0.0);
    }
}
