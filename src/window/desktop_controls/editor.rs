/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Edits a draft profile. Only the window's Save shortcut commits it.

use super::{Area, Button, Input, MouseButton, Point, Profile, Viewport, MAX_BUTTONS};
use crate::gles::GLES;
use crate::trainer_ui::OverlayScene;

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    New(Point),
    Button(usize),
    Movement(usize),
    Tilt(usize),
    Capture,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Edit,
    Place,
    Bind(Slot),
    ConfirmReset,
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Label,
    Add,
    Defaults,
    Dock,
    Bind(Slot),
    Clear,
    Cancel,
    Speed(i8),
    Strength(i8),
}

#[derive(Clone, Copy)]
enum Target {
    Button(usize),
    Stick,
    Look,
}

struct Drag {
    target: Target,
    start: Point,
    origin: Point,
    resize: Option<f32>,
    moved: bool,
}

pub(super) struct Editor {
    pub(super) profile: Profile,
    /// What "Defaults" restores
    pub(super) defaults: Profile,
    mode: Mode,
    drag: Option<Drag>,
    bottom: bool,
    error: Option<&'static str>,
}

type Color = (f32, f32, f32, f32);
const PANEL: Color = (0.035, 0.06, 0.11, 0.95);
const CHIP: Color = (0.13, 0.2, 0.3, 1.0);
const WHITE: Color = (0.97, 0.98, 1.0, 1.0);
const MINT: Color = (0.32, 0.95, 0.78, 1.0);
const GOLD: Color = (1.0, 0.76, 0.32, 1.0);

#[derive(Clone, Copy)]
struct Rect(f32, f32, f32, f32);

impl Rect {
    fn centered((x, y): Point, w: f32, h: f32) -> Self {
        Self(x - w / 2.0, y - h / 2.0, w, h)
    }

    fn contains(self, (x, y): Point) -> bool {
        x >= self.0 && y >= self.1 && x < self.0 + self.2 && y < self.1 + self.3
    }
}

// Drawing and hit testing use the same local units, including on HiDPI hosts.
struct Layout {
    viewport: Viewport,
    scale: f32,
    width: f32,
    height: f32,
    panel: Rect,
}

impl Layout {
    fn new(viewport: Viewport, bottom: bool) -> Self {
        let w = viewport.2.max(1) as f32;
        let h = viewport.3.max(1) as f32;
        // Keep labels legible in the original 480 x 320 window. On
        // larger displays leave the default camera square fully visible.
        let scale = (w.min(h) / 320.0).min((h / 400.0).clamp(1.0, 3.0));
        let (width, height) = (w / scale, h / scale);
        let top = if bottom { height - 112.0 } else { 4.0 };
        Self {
            viewport,
            scale,
            width,
            height,
            panel: Rect((width - 312.0) / 2.0, top, 312.0, 108.0),
        }
    }

    fn local(&self, (x, y): Point) -> Point {
        (
            (x - self.viewport.0 as f32) / self.scale,
            (y - self.viewport.1 as f32) / self.scale,
        )
    }

    fn normalized(&self, (x, y): Point) -> Point {
        (
            (x / self.width).clamp(0.0, 1.0),
            (y / self.height).clamp(0.0, 1.0),
        )
    }

    fn marker(&self, (x, y): Point) -> Rect {
        Rect::centered((x * self.width, y * self.height), 36.0, 24.0)
    }

    fn stick_keys(&self, stick: Area) -> [Rect; 4] {
        let ((x, y), r, _) = self.area(stick);
        let d = 0.70 * r;
        let size = (0.66 * r).min(24.);
        [(0., -d), (-d, 0.), (0., d), (d, 0.)]
            .map(|(dx, dy)| Rect::centered((x + dx, y + dy), size, size))
    }

