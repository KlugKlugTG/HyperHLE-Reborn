/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Desktop-only mapping from physical inputs to independent UIKit fingers.

mod editor;
mod profile;

use super::FingerId;
use crate::button_bind::MarkerAction as Action;
use editor::Editor;
use profile::{Area, Button, Input, Profile, MAX_BUTTONS};
use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::{Mod, Scancode};
use sdl2::mouse::MouseButton;
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type Point = (f32, f32);
type Viewport = (u32, u32, u32, u32);

impl Area {
    // Keep sticks circular and the look zone square at every aspect ratio.
    fn radii(self, (_, _, w, h): Viewport) -> Point {
        let r = self.radius * w.min(h) as f32;
        (r / w.max(1) as f32, r / h.max(1) as f32)
    }

    fn clamp_center(&mut self, viewport: Viewport) {
        let (rx, ry) = self.radii(viewport);
        self.center.0 = self.center.0.clamp(rx, 1.0 - rx);
        self.center.1 = self.center.1.clamp(ry, 1.0 - ry);
    }
}

// Only the draft is shared with the GLES presenters. Gameplay state belongs
// to the window and is never created for the picker or headless sessions.
static EDITOR: Mutex<Option<Editor>> = Mutex::new(None);

pub(crate) unsafe fn editor_scene(
    gles: &mut dyn crate::gles::GLES,
    viewport: Viewport,
    context_token: usize,
) -> Option<crate::trainer_ui::OverlayScene> {
    EDITOR
        .lock()
        .ok()?
        .as_ref()
        .map(|e| e.scene(gles, viewport, context_token))
}

pub(super) struct Controls {
    app_id: String,
    profile: Profile,
    enabled: bool,
    focused: bool,
    minimized: bool,
    pub(super) typing: bool,
    held: HashSet<Input>,
    stick: Option<Point>,
    captured: bool,
    look: Option<(Point, Instant)>,
    // The free pointer still goes through the normal mouse and overlay
    // handlers. Remember its last delivered guest point for focus loss.
    pub(super) pointer: Option<Point>,
    pub(super) pending: VecDeque<(FingerId, Action, Point)>,
}

impl Controls {
    pub(super) fn new(app_id: &str) -> Self {
        Self::with_profile(app_id, Profile::load(app_id))
    }

    fn with_profile(app_id: &str, profile: Profile) -> Self {
        Self {
            app_id: app_id.to_owned(),
            profile,
            enabled: true,
            focused: true,
            minimized: false,
            typing: false,
            held: HashSet::new(),
            stick: None,
            captured: false,
            look: None,
            pointer: None,
            pending: VecDeque::new(),
        }
    }

    fn direction(&self, bindings: [Option<Input>; 4]) -> Option<Point> {
        let [up, left, down, right] =
            bindings.map(|key| key.is_some_and(|k| self.held.contains(&k)) as u8);
        (up | left | down | right != 0)
            .then_some((right as f32 - left as f32, down as f32 - up as f32))
    }

    pub(super) fn tilt(&self, mouse: Option<Point>) -> Option<Point> {
        let (x, y) = self.direction(self.profile.tilt).or(mouse)?;
        let strength = if self.enabled {
            self.profile.tilt_strength
        } else {
            1.0
        };
        Some((x * strength, y * strength))
    }

    fn bind(&mut self, input: Input, down: bool, viewport: Viewport) {
        let changed = if down {
            self.held.insert(input)
        } else {
            self.held.remove(&input)
        };
        if !changed {
            return;
        }
        if self.profile.movement.contains(&Some(input)) {
            let id = FingerId::DesktopStick;
            if let Some((x, y)) = self.direction(self.profile.movement) {
                let mut area = self.profile.stick;
                area.clamp_center(viewport);
                if self.stick.is_none() {
                    self.pending.push_back((id, Action::Down, area.center));
                }
                // Opposing keys return to center without breaking a drag.
                let length = x.hypot(y).max(1.0);
                let (rx, ry) = area.radii(viewport);
                let point = (
                    area.center.0 + rx * x / length,
                    area.center.1 + ry * y / length,
                );
                self.pending.push_back((id, Action::Move, point));
                self.stick = Some(point);
            } else if let Some(point) = self.stick.take() {
                self.pending.push_back((id, Action::Up, point));
            }
        } else if let Some((i, button)) = self
            .profile
            .buttons
            .iter()
            .enumerate()
            .find(|(_, b)| b.input == input)
        {
            let phase = if down { Action::Down } else { Action::Up };
            self.pending
                .push_back((FingerId::DesktopButton(i), phase, button.position));
        }
    }

