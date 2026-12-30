/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Physical inputs and per-bundle desktop layouts.

use super::{MouseButton, Point, Scancode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub(super) const MAX_BUTTONS: usize = 32;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub(crate) enum Input {
    Key(Scancode),
    Mouse(MouseButton),
}

// SDL renames some keys at video initialization (e.g. Left Command on
// macOS, Left Windows on Windows). Use stable names across desktop hosts.
const NAMES: &[(&str, Input)] = &[
    ("LMB", Input::Mouse(MouseButton::Left)),
    ("MMB", Input::Mouse(MouseButton::Middle)),
    ("RMB", Input::Mouse(MouseButton::Right)),
    ("X1", Input::Mouse(MouseButton::X1)),
    ("X2", Input::Mouse(MouseButton::X2)),
    ("Left GUI", Input::Key(Scancode::LGui)),
    ("Right GUI", Input::Key(Scancode::RGui)),
    ("Left Alt", Input::Key(Scancode::LAlt)),
    ("Right Alt", Input::Key(Scancode::RAlt)),
    ("Application", Input::Key(Scancode::Application)),
    ("Menu", Input::Key(Scancode::Menu)),
    ("Return2", Input::Key(Scancode::Return2)),
    ("NonUSBackslash", Input::Key(Scancode::NonUsBackslash)),
    ("NonUSHash", Input::Key(Scancode::NonUsHash)),
];

impl Input {
    fn name(self) -> &'static str {
        if let Some((name, _)) = NAMES.iter().find(|(_, input)| *input == self) {
            return name;
        }
        match self {
            Self::Key(key) => key.name(),
            Self::Mouse(_) => "",
        }
    }

    pub(super) fn label(self) -> String {
        self.name().into()
    }

    pub(super) fn reserved(self) -> bool {
        use Scancode::*;
        matches!(self, Self::Key(F1 | F2 | F3 | F6 | F7 | F11 | F12 | Escape))
            || self.name().is_empty()
    }
}

impl From<Input> for String {
    fn from(input: Input) -> Self {
        input.label()
    }
}