    fn area(&self, mut area: Area) -> (Point, f32, Rect) {
        area.clamp_center(self.viewport);
        let center = (area.center.0 * self.width, area.center.1 * self.height);
        let r = area.radii(self.viewport).0 * self.width;
        let grip = Rect::centered((center.0 + r, center.1 + r), 18.0, 18.0);
        (center, r, grip)
    }
}

impl Editor {
    pub(super) fn new(profile: Profile) -> Self {
        Self {
            profile,
            defaults: Profile::default(),
            mode: Mode::Edit,
            drag: None,
            bottom: false,
            error: None,
        }
    }

    pub(super) fn cancel_drag(&mut self) {
        self.drag = None;
        self.mode = Mode::Edit;
        self.error = None;
    }

    pub(super) fn save_failed(&mut self) {
        self.cancel_drag();
        self.error = Some("Save failed. F6 retry or Esc cancel.");
    }

    fn binding(&self, slot: Slot) -> Option<Input> {
        match slot {
            Slot::New(_) => None,
            Slot::Button(i) => Some(self.profile.buttons[i].input),
            Slot::Movement(i) => self.profile.movement[i],
            Slot::Tilt(i) => self.profile.tilt[i],
            Slot::Capture => Some(self.profile.capture),
        }
    }

    fn assign(&mut self, slot: Slot, value: Option<Input>) {
        if let Some(input) = value {
            if input.reserved() {
                self.error = Some("Reserved. Try another input.");
                return;
            }
            if self.binding(slot) != value && self.profile.uses(input) {
                self.error = Some("In use. Rebind it first.");
                return;
            }
        }
        match slot {
            Slot::New(position) => {
                if let Some(input) = value {
                    self.profile.buttons.push(Button { position, input });
                }
            }
            Slot::Button(i) => match value {
                Some(input) => self.profile.buttons[i].input = input,
                None => {
                    self.profile.buttons.remove(i);
                }
            },
            Slot::Movement(i) => self.profile.movement[i] = value,
            Slot::Tilt(i) => self.profile.tilt[i] = value,
            Slot::Capture => {
                if let Some(input) = value {
                    self.profile.capture = input;
                }
            }
        }
        self.cancel_drag();
    }

    fn activate(&mut self, action: Action) {
        self.error = None;
        match action {
            Action::Label => {}
            Action::Cancel => self.cancel_drag(),
            Action::Dock => self.bottom = !self.bottom,
            Action::Add => self.mode = Mode::Place,
            Action::Bind(slot) => self.mode = Mode::Bind(slot),
            Action::Clear => {
                if let Mode::Bind(slot) = self.mode {
                    self.assign(slot, None);
                }
            }
            Action::Defaults if self.mode == Mode::ConfirmReset => {
                self.profile = self.defaults.clone();
                self.cancel_drag();
            }
            Action::Defaults => self.mode = Mode::ConfirmReset,
            Action::Speed(delta) => {
                self.profile.look_speed =
                    (self.profile.look_speed + delta as f32 * 0.1).clamp(0.1, 4.0);
            }
            Action::Strength(delta) => {
                self.profile.tilt_strength =
                    (self.profile.tilt_strength + delta as f32 * 0.1).clamp(0.1, 1.0);
            }
        }
    }

    fn place(&mut self, position: Point) {
        if self.profile.buttons.len() >= MAX_BUTTONS {
            self.mode = Mode::Edit;
            self.error = Some("Button limit reached. Clear a point first.");
        } else {
            self.mode = Mode::Bind(Slot::New(position));
        }
    }