    fn lift_look(&mut self) {
        if let Some((point, _)) = self.look.take() {
            self.pending
                .push_back((FingerId::DesktopLook, Action::Up, point));
        }
    }

    pub(super) fn tick(&mut self, now: Instant) {
        if self
            .look
            .is_some_and(|(_, last)| now.duration_since(last) > Duration::from_millis(100))
        {
            self.lift_look();
        }
    }

    fn swipe(&mut self, (x, y): Point, viewport: Viewport, now: Instant) {
        if (x, y) == (0.0, 0.0) || viewport.2 == 0 || viewport.3 == 0 {
            return;
        }
        let id = FingerId::DesktopLook;
        let mut area = self.profile.look;
        area.clamp_center(viewport);
        let (rx, ry) = area.radii(viewport);
        // Relative counts are independent of drawable size. At 1x, 600
        // counts traverse the shorter side, even on a high-DPI screen.
        let scale = self.profile.look_speed / (600.0 * area.radius);
        let (mut dx, mut dy) = (x * rx * scale, y * ry * scale);
        let (cx, cy) = area.center;
        // Clip each segment to the box, then re-grab at the center with
        // the remaining motion. Bound the work for spurious giant deltas.
        for _ in 0..8 {
            let (px, py) = self.look.map_or_else(
                || {
                    self.pending.push_back((id, Action::Down, area.center));
                    area.center
                },
                |(point, _)| point,
            );
            let fraction = |d: f32, at: f32, center: f32, radius: f32| {
                if d == 0.0 {
                    1.0
                } else {
                    ((center - at + d.signum() * radius) / d).clamp(0.0, 1.0)
                }
            };
            let t = fraction(dx, px, cx, rx).min(fraction(dy, py, cy, ry));
            let point = (px + dx * t, py + dy * t);
            if t > 0.0 {
                self.pending.push_back((id, Action::Move, point));
            }
            self.look = Some((point, now));
            if t >= 1.0 {
                break;
            }
            self.lift_look();
            dx *= 1.0 - t;
            dy *= 1.0 - t;
        }
    }

    fn capture(&mut self, on: bool) {
        self.lift_look();
        if let Some(point) = self.pointer.take() {
            self.pending.push_back((FingerId::Mouse, Action::Up, point));
        }
        if self.captured == on {
            return;
        }
        // SDL hides the cursor, grabs the window and flushes old motion.
        // https://wiki.libsdl.org/SDL2/SDL_SetRelativeMouseMode
        let mode = if on {
            sdl2::sys::SDL_bool::SDL_TRUE
        } else {
            sdl2::sys::SDL_bool::SDL_FALSE
        };
        if unsafe { sdl2::sys::SDL_SetRelativeMouseMode(mode) } != 0 {
            echo!("Could not change mouse capture: {}", sdl2::get_error());
            return;
        }
        self.captured = on;
    }

    pub(super) fn release(&mut self) {
        self.capture(false);
        if let Some(point) = self.stick.take() {
            self.pending
                .push_back((FingerId::DesktopStick, Action::Up, point));
        }
        for (i, button) in self.profile.buttons.iter().enumerate() {
            if self.held.contains(&button.input) {
                self.pending
                    .push_back((FingerId::DesktopButton(i), Action::Up, button.position));
            }
        }
        self.held.clear();
    }

