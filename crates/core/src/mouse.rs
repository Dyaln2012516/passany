// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

/// Which move event to post for the buttons held during that move.
/// Bit 0 is the left button, bit 1 the middle button, bit 2 the right button.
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
    /// `kCGScrollWheelEventDeltaAxis1` units: wire unit is Windows WHEEL_DELTA (120/notch).
    Scroll {
        delta: i64,
    },
}

pub fn drag_motion(buttons: u8) -> DragMotion {
    if buttons & 1 != 0 {
        DragMotion::LeftMouseDragged
    } else if buttons & 4 != 0 {
        DragMotion::RightMouseDragged
    } else if buttons & 2 != 0 {
        DragMotion::OtherMouseDragged
    } else {
        DragMotion::MouseMoved
    }
}

pub fn scroll_delta(wheel: i16) -> i64 {
    wheel as i64
}

/// Button downs, then the move to this point, then button ups.
/// A button that is about to go up is still held for the move, so the final
/// point is a drag and the up follows it.
pub fn mouse_steps(prev: u8, buttons: u8, wheel: i16) -> Vec<MouseStep> {
    let mut steps = Vec::new();
    let changed = prev ^ buttons;
    for bit in [0u8, 1, 2] {
        if changed & (1 << bit) != 0 && buttons & (1 << bit) != 0 {
            steps.push(MouseStep::Down(bit));
        }
    }
    let held_for_move = if buttons == 0 { prev } else { buttons };
    steps.push(MouseStep::Move(drag_motion(held_for_move)));
    for bit in [0u8, 1, 2] {
        if changed & (1 << bit) != 0 && buttons & (1 << bit) == 0 {
            steps.push(MouseStep::Up(bit));
        }
    }
    if wheel != 0 {
        steps.push(MouseStep::Scroll {
            delta: scroll_delta(wheel),
        });
    }
    steps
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
        // Left wins when it is held together with another button.
        assert_eq!(drag_motion(1 | 4), DragMotion::LeftMouseDragged);

        let press = mouse_steps(0, 1, 0);
        assert_eq!(
            press,
            vec![
                MouseStep::Down(0),
                MouseStep::Move(DragMotion::LeftMouseDragged),
            ]
        );
        let drag = mouse_steps(1, 1, 0);
        assert_eq!(drag, vec![MouseStep::Move(DragMotion::LeftMouseDragged)]);
        let release = mouse_steps(1, 0, 0);
        assert_eq!(
            release,
            vec![
                MouseStep::Move(DragMotion::LeftMouseDragged),
                MouseStep::Up(0),
            ]
        );
        let idle = mouse_steps(0, 0, 0);
        assert_eq!(idle, vec![MouseStep::Move(DragMotion::MouseMoved)]);

        let scroll = mouse_steps(0, 0, -240);
        assert_eq!(
            scroll,
            vec![
                MouseStep::Move(DragMotion::MouseMoved),
                MouseStep::Scroll { delta: -240 },
            ]
        );
    }
}