    pub(super) fn input(&mut self, input: Input, down: bool, pos: Point, viewport: Viewport) {
        let left = input == Input::Mouse(MouseButton::Left);
        if !down {
            if left {
                self.motion(pos, viewport);
                if let Some(drag) = self.drag.take().filter(|d| !d.moved && d.resize.is_none()) {
                    let layout = Layout::new(viewport, self.bottom);
                    let slot = match drag.target {
                        Target::Button(i) => Some(Slot::Button(i)),
                        Target::Look => Some(Slot::Capture),
                        Target::Stick => layout
                            .stick_keys(self.profile.stick)
                            .iter()
                            .position(|r| r.contains(drag.start))
                            .map(Slot::Movement),
                    };
                    if let Some(slot) = slot {
                        self.mode = Mode::Bind(slot);
                    }
                }
            }
            return;
        }
        if self.drag.is_some() {
            return;
        }
        let layout = Layout::new(viewport, self.bottom);
        let point = layout.local(pos);
        if left && layout.panel.contains(point) {
            for (rect, action, _) in self.widgets(&layout) {
                if rect.contains(point) {
                    self.activate(action);
                    break;
                }
            }
            return;
        }
        if let Mode::Bind(slot) = self.mode {
            self.assign(slot, Some(input));
            return;
        }
        if !left || !Rect(0.0, 0.0, layout.width, layout.height).contains(point) {
            return;
        }
        self.error = None;
        if self.mode == Mode::ConfirmReset {
            self.mode = Mode::Edit;
            return;
        }
        if self.mode == Mode::Edit {
            // Hit test in reverse paint order. The explicit Add action also
            // allows placing a point inside either control or over another.
            for (i, button) in self.profile.buttons.iter().enumerate().rev() {
                if layout.marker(button.position).contains(point) {
                    self.drag = Some(Drag {
                        target: Target::Button(i),
                        start: point,
                        origin: button.position,
                        resize: None,
                        moved: false,
                    });
                    return;
                }
            }
            for (target, area) in [
                (Target::Stick, self.profile.stick),
                (Target::Look, self.profile.look),
            ] {
                let (center, r, grip) = layout.area(area);
                if grip.contains(point) || Rect::centered(center, 2.0 * r, 2.0 * r).contains(point)
                {
                    self.drag = Some(Drag {
                        target,
                        start: point,
                        origin: layout.normalized(center),
                        resize: grip.contains(point).then_some(area.radius),
                        moved: false,
                    });
                    return;
                }
            }
        }
        self.place(layout.normalized(point));
    }

    pub(super) fn motion(&mut self, pos: Point, viewport: Viewport) {
        let Some(drag) = &mut self.drag else { return };
        let layout = Layout::new(viewport, self.bottom);
        let point = layout.local(pos);
        let (dx, dy) = (point.0 - drag.start.0, point.1 - drag.start.1);
        if !drag.moved && dx.hypot(dy) < 3.0 {
            return;
        }
        drag.moved = true;
        let moved = (
            (drag.origin.0 + dx / layout.width).clamp(0.0, 1.0),
            (drag.origin.1 + dy / layout.height).clamp(0.0, 1.0),
        );
        let area = match drag.target {
            Target::Button(i) => {
                self.profile.buttons[i].position = moved;
                return;
            }
            Target::Stick => &mut self.profile.stick,
            Target::Look => &mut self.profile.look,
        };
        if let Some(radius) = drag.resize {
            let delta = if dx.abs() > dy.abs() { dx } else { dy };
            area.radius = (radius + delta / layout.width.min(layout.height)).clamp(0.04, 0.4);
            area.center = drag.origin;
        } else {
            area.center = moved;
        }
        area.clamp_center(viewport);
    }