impl TryFrom<String> for Input {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        if let Some((_, input)) = NAMES.iter().find(|(label, _)| *label == name) {
            return Ok(*input);
        }
        // Scancode::from_name unwraps on codes newer than rust-sdl2.
        // Only convert an enum returned by SDL, never a user-supplied int.
        let name = std::ffi::CString::new(name).map_err(|_| "invalid scancode")?;
        // SAFETY: name is a live, NUL-terminated string for the whole call.
        let code = unsafe { sdl2::sys::SDL_GetScancodeFromName(name.as_ptr()) };
        Scancode::from_i32(code as i32)
            .map(Self::Key)
            .ok_or("unknown scancode")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Button {
    pub(super) input: Input,
    pub(super) position: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Area {
    pub(super) center: Point,
    /// Fraction of the shorter viewport side.
    pub(super) radius: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Profile {
    pub(super) buttons: Vec<Button>,
    pub(super) stick: Area,
    pub(super) look: Area,
    /// Both direction arrays are ordered up, left, down, right.
    pub(super) movement: [Option<Input>; 4],
    pub(super) tilt: [Option<Input>; 4],
    pub(super) capture: Input,
    pub(super) look_speed: f32,
    pub(super) tilt_strength: f32,
}

impl Default for Profile {
    fn default() -> Self {
        use Scancode::*;
        Self {
            buttons: Vec::new(),
            stick: Area {
                center: (0.20, 0.72),
                radius: 0.14,
            },
            look: Area {
                center: (0.72, 0.46),
                radius: 0.18,
            },
            movement: [W, A, S, D].map(|key| Some(Input::Key(key))),
            tilt: [Up, Left, Down, Right].map(|key| Some(Input::Key(key))),
            capture: Input::Key(F8),
            look_speed: 1.0,
            tilt_strength: 1.0,
        }
    }
}

fn profile_path(base: &Path, app_id: &str) -> PathBuf {
    // The prefix keeps common bundle IDs readable. The digest preserves
    // differences even on case-insensitive filesystems and after filtering.
    let label: String = app_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        .take(64)
        .collect();
    base.join("HyperHLE_controls")
        .join(format!("game-{label}-{:x}.json", Sha256::digest(app_id)))
}

impl Profile {
    fn inputs(&self) -> impl Iterator<Item = Input> + '_ {
        self.movement
            .into_iter()
            .chain(self.tilt)
            .flatten()
            .chain([self.capture])
            .chain(self.buttons.iter().map(|button| button.input))
    }

    pub(super) fn uses(&self, input: Input) -> bool {
        self.inputs().any(|i| i == input)
    }

    /// Put the stick into a rectangle on a screen of the given size.
    pub(super) fn set_stick(&mut self, rect: (f32, f32, f32, f32), screen: (u32, u32)) {
        let (x, y, w, h) = rect;
        let (width, height) = (screen.0 as f32, screen.1 as f32);
        let old = self.stick;
        self.stick = Area {
            center: ((x + w / 2.0) / width, (y + h / 2.0) / height),
            radius: w.min(h) / 2.0 / width.min(height),
        };
        if !self.valid() {
            self.stick = old;
        }
    }

    fn valid(&self) -> bool {
        let point = |(x, y)| (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y);
        let mut seen = HashSet::new();
        self.buttons.len() <= MAX_BUTTONS
            && self.buttons.iter().all(|button| point(button.position))
            && [self.stick, self.look]
                .iter()
                .all(|area| point(area.center) && (0.04..=0.4).contains(&area.radius))
            && (0.1..=4.0).contains(&self.look_speed)
            && (0.1..=1.0).contains(&self.tilt_strength)
            && self.inputs().all(|i| !i.reserved() && seen.insert(i))
    }

    pub(super) fn load(app_id: &str) -> Option<Self> {
        Self::load_from(&profile_path(
            crate::paths::user_data_base_path().as_ref(),
            app_id,
        ))
    }

    fn load_from(path: &Path) -> Option<Self> {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .filter(Self::valid)
    }

    pub(super) fn save(&self, app_id: &str) -> io::Result<()> {
        self.save_to(&profile_path(
            crate::paths::user_data_base_path().as_ref(),
            app_id,
        ))
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        if !self.valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid controls",
            ));
        }
        let json = serde_json::to_vec_pretty(self)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&temp)?;
        let result = (|| {
            file.write_all(&json)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_round_trip_by_physical_name() {
        assert_eq!(Input::Key(Scancode::W).label(), "W");
        for &(_, input) in NAMES {
            assert_eq!(Input::try_from(input.label()), Ok(input));
        }
        for unknown in ["", "AudioRewind", "NotAKey", "W\0X", "999"] {
            assert!(Input::try_from(unknown.to_owned()).is_err());
        }
        assert!(Input::Mouse(MouseButton::Unknown).reserved());
    }

    #[test]
    fn stick_can_be_put_into_a_rectangle() {
        let mut profile = Profile::default();
        profile.set_stick((30.0, 200.0, 90.0, 96.0), (480, 320));
        assert_eq!(profile.stick.center, (75.0 / 480.0, 248.0 / 320.0));
        assert_eq!(profile.stick.radius, 45.0 / 320.0);
        // Not on the screen
        let old = profile.clone();
        profile.set_stick((900.0, 0.0, 90.0, 90.0), (480, 320));
        profile.set_stick((0.0, 0.0, 0.0, 0.0), (480, 320));
        assert_eq!(profile, old);
    }

    #[test]
    fn each_bundle_keeps_its_own_layout_and_settings() {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("hle-controls-{timestamp}"));
        fs::create_dir(&base).unwrap();
        let first = profile_path(&base, "../A:test");
        let second = profile_path(&base, "../a/test");
        assert_eq!(first.parent().unwrap(), base.join("HyperHLE_controls"));
        assert_ne!(first, second);
        let mut profile = Profile::default();
        profile.save_to(&first).unwrap();
        profile.movement[0] = None;
        profile.look_speed = 2.3;
        profile.tilt_strength = 0.7;
        profile.buttons.push(Button {
            input: Input::Mouse(MouseButton::Right),
            position: (1.0, 0.05),
        });
        profile.save_to(&first).unwrap();
        assert_eq!(Profile::load_from(&first).unwrap(), profile);
        assert_eq!(Profile::load_from(&second), None);
        profile.capture = Input::Key(Scancode::D);
        assert!(profile.save_to(&first).is_err());
        assert_eq!(Profile::load_from(&first).unwrap().look_speed, 2.3);
        fs::write(&first, "{").unwrap();
        assert_eq!(Profile::load_from(&first), None);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn invalid_values_fall_back_without_activating_conflicting_keys() {
        let mut profile = Profile::default();
        assert!(profile.uses(Input::Key(Scancode::W)));
        assert!(profile.uses(Input::Key(Scancode::F8)));
        profile.stick.radius = -0.2;
        assert!(!profile.valid());
        profile.stick.radius = 0.1;
        profile.look.center.0 = f32::NAN;
        assert!(!profile.valid());
        profile.look.center.0 = 0.5;
        profile.tilt[0] = Some(Input::Key(Scancode::F1));
        assert!(!profile.valid());
        profile.tilt[0] = Some(Input::Key(Scancode::A));
        assert!(!profile.valid());
    }
}