    /// Return true when the legacy keyboard/mouse handlers must not also
    /// dispatch the event. Keep unbound clicks and drags on their old path.
    pub(super) fn event(
        &mut self,
        event: &Event,
        pos: Point,
        viewport: Viewport,
        mouse_tilt: &mut Option<(f32, f32, bool)>,
    ) -> bool {
        use Event::*;
        let mut draft = EDITOR.lock().unwrap();
        // Only a focused window gets keyboard events, but SDL reports the focus
        // up to 200 ms late on X11 (PENDING_FOCUS_TIME). What is typed into a
        // text field in the meantime must not get lost.
        // https://github.com/libsdl-org/SDL/blob/SDL2/src/video/x11/SDL_x11window.h
        let typed =
            self.typing && matches!(event, KeyDown { .. } | KeyUp { .. } | TextInput { .. });
        let active = (self.focused || typed) && !self.minimized;
        let (input, down) = match *event {
            Window {
                win_event: WindowEvent::FocusLost | WindowEvent::Minimized | WindowEvent::Close,
                ..
            }
            | AppWillEnterBackground { .. }
            | AppTerminating { .. }
            | Quit { .. } => {
                // WM_SIZE and keyboard focus are independent. Restoring a
                // still-focused window need not produce another FocusGained.
                // https://learn.microsoft.com/windows/win32/winmsg/wm-size
                if matches!(
                    event,
                    Window {
                        win_event: WindowEvent::Minimized,
                        ..
                    }
                ) {
                    self.minimized = true;
                } else {
                    self.focused = false;
                }
                self.release();
                *mouse_tilt = None;
                if let Some(editor) = draft.as_mut() {
                    editor.cancel_drag();
                }
                return false;
            }
            Window {
                win_event: WindowEvent::FocusGained,
                ..
            }
            | AppDidEnterForeground { .. } => {
                self.focused = true;
                return false;
            }
            Window {
                win_event: WindowEvent::Restored | WindowEvent::Maximized,
                ..
            } => {
                self.minimized = false;
                return false;
            }
            MouseMotion { xrel, yrel, .. } => {
                if !active {
                    return true;
                }
                if let Some(editor) = draft.as_mut() {
                    editor.motion(pos, viewport);
                    return true;
                }
                if self.captured {
                    self.swipe((xrel as f32, yrel as f32), viewport, Instant::now());
                    return true;
                }
                return false;
            }
            TextInput { .. } => {
                return draft.is_some() || !active || (self.enabled && !self.typing)
            }
            MouseWheel { .. } => return draft.is_some() || !active || self.captured,
            KeyDown {
                scancode: Some(Scancode::Return),
                keymod,
                ..
            } if keymod.intersects(Mod::LALTMOD | Mod::RALTMOD) => return draft.is_some(),
            KeyDown {
                scancode: Some(key),
                repeat,
                ..
            } => {
                if repeat {
                    return draft.is_some()
                        || (!self.typing && self.enabled && self.profile.uses(Input::Key(key)));
                }
                (Input::Key(key), true)
            }
            KeyUp {
                scancode: Some(key),
                ..
            } => (Input::Key(key), false),
            MouseButtonDown { mouse_btn, .. } => (Input::Mouse(mouse_btn), true),
            // A press may dismiss a text field and turn mappings back
            // on. Its release still belongs to the original handler.
            MouseButtonUp {
                mouse_btn: MouseButton::Left,
                ..
            } if self.pointer.is_some() => return false,
            MouseButtonUp {
                mouse_btn: MouseButton::Right,
                ..
            } if matches!(mouse_tilt, Some((_, _, true))) => return false,
            MouseButtonUp { mouse_btn, .. } => (Input::Mouse(mouse_btn), false),
            _ => return false,
        };
        if !active {
            return true;
        }
        if down && input == Input::Key(Scancode::F6) {
            if let Some(editor) = draft.as_mut() {
                if let Err(error) = editor.profile.save(&self.app_id) {
                    echo!("Unable to save desktop controls: {error}");
                    editor.save_failed();
                } else {
                    self.profile = draft.take().unwrap().profile;
                    self.enabled = true;
                }
            } else {
                self.release();
                *mouse_tilt = None;
                *draft = Some(Editor::new(self.profile.clone()));
            }
            return true;
        }
        if let Some(editor) = draft.as_mut() {
            if down && input == Input::Key(Scancode::Escape) {
                *draft = None;
            } else {
                editor.input(input, down, pos, viewport);
            }
            return true;
        }
        if down && input == Input::Key(Scancode::F7) {
            self.release();
            *mouse_tilt = None;
            self.enabled = !self.enabled;
            echo!(
                "Desktop controls {}",
                if self.enabled { "enabled" } else { "disabled" }
            );
            return true;
        }
        if !self.enabled || self.typing {
            return false;
        }
        if input == self.profile.capture || (self.captured && input == Input::Key(Scancode::Escape))
        {
            if down {
                self.capture(!self.captured);
                *mouse_tilt = None;
            }
            return true;
        }
        if self.profile.uses(input) {
            self.bind(input, down, viewport);
            return true;
        }
        self.captured && matches!(input, Input::Mouse(_))
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        if self.captured {
            self.capture(false);
        }
        *EDITOR.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::{Down, Move, Up};
    use FingerId::{DesktopButton, DesktopLook, DesktopStick};

    const VP: Viewport = (20, 50, 960, 640);
    const W: Input = Input::Key(Scancode::W);
    const RIGHT: Input = Input::Mouse(MouseButton::Right);

    fn controls() -> Controls {
        Controls::with_profile("test", Profile::default())
    }

    #[test]
    fn joystick_is_one_circular_drag_until_the_last_key_is_released() {
        let mut c = controls();
        let d = Input::Key(Scancode::D);
        let center = c.profile.stick.center;
        c.bind(W, true, VP);
        c.bind(W, true, VP);
        c.bind(d, true, VP);
        c.bind(W, false, VP);
        c.bind(Input::Key(Scancode::A), true, VP);
        c.bind(Input::Key(Scancode::A), false, VP);
        c.bind(d, false, VP);
        let phases: Vec<_> = c.pending.iter().map(|t| t.1).collect();
        assert_eq!(phases, [Down, Move, Move, Move, Move, Move, Up]);
        assert!(c.pending.iter().all(|t| t.0 == DesktopStick));
        assert_eq!(c.pending[0].2, center);
        assert_eq!(c.pending[4].2, center);
        assert_eq!(c.pending[6].2, c.pending[3].2);
        for index in [1, 2, 3] {
            let (x, y) = c.pending[index].2;
            let radius = ((x - center.0) * 960.).hypot((y - center.1) * 640.);
            assert!((radius - c.profile.stick.radius * 640.).abs() < 0.001);
        }
    }

    #[test]
    fn focus_loss_lifts_each_finger_once_and_clears_tilt() {
        let mut c = controls();
        let space = Input::Key(Scancode::Space);
        for (i, input) in [space, RIGHT].into_iter().enumerate() {
            c.profile.buttons.push(Button {
                input,
                position: (i as f32, 0.9),
            });
            c.bind(input, true, VP);
        }
        c.bind(W, true, VP);
        c.bind(Input::Key(Scancode::Left), true, VP);
        c.profile.tilt_strength = 0.6;
        assert_eq!(c.tilt(None), Some((-0.6, 0.0)));
        c.swipe((1., 1.), VP, Instant::now());
        c.pending.clear();
        c.pointer = Some((12., 32.));
        let mut mouse = Some((0.1, 0.8, true));
        let lost = Event::Window {
            timestamp: 100,
            window_id: 1,
            win_event: WindowEvent::FocusLost,
        };
        c.event(&lost, (0., 0.), VP, &mut mouse);
        c.bind(space, false, VP);
        c.release();
        assert_eq!(c.tilt(None), None);
        assert_eq!(mouse, None);
        assert_eq!(c.pending.len(), 5);
        for id in [
            FingerId::Mouse,
            DesktopButton(0),
            DesktopButton(1),
            DesktopStick,
            DesktopLook,
        ] {
            assert!(c
                .pending
                .iter()
                .any(|&(f, phase, _)| f == id && phase == Up));
        }
    }

    #[test]
    fn assigned_key_recovers_after_restore_without_a_mouse_press() {
        let mut c = controls();
        let point = (0.4, 0.6);
        c.profile.buttons.push(Button {
            input: Input::Key(Scancode::J),
            position: point,
        });
        let window = |win_event| Event::Window {
            timestamp: 0,
            window_id: 1,
            win_event,
        };
        let key = Event::KeyDown {
            timestamp: 0,
            window_id: 1,
            keycode: None,
            scancode: Some(Scancode::J),
            keymod: Mod::NOMOD,
            repeat: false,
        };
        let send = |c: &mut Controls, e: &Event| c.event(e, (0., 0.), VP, &mut None);
        send(&mut c, &window(WindowEvent::Minimized));
        send(&mut c, &key);
        assert!(c.pending.is_empty());
        send(&mut c, &window(WindowEvent::Restored));
        send(&mut c, &key);
        assert_eq!(c.pending.pop_front(), Some((DesktopButton(0), Down, point)));
        send(&mut c, &window(WindowEvent::Minimized));
        assert_eq!(c.pending.pop_front(), Some((DesktopButton(0), Up, point)));
        send(&mut c, &window(WindowEvent::FocusLost));
        send(&mut c, &window(WindowEvent::Restored));
        send(&mut c, &key);
        assert!(c.pending.is_empty());
        send(&mut c, &window(WindowEvent::FocusGained));
        send(&mut c, &key);
        assert_eq!(c.pending.pop_front(), Some((DesktopButton(0), Down, point)));
    }

    #[test]
    fn physical_keys_ignore_layout_repeat_and_text_entry() {
        let mut c = controls();
        let key = |repeat| Event::KeyDown {
            timestamp: 0,
            window_id: 1,
            keycode: None,
            scancode: Some(Scancode::W),
            keymod: Mod::NOMOD,
            repeat,
        };
        let text = Event::TextInput {
            timestamp: 0,
            window_id: 1,
            text: "ц".into(),
        };
        let send = |c: &mut Controls, e: &Event| c.event(e, (0., 0.), VP, &mut None);
        assert!(send(&mut c, &key(false)));
        assert!(send(&mut c, &key(true)));
        assert!(send(&mut c, &text));
        assert_eq!(c.pending.len(), 2);
        c.release();
        c.typing = true;
        assert!(!send(&mut c, &key(false)));
        assert!(!send(&mut c, &text));
        assert!(c.held.is_empty());

        // Typed before SDL reports that the window got the focus.
        c.focused = false;
        assert!(!send(&mut c, &key(false)));
        assert!(!send(&mut c, &text));
        c.typing = false;
        assert!(send(&mut c, &key(false)));
        assert!(send(&mut c, &text));
        assert!(c.held.is_empty());
    }

    #[test]
    fn dismissing_text_input_does_not_steal_a_pointer_release() {
        let mut c = controls();
        for button in [MouseButton::Left, MouseButton::Right] {
            c.profile.buttons.push(Button {
                input: Input::Mouse(button),
                position: (0.5, 0.5),
            });
            // The down went to the ordinary mouse handlers while typing.
            // Dismissing the field re-enables mappings before the up.
            c.pointer = (button == MouseButton::Left).then_some((20., 30.));
            let mut tilt = (button == MouseButton::Right).then_some((0.2, 0.4, true));
            let up = Event::MouseButtonUp {
                timestamp: 0,
                window_id: 1,
                which: 0,
                mouse_btn: button,
                clicks: 1,
                x: 20,
                y: 30,
            };
            assert!(!c.event(&up, (20., 30.), VP, &mut tilt));
            assert!(c.pending.is_empty());
        }
    }

    #[test]
    fn look_restarts_at_the_edge_and_releases_on_idle() {
        let mut c = controls();
        let now = Instant::now();
        c.profile.look_speed = 2.;
        c.swipe((30., -15.), VP, now);
        let (x, y) = c.profile.look.center;
        let end = c.look.unwrap().0;
        assert!((end.0 - x - 0.1 * 640. / 960.).abs() < 1e-6);
        assert!((end.1 - y + 0.05).abs() < 1e-6);
        c.swipe((100., 0.), VP, now);
        let (rx, ry) = c.profile.look.radii(VP);
        assert!(c.pending.iter().filter(|t| t.1 == Down).count() >= 2);
        for &(id, phase, (px, py)) in &c.pending {
            assert_eq!(id, DesktopLook);
            assert!((px - x).abs() <= rx + 1e-6 && (py - y).abs() <= ry + 1e-6);
            if phase == Down {
                assert_eq!((px, py), (x, y));
            }
        }
        let last = c.look.unwrap().0;
        c.tick(now + Duration::from_millis(120));
        assert_eq!(c.pending.back(), Some(&(DesktopLook, Up, last)));
        assert!(c.look.is_none());
    }
}