    fn widgets(&self, layout: &Layout) -> Vec<(Rect, Action, String)> {
        use Action::*;
        let mut widgets = Vec::new();
        let mut add = |x: f32, y: f32, w, action, text: &str| {
            let rect = Rect(layout.panel.0 + x, layout.panel.1 + y, w, 18.0);
            widgets.push((rect, action, text.to_owned()));
        };
        add(4., 4., 133., Label, "F6 Save  Esc Cancel");
        add(140., 4., 55., Add, "+ Point");
        add(
            198.,
            4.,
            60.,
            Defaults,
            if self.mode == Mode::ConfirmReset {
                "Reset?"
            } else {
                "Defaults"
            },
        );
        add(
            261.,
            4.,
            47.,
            Dock,
            if self.bottom { "Dock ^" } else { "Dock v" },
        );

        let key = |slot| self.binding(slot).map_or_else(|| "-".into(), |i| i.label());
        for (y, title, make_slot) in [
            (25., "Stick", Slot::Movement as fn(usize) -> Slot),
            (46., "Tilt", Slot::Tilt),
        ] {
            add(4., y, 37., Label, title);
            for (i, dir) in ["^", "<", "v", ">"].iter().enumerate() {
                let slot = make_slot(i);
                add(
                    43. + 67. * i as f32,
                    y,
                    64.,
                    Bind(slot),
                    &format!("{dir} {}", key(slot)),
                );
            }
        }
        add(4., 67., 37., Label, "Look");
        add(43., 67., 46., Bind(Slot::Capture), &key(Slot::Capture));
        add(92., 67., 21., Speed(-1), "-");
        add(
            113.,
            67.,
            38.,
            Label,
            &format!("{:.1}x", self.profile.look_speed),
        );
        add(151., 67., 21., Speed(1), "+");
        add(181., 67., 42., Label, "Tilt");
        add(224., 67., 21., Strength(-1), "-");
        add(
            245.,
            67.,
            42.,
            Label,
            &format!("{:.0}%", self.profile.tilt_strength * 100.0),
        );
        add(287., 67., 21., Strength(1), "+");

        let hint = match self.mode {
            Mode::Edit => "Click to bind. Drag to move or pull + to resize.",
            Mode::Place => "Click anywhere to place a point.",
            Mode::Bind(_) => "Press key or mouse button.",
            Mode::ConfirmReset => "Click Reset? again for defaults.",
        };
        let mut width = 304.;
        if self.mode != Mode::Edit {
            add(253., 88., 55., Cancel, "Cancel");
            width = 246.;
            if let Mode::Bind(Slot::Button(_) | Slot::Movement(_) | Slot::Tilt(_)) = self.mode {
                add(203., 88., 47., Clear, "Clear");
                width = 196.;
            }
        }
        add(4., 88., width, Label, self.error.unwrap_or(hint));
        widgets
    }

