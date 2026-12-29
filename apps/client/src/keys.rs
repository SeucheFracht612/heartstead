//! Which key does what. Fixed until the real controls exist.

use winit::keyboard::KeyCode;

use crate::{Hold, Input};

/// Keys count by their place on the keyboard, not by what is printed on them, so that flying
/// works the same with every layout.
pub fn input(key: KeyCode, pressed: bool) -> Option<Input> {
    let hold = |hold| Some(Input::Hold(hold, pressed));
    let once = |input| pressed.then_some(input);
    match key {
        KeyCode::KeyW => hold(Hold::Forward),
        KeyCode::KeyS => hold(Hold::Back),
        KeyCode::KeyA => hold(Hold::Left),
        KeyCode::KeyD => hold(Hold::Right),
        KeyCode::Space => hold(Hold::Up),
        KeyCode::ShiftLeft => hold(Hold::Down),
        KeyCode::ControlLeft => hold(Hold::Faster),
        KeyCode::KeyE => once(Input::Blast),
        KeyCode::F3 => once(Input::ToggleOverlay),
        KeyCode::F4 => once(Input::NextBorders),
        KeyCode::F5 => once(Input::ToggleVsync),
        KeyCode::F6 => once(Input::ToggleOutlines),
        KeyCode::Digit1 => once(Input::Jump(0)),
        KeyCode::Digit2 => once(Input::Jump(1)),
        KeyCode::Digit3 => once(Input::Jump(2)),
        KeyCode::Digit4 => once(Input::Jump(3)),
        KeyCode::Digit5 => once(Input::Jump(4)),
        KeyCode::Digit6 => once(Input::Jump(5)),
        KeyCode::Digit7 => once(Input::Jump(6)),
        KeyCode::Digit8 => once(Input::Jump(7)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::SITES;

    #[test]
    fn held_keys_start_and_stop() {
        for (key, hold) in [
            (KeyCode::KeyW, Hold::Forward),
            (KeyCode::KeyS, Hold::Back),
            (KeyCode::KeyA, Hold::Left),
            (KeyCode::KeyD, Hold::Right),
            (KeyCode::Space, Hold::Up),
            (KeyCode::ShiftLeft, Hold::Down),
            (KeyCode::ControlLeft, Hold::Faster),
        ] {
            for pressed in [true, false] {
                assert_eq!(input(key, pressed), Some(Input::Hold(hold, pressed)));
            }
        }
    }

    #[test]
    fn other_keys_act_once() {
        for (key, action) in [
            (KeyCode::KeyE, Input::Blast),
            (KeyCode::F3, Input::ToggleOverlay),
            (KeyCode::F4, Input::NextBorders),
            (KeyCode::F5, Input::ToggleVsync),
            (KeyCode::F6, Input::ToggleOutlines),
            (KeyCode::Digit1, Input::Jump(0)),
            (KeyCode::Digit8, Input::Jump(SITES.len() - 1)),
        ] {
            assert_eq!(input(key, true), Some(action));
            assert_eq!(input(key, false), None);
        }
        assert_eq!(input(KeyCode::KeyQ, true), None);
        assert_eq!(input(KeyCode::Digit9, true), None);
    }
}
