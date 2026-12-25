// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Per-event pointer motion worked out from cursor positions.
//!
//! Both platforms used to guess motion from fields that also carry our own
//! cursor jumps: macOS's event delta is "this location minus the previous
//! hardware location", so every warp or posted move reappears in the next
//! delta, and Windows' "pt minus park" is wrong for samples made before the
//! park warp landed. These helpers take motion from where the cursor really
//! was before the sample instead. They are pure so the logged real-hardware
//! sequences can be replayed in tests on any host.

/// Below this the location is treated as not having moved (sub-pixel noise).
pub const FROZEN_PX: f64 = 0.25;

/// macOS: follows the cursor so each hardware sample yields its own motion.
///
/// Call [Track::relocated] whenever we move the cursor ourselves (warp, or a
/// posted event at a new position), and [Track::sample] for every hardware
/// move with its location and raw event delta.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Track {
    /// Location of the previous hardware sample.
    prev: Option<(f64, f64)>,
    /// Motion we reported for it (for continuity when a warp is ambiguous).
    last: (f64, f64),
    /// Where we last moved the cursor, until a sample shows it landed.
    moved_to: Option<(f64, f64)>,
}

impl Default for Track {
    fn default() -> Self {
        Self::new()
    }
}

fn sub(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 - b.0, a.1 - b.1)
}

fn norm(v: (f64, f64)) -> f64 {
    (v.0 * v.0 + v.1 * v.1).sqrt()
}

impl Track {
    pub const fn new() -> Self {
        Self {
            prev: None,
            last: (0.0, 0.0),
            moved_to: None,
        }
    }

    /// We moved the cursor to to (warp or posted move).
    pub fn relocated(&mut self, to: (f64, f64)) {
        self.moved_to = Some(to);
    }

    /// Motion of one hardware sample at loc whose event delta is raw.
    pub fn sample(&mut self, loc: (f64, f64), raw: (f64, f64)) -> (f64, f64) {
        let prev = self.prev.replace(loc);
        let mut jump = None;
        let base = match (self.moved_to, prev) {
            (Some(t), Some(p)) => {
                // A sample made before our move landed is relative to p; one
                // made after it is relative to t. Location alone cannot tell
                // (steady motion lands near both), so pick the reading that
                // continues the previous motion. Our moves are kept large
                // (park, edge, repin only after a long drift), so the two
                // readings differ by the whole jump.
                let via_t = sub(loc, t);
                let via_p = sub(loc, p);
                if norm(sub(via_t, self.last)) <= norm(sub(via_p, self.last)) {
                    self.moved_to = None;
                    jump = Some(sub(t, p));
                    Some(t)
                } else {
                    Some(p)
                }
            }
            (Some(t), None) => {
                self.moved_to = None;
                Some(t)
            }
            (None, p) => p,
        };
        let motion = match base {
            None => raw,
            Some(base) => {
                let m = sub(loc, base);
                if m.0.abs() > FROZEN_PX || m.1.abs() > FROZEN_PX {
                    m
                } else {
                    // The location did not move: the cursor really is
                    // dissociated, or clamped at a screen edge. The event delta
                    // is the only motion; drop a jump it still carries.
                    frozen_motion(raw, jump)
                }
            }
        };
        self.last = motion;
        motion
    }
}

fn frozen_motion(raw: (f64, f64), jump: Option<(f64, f64)>) -> (f64, f64) {
    let Some(j) = jump else {
        return raw;
    };
    let size = norm(j);
    if size < 1.0 {
        return raw;
    }
    let rest = sub(raw, j);
    if norm(rest) <= (size * 0.4).max(4.0) {
        rest
    } else {
        raw
    }
}

/// Windows: one sample in the captured range is bigger than any real report
/// (1000Hz mouse, accelerated) — it can only be a stale pre-park sample.
pub const STALE_PX: i32 = 250;

