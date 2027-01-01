/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Lets a game see where a touch begins before it moves or ends.
//!
//! A touchscreen is sampled about once per frame, and a finger needs a few
//! samples to go somewhere. Mapped keys, a quick mouse and automated input can
//! press, move and release within one frame of the game, though. Game engines
//! which look at the state of a touch once per frame, such as Unity, then miss
//! a tap, or think that it began where it moved to. An on-screen stick doesn't
//! react to a touch that began outside of it.

use super::{Event, FingerId};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How many frames a touch has to stay where it began.
fn frames(finger: &FingerId) -> u64 {
    match finger {
        // This is about as long as on a real device.
        FingerId::Touch(_) => 1,
        // A game may already work on its next frame when a touch begins, so it
        // is only sure to have seen the touch in the frame after that.
        _ => 2,
    }
}

/// A game that needs longer for a frame doesn't count as one that draws.
const MAX_FRAME_TIME: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct TouchPacing {
    /// How many frames had been drawn when a touch began, until it moves
    began: HashMap<FingerId, u64>,
    frame: u64,
    frame_began: Option<Instant>,
}

impl TouchPacing {
    /// Tell how many frames the app has drawn so far.
    pub(super) fn update(&mut self, frame: u64, now: Instant) {
        if self.frame != frame {
            self.frame = frame;
            self.frame_began = Some(now);
        }
    }

    /// Whether an event should be handled in a later frame. Apps that don't
    /// draw continuously get all events at once.
    pub(super) fn is_early(&self, event: &Event, now: Instant) -> bool {
        let (Event::TouchesMove(touches) | Event::TouchesUp(touches)) = event else {
            return false;
        };
        let drawing = self
            .frame_began
            .is_some_and(|began| now.duration_since(began) < MAX_FRAME_TIME);
        drawing
            && touches
                .keys()
                .any(|finger| match self.began.get(finger) {
                    Some(began) => self.frame < began + frames(finger),
                    None => false,
                })
    }

    pub(super) fn handled(&mut self, event: &Event) {
        match event {
            Event::TouchesDown(touches) => {
                let began = touches.keys().map(|&finger| (finger, self.frame));
                self.began.extend(began);
            }
            Event::TouchesMove(touches) | Event::TouchesUp(touches) => {
                self.began.retain(|finger, _| !touches.contains_key(finger));
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touches_begin_a_frame_before_they_move() {
        let touch = |id| HashMap::from([(FingerId::Touch(id), (0.0, 0.0))]);
        let start = Instant::now();
        let mut pacing = TouchPacing::default();
        pacing.handled(&Event::TouchesDown(touch(1)));
        // Nothing has been drawn yet.
        assert!(!pacing.is_early(&Event::TouchesMove(touch(1)), start));

        pacing.update(1, start);
        assert!(!pacing.is_early(&Event::TouchesDown(touch(1)), start));
        pacing.handled(&Event::TouchesDown(touch(1)));
        assert!(pacing.is_early(&Event::TouchesMove(touch(1)), start));
        assert!(pacing.is_early(&Event::TouchesUp(touch(1)), start));
        assert!(!pacing.is_early(&Event::TouchesMove(touch(2)), start));
        assert!(!pacing.is_early(&Event::Quit, start));
        // The app has stopped drawing.
        let later = start + MAX_FRAME_TIME;
        assert!(!pacing.is_early(&Event::TouchesUp(touch(1)), later));

        pacing.update(2, start);
        assert!(!pacing.is_early(&Event::TouchesMove(touch(1)), start));
        // Later moves don't have to wait.
        pacing.handled(&Event::TouchesMove(touch(1)));
        assert!(!pacing.is_early(&Event::TouchesUp(touch(1)), start));
        assert!(pacing.began.is_empty());

        let cursor = HashMap::from([(FingerId::VirtualCursor, (0.0, 0.0))]);
        pacing.handled(&Event::TouchesDown(cursor.clone()));
        pacing.update(3, start);
        assert!(pacing.is_early(&Event::TouchesMove(cursor.clone()), start));
        pacing.update(4, start);
        assert!(!pacing.is_early(&Event::TouchesMove(cursor), start));
    }
}
