// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

/// Which move event to post for the buttons held during that move.
/// Bit 0 left, bit 1 middle, bit 2 right, bit 3 X1/back, bit 4 X2/forward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragMotion {
    MouseMoved,
    LeftMouseDragged,
    RightMouseDragged,
    OtherMouseDragged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseStep {
    Down(u8),
    Move(DragMotion),
    Up(u8),
    /// Vertical or horizontal scroll in Windows WHEEL_DELTA units (120/notch).
    Scroll {
        delta: i64,
        horizontal: bool,
    },
}

pub fn drag_motion(buttons: u8) -> DragMotion {
    if buttons & 1 != 0 {
        DragMotion::LeftMouseDragged
    } else if buttons & 4 != 0 {
        DragMotion::RightMouseDragged
    } else if buttons & (2 | 8 | 16) != 0 {
        DragMotion::OtherMouseDragged
    } else {
        DragMotion::MouseMoved
    }
}

pub fn scroll_delta(wheel: i16) -> i64 {
    wheel as i64
}

/// Button downs, then the move to this point, then button ups, then scroll.
/// A button that is about to go up is still held for the move, so the final
/// point is a drag and the up follows it.
/// Fill `out` with steps; returns how many were written (at most 12).
/// Avoids a heap Vec on the remote-apply hot path when the caller reuses a buffer.
pub fn mouse_steps_fill(
    prev: u8,
    buttons: u8,
    wheel: i16,
    wheel_h: i16,
    out: &mut [MouseStep; 12],
) -> usize {
    let mut n = 0usize;
    let changed = prev ^ buttons;
    for bit in 0u8..5 {
        if changed & (1 << bit) != 0 && buttons & (1 << bit) != 0 {
            out[n] = MouseStep::Down(bit);
            n += 1;
        }
    }
    let held_for_move = if buttons == 0 { prev } else { buttons };
    out[n] = MouseStep::Move(drag_motion(held_for_move));
    n += 1;
    for bit in 0u8..5 {
        if changed & (1 << bit) != 0 && buttons & (1 << bit) == 0 {
            out[n] = MouseStep::Up(bit);
            n += 1;
        }
    }
    if wheel != 0 {
        out[n] = MouseStep::Scroll {
            delta: scroll_delta(wheel),
            horizontal: false,
        };
        n += 1;
    }
    if wheel_h != 0 {
        out[n] = MouseStep::Scroll {
            delta: scroll_delta(wheel_h),
            horizontal: true,
        };
        n += 1;
    }
    n
}

pub fn mouse_steps(prev: u8, buttons: u8, wheel: i16, wheel_h: i16) -> Vec<MouseStep> {
    let mut buf = [MouseStep::Move(DragMotion::MouseMoved); 12];
    let n = mouse_steps_fill(prev, buttons, wheel, wheel_h, &mut buf);
    buf[..n].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_event_follows_the_held_button() {
        assert_eq!(drag_motion(0), DragMotion::MouseMoved);
        assert_eq!(drag_motion(1), DragMotion::LeftMouseDragged);
        assert_eq!(drag_motion(4), DragMotion::RightMouseDragged);
        assert_eq!(drag_motion(2), DragMotion::OtherMouseDragged);
        assert_eq!(drag_motion(8), DragMotion::OtherMouseDragged);
        assert_eq!(drag_motion(16), DragMotion::OtherMouseDragged);
        // Left wins when it is held together with another button.
        assert_eq!(drag_motion(1 | 4), DragMotion::LeftMouseDragged);

        let press = mouse_steps(0, 1, 0, 0);
        assert_eq!(
            press,
            vec![
                MouseStep::Down(0),
                MouseStep::Move(DragMotion::LeftMouseDragged),
            ]
        );
        let drag = mouse_steps(1, 1, 0, 0);
        assert_eq!(drag, vec![MouseStep::Move(DragMotion::LeftMouseDragged)]);
        let release = mouse_steps(1, 0, 0, 0);
        assert_eq!(
            release,
            vec![
                MouseStep::Move(DragMotion::LeftMouseDragged),
                MouseStep::Up(0),
            ]
        );
        let idle = mouse_steps(0, 0, 0, 0);
        assert_eq!(idle, vec![MouseStep::Move(DragMotion::MouseMoved)]);

        let scroll = mouse_steps(0, 0, -240, 0);
        assert_eq!(
            scroll,
            vec![
                MouseStep::Move(DragMotion::MouseMoved),
                MouseStep::Scroll {
                    delta: -240,
                    horizontal: false
                },
            ]
        );
        let scroll_h = mouse_steps(0, 0, 0, 120);
        assert_eq!(
            scroll_h,
            vec![
                MouseStep::Move(DragMotion::MouseMoved),
                MouseStep::Scroll {
                    delta: 120,
                    horizontal: true
                },
            ]
        );
        let side = mouse_steps(0, 8, 0, 0);
        assert_eq!(
            side,
            vec![
                MouseStep::Down(3),
                MouseStep::Move(DragMotion::OtherMouseDragged),
            ]
        );
    }

    #[test]
    fn side_buttons_and_horizontal_wheel_steps() {
        let both = mouse_steps(0, 8 | 16, 0, 0);
        assert!(both.iter().any(|s| matches!(s, MouseStep::Down(3))));
        assert!(both.iter().any(|s| matches!(s, MouseStep::Down(4))));
        let h = mouse_steps(0, 0, 0, -120);
        assert_eq!(
            h.last(),
            Some(&MouseStep::Scroll {
                delta: -120,
                horizontal: true
            })
        );
    }

    #[test]
    fn mouse_steps_fill_matches_vec_and_throughput() {
        let mut buf = [MouseStep::Move(DragMotion::MouseMoved); 12];
        for prev in [0u8, 1, 8, 16] {
            for buttons in [0u8, 1, 8, 16, 8 | 16] {
                for (w, wh) in [(0i16, 0), (-120, 0), (0, 120), (240, -120)] {
                    let v = mouse_steps(prev, buttons, w, wh);
                    let n = mouse_steps_fill(prev, buttons, w, wh, &mut buf);
                    assert_eq!(&v[..], &buf[..n]);
                }
            }
        }
        for _ in 0..10_000 {
            let _ = mouse_steps_fill(1, 1, 0, 0, &mut buf);
        }
        let start = std::time::Instant::now();
        let iters = 2_000_000u32;
        for i in 0..iters {
            let _ = mouse_steps_fill((i & 1) as u8, 1, 0, ((i & 2) as i16) * 60, &mut buf);
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        eprintln!("BENCH mouse_steps_fill 2M: {ms:.3}ms");
        assert!(ms > 0.0);
    }
}
