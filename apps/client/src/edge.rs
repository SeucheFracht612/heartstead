//! Recognizes when players want to go over an edge that has stopped them: they let go of a
//! direction, and quickly press it again.

use crate::client::Hold;

/// How long an edge has to have stopped the player before that counts, in seconds. Otherwise,
/// whoever taps their way to an edge would fall at once.
const NOTICED: f64 = 0.3;
/// How soon the direction has to be pressed again, in seconds.
const AGAIN: f64 = 0.4;
/// How long the player may then go over edges, in seconds. That is enough to get over a steep
/// slope, too, but the next edge should stop them again.
const DROP: f64 = 0.5;

#[derive(Debug, Default)]
pub struct Edge {
    /// For how long an edge has stopped the player.
    stopped: f64,
    /// The last direction that they let go, and how long ago that was.
    released: Option<(Hold, f64)>,
    /// For how much longer they may go over edges.
    drop: f64,
}

impl Edge {
    pub fn hold(&mut self, key: Hold, held: bool) {
        use Hold::{Back, Forward, Left, Right};
        if !matches!(key, Forward | Back | Left | Right) {
            return;
        }
        if !held {
            self.released = Some((key, 0.0));
        } else if self.released.is_some_and(|(released, _)| released == key) {
            self.released = None;
            if self.stopped >= NOTICED {
                self.drop = DROP;
            }
        }
    }

    /// Whether the player may go over edges now.
    pub fn drops(&self) -> bool {
        self.drop > 0.0
    }

    /// Lets some seconds pass, after which the player is at an edge or not.
    pub fn pass(&mut self, seconds: f64, at_edge: bool) {
        self.drop -= seconds;
        if let Some((_, ago)) = &mut self.released {
            *ago += seconds;
        }
        self.released = self.released.filter(|(_, ago)| *ago <= AGAIN);
        // With another direction still held, the player goes along the edge meanwhile.
        let is_there = at_edge || self.stopped > 0.0 && self.released.is_some();
        self.stopped = if is_there {
            self.stopped + seconds
        } else {
            0.0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f64 = 1.0 / 144.0;

    fn pass(edge: &mut Edge, seconds: f64, at_edge: bool) {
        (0..(seconds / FRAME).round() as u32).for_each(|_| edge.pass(FRAME, at_edge));
    }

    /// Stopped for some seconds, then a direction is let go and pressed again. Returns whether
    /// the player drops.
    fn again(stopped: f64, pause: f64, keys: [Hold; 2], stays: bool) -> bool {
        let mut edge = Edge::default();
        edge.hold(keys[0], true);
        pass(&mut edge, 1.0, false);
        pass(&mut edge, stopped, true);
        assert!(!edge.drops());
        edge.hold(keys[0], false);
        pass(&mut edge, pause, stays);
        assert!(!edge.drops());
        edge.hold(keys[1], true);
        edge.drops()
    }

    #[test]
    fn a_direction_that_is_quickly_pressed_again_leads_over_the_edge() {
        use Hold::{Back, Crouch, Forward, Left, Right};
        for key in [Forward, Back, Left, Right] {
            // Whether they stand there, or go on along the edge.
            for stays in [true, false] {
                assert!(again(0.5, 0.1, [key; 2], stays));
                assert!(again(0.25, 0.1, [key; 2], stays));
                assert!(!again(0.5, 0.45, [key; 2], stays), "too late");
                assert!(!again(0.1, 0.1, [key; 2], stays), "nobody has noticed it");
            }
        }
        assert!(!again(0.5, 0.1, [Forward, Left], true));
        assert!(!again(0.5, 0.1, [Crouch; 2], true));
    }

    #[test]
    fn the_next_edge_stops_them_again() {
        let mut edge = Edge::default();
        pass(&mut edge, 0.5, true);
        edge.hold(Hold::Forward, false);
        edge.hold(Hold::Forward, true);
        assert!(edge.drops());
        pass(&mut edge, 0.4, false);
        assert!(edge.drops());
        pass(&mut edge, 0.2, false);
        assert!(!edge.drops());
        // A held key is reported again and again.
        pass(&mut edge, 0.2, true);
        edge.hold(Hold::Forward, true);
        pass(&mut edge, 0.2, true);
        edge.hold(Hold::Forward, true);
        assert!(!edge.drops());
    }

    #[test]
    fn a_held_key_is_not_pressed_again() {
        let mut edge = Edge::default();
        pass(&mut edge, 0.1, true);
        edge.hold(Hold::Forward, false);
        edge.hold(Hold::Forward, true);
        pass(&mut edge, 0.25, true);
        // The system repeats it.
        edge.hold(Hold::Forward, true);
        assert!(!edge.drops());
    }

    #[test]
    fn whoever_only_taps_somewhere_does_not_drop() {
        let mut edge = Edge::default();
        pass(&mut edge, 0.05, true);
        // Away from the edge, tapping does not prolong anything for long.
        pass(&mut edge, 0.05, false);
        for _ in 0..20 {
            edge.hold(Hold::Back, true);
            pass(&mut edge, 0.1, false);
            edge.hold(Hold::Back, false);
            pass(&mut edge, 0.1, false);
            assert!(!edge.drops());
        }
    }
}