    pub(super) unsafe fn scene(
        &self,
        gles: &mut dyn GLES,
        viewport: Viewport,
        context_token: usize,
    ) -> OverlayScene {
        let layout = Layout::new(viewport, self.bottom);
        let mut scene = OverlayScene::new(context_token);
        let s = layout.scale;
        let mut draw = |Rect(x, y, w, h): Rect, fill: Color, text: &str, ink: Color| {
            scene.rect(x * s, y * s, w * s, h * s, fill);
            if !text.is_empty() {
                let font = (h * 0.62).min((w - 3.) / (text.chars().count() as f32 * 0.62));
                let left = x + (w - text.chars().count() as f32 * font * 0.60) * 0.5;
                scene.text(
                    gles,
                    text,
                    left * s,
                    (y + (h - font) * 0.5) * s,
                    font * s,
                    ink,
                );
            }
        };
        let outline = |active| if active { GOLD } else { MINT };
        let (center, r, grip) = layout.area(self.profile.look);
        let (x, y) = (center.0 - r, center.1 - r);
        for edge in [
            Rect(x, y, 2. * r, 1.5),
            Rect(x, y + 2. * r, 2. * r, 1.5),
            Rect(x, y, 1.5, 2. * r),
            Rect(x + 2. * r, y, 1.5, 2. * r),
        ] {
            draw(edge, MINT, "", WHITE);
        }
        let key = self.profile.capture.label();
        draw(
            Rect::centered(center, 2. * r, 18.),
            PANEL,
            &format!("Look {key}"),
            outline(self.mode == Mode::Bind(Slot::Capture)),
        );
        draw(grip, MINT, "+", PANEL);

        let ((x, y), r, grip) = layout.area(self.profile.stick);
        for i in 0..48 {
            let (dy, dx) = (std::f32::consts::TAU * i as f32 / 48.).sin_cos();
            draw(
                Rect::centered((x + r * dx, y + r * dy), 2.5, 2.5),
                MINT,
                "",
                WHITE,
            );
        }
        for (i, rect) in layout
            .stick_keys(self.profile.stick)
            .into_iter()
            .enumerate()
        {
            let slot = Slot::Movement(i);
            let label = self.binding(slot).map_or_else(|| "-".into(), |i| i.label());
            draw(rect, PANEL, &label, outline(self.mode == Mode::Bind(slot)));
        }
        draw(grip, MINT, "+", PANEL);

        let mut marker = |point, label: &str, active| {
            let rect = layout.marker(point);
            draw(rect, outline(active), "", WHITE);
            draw(
                Rect::centered((point.0 * layout.width, point.1 * layout.height), 33., 21.),
                PANEL,
                label,
                WHITE,
            );
        };
        for (i, button) in self.profile.buttons.iter().enumerate() {
            marker(
                button.position,
                &button.input.label(),
                self.mode == Mode::Bind(Slot::Button(i)),
            );
        }
        if let Mode::Bind(Slot::New(point)) = self.mode {
            marker(point, "?", true);
        }

        draw(layout.panel, PANEL, "", WHITE);
        for (rect, action, text) in self.widgets(&layout) {
            let (fill, ink) = match action {
                Action::Label => (
                    PANEL,
                    if self.error == Some(text.as_str()) {
                        GOLD
                    } else {
                        WHITE
                    },
                ),
                Action::Add if self.mode != Mode::Place => (MINT, PANEL),
                Action::Add | Action::Clear => (GOLD, PANEL),
                Action::Bind(slot) if self.mode == Mode::Bind(slot) => (GOLD, PANEL),
                Action::Defaults if self.mode == Mode::ConfirmReset => (GOLD, PANEL),
                _ => (CHIP, WHITE),
            };
            draw(rect, fill, &text, ink);
        }
        scene
    }
}

#[cfg(test)]
mod tests {
    use super::super::Scancode;
    use super::*;

    const VIEW: Viewport = (15, 31, 960, 640);
    const LEFT: Input = Input::Mouse(MouseButton::Left);

    fn at((x, y): Point) -> Point {
        (
            VIEW.0 as f32 + x * VIEW.2 as f32,
            VIEW.1 as f32 + y * VIEW.3 as f32,
        )
    }

    fn click(editor: &mut Editor, pos: Point) {
        editor.input(LEFT, true, pos, VIEW);
        editor.input(LEFT, false, pos, VIEW);
    }

    fn tool(editor: &mut Editor, action: Action) {
        let layout = Layout::new(VIEW, editor.bottom);
        let widgets = editor.widgets(&layout);
        let (Rect(x, y, w, h), _, _) = widgets.into_iter().find(|(_, a, _)| *a == action).unwrap();
        click(editor, at(layout.normalized((x + w / 2., y + h / 2.))));
    }

    #[test]
    fn place_over_joystick_rebind_drag_and_delete() {
        let mut editor = Editor::new(Profile::default());
        let start = editor.profile.stick.center;
        tool(&mut editor, Action::Add);
        click(&mut editor, at(start));
        editor.input(Input::Key(Scancode::W), true, (0., 0.), VIEW);
        assert!(editor.error.is_some());
        assert!(editor.profile.buttons.is_empty());
        editor.input(Input::Key(Scancode::K), true, (0., 0.), VIEW);

        click(&mut editor, at(start));
        click(&mut editor, at((0.5, 0.5)));
        assert_eq!(editor.profile.buttons[0].input, LEFT);

        let end = (0.52, 0.85);
        editor.input(LEFT, true, at(start), VIEW);
        editor.motion(at(end), VIEW);
        editor.input(LEFT, false, at(end), VIEW);
        assert!(editor.mode == Mode::Edit);
        let p = editor.profile.buttons[0].position;
        assert!((p.0 - end.0).abs() < 1e-5 && (p.1 - end.1).abs() < 1e-5);
        assert_eq!(editor.profile.stick.center, start);
        click(&mut editor, at(end));
        tool(&mut editor, Action::Clear);
        assert!(editor.profile.buttons.is_empty());
    }