/// Windows, captured: motion of a low-level hook sample. pt is where this
/// report would put the cursor; cursor is GetCursorPos inside the hook, i.e.
/// where it still is, because the hook swallows every captured move. That
/// holds before and after the park warp, so stale edge samples read as their
/// real 1px motion instead of edge-minus-park (≈ -1280). A sample that raced
/// the warp itself (pt from the edge, cursor already at park) is dropped.
pub fn captured_delta(pt: (i32, i32), cursor: (i32, i32)) -> (f32, f32) {
    let d = (pt.0 - cursor.0, pt.1 - cursor.1);
    if d.0.abs() > STALE_PX || d.1.abs() > STALE_PX {
        return (0.0, 0.0);
    }
    (d.0 as f32, d.1 as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 0.11 && (a.1 - b.1).abs() < 0.11
    }

    /// Mac park point on the 1728x1117 screen.
    const PARK: (f64, f64) = (864.0, 558.5);

    #[test]
    fn crossing_park_warp_is_not_motion() {
        // Recorded on a Mac: last local sample at the right edge, park warp,
        // then the first hardware sample read d=-785,271.
        let mut t = Track::new();
        t.sample((1656.0, 286.0), (72.0, -13.0));
        assert!(close(
            t.sample((1728.0, 273.0), (72.0, -13.0)),
            (72.0, -13.0)
        ));
        t.relocated(PARK);
        let m = t.sample((942.4, 544.6), (-785.0, 271.0));
        assert!(close(m, (78.4, -13.9)), "{m:?}");
    }

    #[test]
    fn recorded_drift_and_repark_run_stays_one_direction() {
        // Recorded on a Mac: the cursor was not dissociated, every sample
        // drifted from park and was warped back (a repin on any drift), so
        // raw deltas alternated -45,+33,-29,+13,-19,+7,-13 and a delta-based
        // reading sent sign-flipped motion to Windows. Position-based motion
        // of the same samples is one rightward, slowing flick.
        let locs = [
            (946.1, 544.3),
            (946.1, 548.2),
            (942.4, 548.4),
            (942.4, 550.4),
            (897.4, 555.4),
            (931.9, 552.6),
            (925.3, 554.6),
            (919.0, 554.8),
            (910.3, 558.0),
            (881.2, 557.0),
            (895.1, 558.0),
            (875.1, 558.0),
            (883.0, 558.0),
            (869.3, 558.0),
            (873.8, 558.0),
            (871.4, 558.0),
            (870.3, 558.0),
            (864.3, 558.0),
        ];
        let raw = [
            (3.0, 0.0),
            (0.0, 4.0),
            (-3.0, 0.0),
            (0.0, 2.0),
            (-45.0, 5.0),
            (33.0, -2.0),
            (-5.0, 1.0),
            (-6.0, 0.0),
            (-9.0, 3.0),
            (-29.0, 0.0),
            (13.0, 0.0),
            (-19.0, 0.0),
            (7.0, 0.0),
            (-13.0, 0.0),
            (3.0, 0.0),
            (-1.0, 0.0),
            (-1.0, 0.0),
            (-6.0, 0.0),
        ];
        let mut t = Track::new();
        t.sample((1728.0, 273.0), (72.0, -13.0));
        t.relocated(PARK);
        let mut x = t.sample((942.4, 544.6), (-785.0, 271.0)).0;
        let mut prev = (942.4, 544.6);
        for (loc, d) in locs.iter().zip(raw.iter()) {
            // A repin on any drift over 1px warped back to park before the next sample.
            if (prev.0 - PARK.0).abs() > 1.0 {
                t.relocated(PARK);
            }
            let m = t.sample(*loc, *d);
            assert!(m.0 >= 0.0, "sample at {loc:?} went left: {m:?}");
            x += m.0;
            prev = *loc;
        }
        assert!(x > 600.0, "flick total {x}");
    }

    #[test]
    fn in_flight_sample_before_warp_lands_is_relative_to_old_spot() {
        let mut t = Track::new();
        t.sample((1000.0, 500.0), (0.0, 0.0));
        t.sample((1010.0, 500.0), (10.0, 0.0));
        t.relocated(PARK); // repin after a long drift
                           // Made before the warp landed: still relative to 1010.
        assert!(close(t.sample((1020.0, 500.0), (10.0, 0.0)), (10.0, 0.0)));
        // Now the warp: relative to park.
        assert!(close(t.sample((874.0, 558.5), (-146.0, 58.5)), (10.0, 0.0)));
        assert!(close(t.sample((884.0, 558.5), (10.0, 0.0)), (10.0, 0.0)));
    }

    #[test]
    fn reversal_at_a_repin_keeps_its_sign() {
        let mut t = Track::new();
        t.sample((1064.0, 558.5), (0.0, 0.0));
        t.sample((1114.0, 558.5), (50.0, 0.0));
        t.relocated(PARK);
        // The user reversed: 50px left of park.
        assert!(close(t.sample((814.0, 558.5), (-300.0, 0.0)), (-50.0, 0.0)));
    }

    #[test]
    fn dissociated_cursor_uses_delta_and_strips_the_jump_once() {
        let mut t = Track::new();
        t.sample((1727.0, 300.0), (6.0, 0.0));
        t.relocated(PARK);
        // Frozen at park: delta carries the jump plus 5px.
        let m = t.sample(PARK, (-858.0, 258.0));
        assert!(close(m, (5.0, -0.5)), "{m:?}");
        assert!(close(t.sample(PARK, (4.0, 1.0)), (4.0, 1.0)));
        assert!(close(t.sample(PARK, (0.0, 0.0)), (0.0, 0.0)));
    }

    #[test]
    fn edge_clamp_still_reports_outward_push() {
        let mut t = Track::new();
        t.sample((1726.0, 300.0), (3.0, 0.0));
        t.sample((1727.0, 300.0), (1.0, 0.0));
        assert!(close(t.sample((1727.0, 300.0), (6.0, 0.0)), (6.0, 0.0)));
    }

    #[test]
    fn posted_moves_are_not_hardware_motion() {
        // A peer drove the Mac cursor to 300,400; the next real Mac sample
        // can read a delta such as d=+1716,+212. It is 4px of motion.
        let mut t = Track::new();
        t.sample((1.0, 188.0), (0.0, 0.0));
        for x in [200.0, 250.0, 300.0] {
            t.relocated((x, 400.0));
        }
        assert!(close(t.sample((304.0, 400.0), (303.0, 212.0)), (4.0, 0.0)));
    }

    #[test]
    fn sub_pixel_trackpad_motion_is_kept() {
        let mut t = Track::new();
        t.sample((500.0, 500.0), (0.0, 0.0));
        let m = t.sample((500.4, 500.3), (0.0, 0.0));
        assert!(close(m, (0.4, 0.3)), "{m:?}");
    }

    #[test]
    fn stale_edge_samples_read_as_their_real_motion() {
        // Windows hook, recorded: after crossing to the Mac, 19 samples still came from the left edge (cursor at 0,802) before
        // SetCursorPos(1280,720) landed. pt - park read each as -1281,+82 and
        // flung the Mac cursor from 1707 to 0 in 6ms.
        let pts = [
            -1, 0, -1, 0, -1, -1, -1, -1, 0, -1, 0, -1, -1, 0, -1, 0, -1, 0, -1,
        ];
        let mut old = 0.0f32;
        let mut new = 0.0f32;
        for x in pts {
            old += (x - 1280) as f32;
            new += captured_delta((x, 802), (0, 802)).0;
        }
        assert!(old < -24000.0);
        assert!((-19.0..=0.0).contains(&new), "{new}");
        // Then parked: 1279/1280/1281 around park is ±1.
        assert_eq!(captured_delta((1279, 720), (1280, 720)), (-1.0, 0.0));
        assert_eq!(captured_delta((1283, 721), (1280, 720)), (3.0, 1.0));
    }

    #[test]
    fn sample_racing_the_park_warp_is_dropped() {
        // pt made at the edge, read after the cursor already sat at park.
        assert_eq!(captured_delta((0, 802), (1280, 720)), (0.0, 0.0));
        // A genuinely fast report is kept.
        assert_eq!(captured_delta((1480, 720), (1280, 720)), (200.0, 0.0));
    }
}
