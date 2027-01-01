/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The order of the apps on the home screen, and the folders they are in.
//!
//! This is the counterpart to SpringBoard's `IconState.plist`, where a list of
//! icons has bundle identifiers for apps, and dictionaries with a
//! `displayName` and lists of their own for folders. Folders can't be nested.
//! We name apps by their files, as there can be several versions of an app.

use crate::paths;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// As many apps as fit in an open folder: three rows of four, like on iOS 4 to
/// iOS 6.
pub(super) const FOLDER_CAPACITY: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Item {
    App(String),
    Folder { name: String, apps: Vec<String> },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Arrangement {
    pub(super) items: Vec<Item>,
}

/// What a saved arrangement calls an app: its path in the apps directory.
pub(super) fn app_key(apps_dir: &Path, app: &Path) -> String {
    let path = app.strip_prefix(apps_dir).unwrap_or(app);
    let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
    parts.join("/")
}

fn file() -> PathBuf {
    paths::user_data_base_path().join(paths::HOME_SCREEN_FILE)
}

impl Arrangement {
    /// Empty if the user has never moved anything.
    pub(super) fn load() -> Self {
        let text = match std::fs::read_to_string(file()) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(error) => {
                log!("Warning: couldn't read the home screen's layout: {error}");
                return Self::default();
            }
        };
        serde_json::from_str(&text).unwrap_or_else(|error| {
            log!("Warning: ignoring the home screen's layout: {error}");
            Self::default()
        })
    }

    pub(super) fn save(&self) {
        let json = serde_json::to_string_pretty(self).unwrap();
        if let Err(error) = std::fs::write(file(), json) {
            log!("Warning: couldn't save the home screen's layout: {error}");
        }
    }

    /// Leave out the apps that are gone, and put new ones at the end, in the
    /// order of `apps`.
    pub(super) fn update(&mut self, apps: &[String]) {
        let mut new = apps.to_vec();
        let mut take = |key: &String| {
            let index = new.iter().position(|app| app == key);
            index.map(|index| new.remove(index)).is_some()
        };
        self.items.retain_mut(|item| match item {
            Item::App(key) => take(key),
            Item::Folder { apps, .. } => {
                apps.retain(&mut take);
                !apps.is_empty()
            }
        });
        self.items.extend(new.into_iter().map(Item::App));
    }

    /// Move an item so that it ends up at the index `to`.
    pub(super) fn move_item(&mut self, from: usize, to: usize) {
        let item = self.items.remove(from);
        self.items.insert(to.min(self.items.len()), item);
    }

    /// Whether [Self::put_together] would do something.
    pub(super) fn can_put_together(&self, app: usize, target: usize) -> bool {
        app != target
            && matches!(self.items.get(app), Some(Item::App(_)))
            && match self.items.get(target) {
                Some(Item::App(_)) => true,
                Some(Item::Folder { apps, .. }) => apps.len() < FOLDER_CAPACITY,
                None => false,
            }
    }

    /// Drop an app onto a folder, or onto another app to make a new folder
    /// called `name`. Returns the index of the folder.
    pub(super) fn put_together(&mut self, app: usize, target: usize, name: &str) -> Option<usize> {
        if !self.can_put_together(app, target) {
            return None;
        }
        let Item::App(key) = self.items.remove(app) else {
            unreachable!();
        };
        let target = if app < target { target - 1 } else { target };
        match &mut self.items[target] {
            Item::Folder { apps, .. } => apps.push(key),
            item => {
                let Item::App(first) = item else {
                    unreachable!();
                };
                let apps = vec![std::mem::take(first), key];
                let name = name.to_string();
                *item = Item::Folder { name, apps };
            }
        }
        Some(target)
    }

    /// Take an app out of a folder and put it at the index `to`. The folder
    /// goes away with its last app. Returns the final index of the app.
    pub(super) fn take_out(&mut self, folder: usize, index: usize, to: usize) -> Option<usize> {
        let Some(Item::Folder { apps, .. }) = self.items.get_mut(folder) else {
            return None;
        };
        if index >= apps.len() {
            return None;
        }
        let key = apps.remove(index);
        let mut to = to;
        if apps.is_empty() {
            self.items.remove(folder);
            if folder < to {
                to -= 1;
            }
        }
        let to = to.min(self.items.len());
        self.items.insert(to, Item::App(key));
        Some(to)
    }

    pub(super) fn move_in_folder(&mut self, folder: usize, from: usize, to: usize) {
        if let Some(Item::Folder { apps, .. }) = self.items.get_mut(folder) {
            let key = apps.remove(from);
            apps.insert(to.min(apps.len()), key);
        }
    }

    /// Folders can't have an empty name, so this does nothing then.
    pub(super) fn rename(&mut self, folder: usize, new_name: &str) {
        if let Some(Item::Folder { name, .. }) = self.items.get_mut(folder) {
            let new_name = new_name.trim();
            if !new_name.is_empty() {
                *name = new_name.to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(names: &str) -> Vec<String> {
        names.chars().map(String::from).collect()
    }
    fn app(name: &str) -> Item {
        Item::App(name.to_string())
    }
    fn folder(name: &str, apps: &str) -> Item {
        let (name, apps) = (name.to_string(), keys(apps));
        Item::Folder { name, apps }
    }
    fn apps(names: &str) -> Arrangement {
        let mut arrangement = Arrangement::default();
        arrangement.update(&keys(names));
        arrangement
    }

    #[test]
    fn keys_are_relative_to_the_apps_directory() {
        let dir = Path::new("base").join("apps");
        assert_eq!(app_key(&dir, &dir.join("a.ipa")), "a.ipa");
        assert_eq!(app_key(&dir, &dir.join("b").join("a.ipa")), "b/a.ipa");
    }

    #[test]
    fn new_apps_go_to_the_end_and_missing_ones_go_away() {
        let mut arrangement = apps("abc");
        arrangement.move_item(2, 0);
        assert_eq!(arrangement.items, [app("c"), app("a"), app("b")]);
        arrangement.update(&keys("0bcd"));
        assert_eq!(arrangement.items, [app("c"), app("b"), app("0"), app("d")]);
        arrangement.items = vec![folder("x", "ab"), folder("y", "c")];
        arrangement.update(&keys("bd"));
        assert_eq!(arrangement.items, [folder("x", "b"), app("d")]);
    }

    #[test]
    fn apps_move_into_folders_and_out_again() {
        let mut arrangement = apps("abcd");
        assert_eq!(arrangement.put_together(0, 2, "New"), Some(1));
        assert_eq!(arrangement.items, [app("b"), folder("New", "ca"), app("d")]);
        // Folders can't be nested.
        assert_eq!(arrangement.put_together(1, 0, "New"), None);
        assert_eq!(arrangement.put_together(0, 0, "New"), None);
        assert_eq!(arrangement.put_together(2, 1, "New"), Some(1));
        assert_eq!(arrangement.items, [app("b"), folder("New", "cad")]);
        arrangement.move_in_folder(1, 0, 2);
        arrangement.rename(1, " Games ");
        arrangement.rename(1, " ");
        assert_eq!(arrangement.items, [app("b"), folder("Games", "adc")]);
        assert_eq!(arrangement.take_out(1, 1, 0), Some(0));
        assert_eq!(
            arrangement.items,
            [app("d"), app("b"), folder("Games", "ac")]
        );
        assert_eq!(arrangement.take_out(2, 0, 9), Some(3));
        // The last app takes the folder with it.
        assert_eq!(arrangement.take_out(2, 0, 3), Some(2));
        assert_eq!(arrangement.items, [app("d"), app("b"), app("c"), app("a")]);
    }

    #[test]
    fn folders_have_a_limited_capacity() {
        let mut arrangement = apps("abcdefghijklmn");
        for _ in 2..=FOLDER_CAPACITY {
            arrangement.put_together(1, 0, "").unwrap();
        }
        assert!(!arrangement.can_put_together(1, 0));
        assert_eq!(arrangement.put_together(1, 0, ""), None);
    }

    #[test]
    fn layouts_survive_saving() {
        let mut arrangement = apps("abc");
        arrangement.put_together(0, 1, "Spiele").unwrap();
        let json = serde_json::to_string(&arrangement).unwrap();
        assert_eq!(json, r#"[{"name":"Spiele","apps":["b","a"]},"c"]"#);
        assert_eq!(
            serde_json::from_str::<Arrangement>(&json).unwrap(),
            arrangement
        );
    }
}