    #[test]
    fn toolbar_rebinds_and_restores_only_after_confirmation() {
        let mut editor = Editor::new(Profile::default());
        tool(&mut editor, Action::Dock);
        click(&mut editor, at((0.5, 0.1)));
        let key = Input::Key(Scancode::J);
        editor.input(key, true, (0., 0.), VIEW);
        assert_eq!(editor.profile.buttons[0].input, key);
        tool(&mut editor, Action::Bind(Slot::Movement(0)));
        tool(&mut editor, Action::Clear);
        tool(&mut editor, Action::Bind(Slot::Tilt(2)));
        editor.input(Input::Key(Scancode::W), true, (0., 0.), VIEW);
        assert_eq!(editor.profile.tilt[2], Some(Input::Key(Scancode::W)));
        tool(&mut editor, Action::Bind(Slot::Capture));
        let toggle = Input::Mouse(MouseButton::Middle);
        editor.input(toggle, true, (0., 0.), VIEW);
        assert_eq!(editor.profile.capture, toggle);

        for _ in 0..50 {
            tool(&mut editor, Action::Speed(1));
            tool(&mut editor, Action::Strength(-1));
        }
        assert_eq!(editor.profile.look_speed, 4.);
        assert_eq!(editor.profile.tilt_strength, 0.1);
        tool(&mut editor, Action::Defaults);
        assert_eq!(editor.profile.buttons.len(), 1);
        tool(&mut editor, Action::Defaults);
        assert!(editor.profile.buttons.is_empty());
        assert_eq!(editor.profile, Profile::default());
    }

    #[test]
    fn on_screen_key_labels_arm_bindings_but_focus_loss_cancels_them() {
        let mut editor = Editor::new(Profile::default());
        let layout = Layout::new(VIEW, editor.bottom);
        let Rect(x, y, w, h) = layout.stick_keys(editor.profile.stick)[0];
        click(&mut editor, at(layout.normalized((x + w / 2., y + h / 2.))));
        assert!(editor.mode == Mode::Bind(Slot::Movement(0)));
        editor.cancel_drag();
        let center = editor.profile.look.center;
        click(&mut editor, at(center));
        assert!(editor.mode == Mode::Bind(Slot::Capture));
        editor.input(Input::Key(Scancode::F1), true, (0., 0.), VIEW);
        assert!(editor.error.is_some());
        editor.cancel_drag();
        editor.input(Input::Key(Scancode::J), true, (0., 0.), VIEW);
        assert_eq!(editor.profile, Profile::default());
    }

    #[test]
    fn drag_resize_and_cancel_both_areas() {
        for stick in [true, false] {
            let mut editor = Editor::new(Profile::default());
            let area = |editor: &Editor| {
                if stick {
                    editor.profile.stick
                } else {
                    editor.profile.look
                }
            };
            let start = area(&editor);
            let end = if stick { (0.27, 0.6) } else { (0.70, 0.6) };
            editor.input(LEFT, true, at(start.center), VIEW);
            editor.input(LEFT, false, at(end), VIEW);
            let moved = area(&editor).center;
            assert!((moved.0 - end.0).abs() < 1e-5 && (moved.1 - end.1).abs() < 1e-5);
            let radii = start.radii(VIEW);
            let grip = at((moved.0 + radii.0, moved.1 + radii.1));
            editor.input(LEFT, true, grip, VIEW);
            editor.motion((grip.0 + 40., grip.1 + 40.), VIEW);
            let radius = area(&editor).radius;
            assert!(radius > start.radius);
            editor.cancel_drag();
            editor.input(LEFT, false, at((0., 0.)), VIEW);
            assert_eq!(area(&editor).radius, radius);
        }
    }
}
