/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Keep each press with the overlay or guest that received its down.

use super::{Coords, FingerId};
use crate::achievements::{banner, dashboard};
use crate::button_bind::MarkerAction as Action;
use crate::{button_bind, quick_menu, trainer_ui};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Overlay {
    Banner,
    Dashboard,
    QuickMenu,
    Bindings,
    Trainer,
    Superseded,
}

#[derive(Default)]
pub(super) struct OverlayTouches {
    captured: HashMap<FingerId, Overlay>,
}

impl OverlayTouches {
    fn route(
        &mut self,
        finger: FingerId,
        action: Action,
        hit_test: impl FnOnce() -> Option<Overlay>,
    ) -> Option<Overlay> {
        match action {
            Action::Move => return self.captured.get(&finger).copied(),
            Action::Up => return self.captured.remove(&finger),
            Action::Down => {}
        }

        // A lost release on focus loss may leave a stale capture for this ID.
        self.captured.remove(&finger);
        let owner = hit_test()?;
        // Each overlay has one pending widget. A second hit replaces
        // that widget, but the first finger still belongs to the overlay.
        for previous in self.captured.values_mut() {
            if *previous == owner {
                *previous = Overlay::Superseded;
            }
        }
        self.captured.insert(finger, owner);
        Some(owner)
    }

    pub(super) fn consume(
        &mut self,
        finger: FingerId,
        action: Action,
        point: Coords,
        viewport: (u32, u32, u32, u32),
    ) -> bool {
        let Some(owner) = self.route(finger, action, || {
            // It's on top of all others.
            if banner::touch_down(point) {
                Some(Overlay::Banner)
            } else if dashboard::touch_down(point, viewport) {
                Some(Overlay::Dashboard)
            } else if quick_menu::touch_down(point, viewport) {
                Some(Overlay::QuickMenu)
            } else if button_bind::touch_down(point, viewport) {
                Some(Overlay::Bindings)
            } else if trainer_ui::touch_down(point, viewport) {
                Some(Overlay::Trainer)
            } else {
                None
            }
        }) else {
            return false;
        };
        // Even if the overlay closed mid-press, UIKit never saw this down.
        match (action, owner) {
            (Action::Down, _) | (_, Overlay::Superseded) => {}
            (Action::Move, Overlay::Banner) => {}
            (Action::Up, Overlay::Banner) => banner::tap(point),
            (Action::Move, Overlay::Dashboard) => {
                dashboard::touch_motion(point, viewport);
            }
            (Action::Up, Overlay::Dashboard) => {
                dashboard::touch_up(point, viewport);
            }
            (Action::Move, Overlay::QuickMenu) => {
                quick_menu::touch_motion(point, viewport);
            }
            (Action::Move, Overlay::Bindings) => {
                button_bind::touch_motion(point, viewport);
            }
            (Action::Move, Overlay::Trainer) => {
                trainer_ui::touch_motion(point, viewport);
            }
            (Action::Up, Overlay::QuickMenu) => {
                quick_menu::touch_up(point, viewport);
            }
            (Action::Up, Overlay::Bindings) => {
                button_bind::touch_up(point, viewport);
            }
            (Action::Up, Overlay::Trainer) => {
                trainer_ui::touch_up(point, viewport);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Action::*, FingerId::*, Overlay, Overlay::*, OverlayTouches};

    fn no_hit_test() -> Option<Overlay> {
        panic!("only down should hit-test");
    }

    // The same contact keeps its identity and its target until release.
    // https://wiki.libsdl.org/SDL2/SDL_TouchFingerEvent
    // https://developer.apple.com/documentation/uikit/uitouch/view
    #[test]
    fn a_guest_release_cannot_finish_an_overlay_press() {
        let mut touches = OverlayTouches::default();
        assert_eq!(touches.route(Touch(0), Down, || None), None);
        assert_eq!(
            touches.route(Touch(1), Down, || Some(QuickMenu)),
            Some(QuickMenu)
        );
        assert_eq!(touches.route(Touch(2), Down, || None), None);
        assert_eq!(touches.route(Touch(2), Move, no_hit_test), None);
        assert_eq!(touches.route(Touch(0), Up, no_hit_test), None);
        assert_eq!(touches.route(Touch(1), Move, no_hit_test), Some(QuickMenu));
        assert_eq!(touches.route(Touch(1), Up, no_hit_test), Some(QuickMenu));
        assert_eq!(touches.route(Touch(2), Up, no_hit_test), None);
        assert!(touches.captured.is_empty());
    }

    #[test]
    fn replacing_a_pending_widget_does_not_leak_the_first_finger() {
        let mut touches = OverlayTouches::default();
        assert_eq!(touches.route(Mouse, Down, || Some(Trainer)), Some(Trainer));
        for id in [1, 2] {
            assert_eq!(
                touches.route(Touch(id), Down, || Some(Bindings)),
                Some(Bindings)
            );
        }
        assert_eq!(touches.route(Touch(1), Move, no_hit_test), Some(Superseded));
        assert_eq!(touches.route(Touch(1), Up, no_hit_test), Some(Superseded));
        assert_eq!(touches.route(Mouse, Up, no_hit_test), Some(Trainer));
        assert_eq!(touches.route(Touch(2), Up, no_hit_test), Some(Bindings));
        assert!(touches.captured.is_empty());
    }

    #[test]
    fn a_reused_finger_id_can_begin_a_new_guest_press() {
        let mut touches = OverlayTouches::default();
        assert_eq!(
            touches.route(Touch(0), Down, || Some(QuickMenu)),
            Some(QuickMenu)
        );
        assert_eq!(touches.route(Touch(0), Down, || None), None);
        assert_eq!(touches.route(Touch(0), Up, no_hit_test), None);
        assert!(touches.captured.is_empty());
    }
}
