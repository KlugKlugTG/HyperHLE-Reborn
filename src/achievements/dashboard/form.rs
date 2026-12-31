/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Forms: what is typed or chosen, and what is sent of it.

use super::super::password;
use super::super::sync::{self, Error};
use super::items::Style;
use super::{pictures, Request};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    Text,
    Password,
    /// Several lines.
    Area,
    /// The value is empty or not.
    Switch,
    /// Values, and how they are shown.
    Choice(Vec<(String, String)>),
    /// The one in [pictures::chosen], if the value isn't empty.
    Photo,
}

/// How a value is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum As {
    #[default]
    Text,
    Number,
    /// The text is JSON.
    Json,
    /// The text is an object whose entries are sent.
    Entries,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Field {
    pub name: &'static str,
    pub label: String,
    pub kind: Kind,
    pub value: String,
    /// Shown in gray while it's empty.
    pub hint: String,
    /// In letters.
    pub most: usize,
    pub sent: As,
    /// Not sent if it's empty.
    pub is_optional: bool,
}

impl Field {
    pub(super) fn new(name: &'static str, label: impl Into<String>, kind: Kind) -> Self {
        Field {
            name,
            label: label.into(),
            kind,
            value: String::new(),
            hint: String::new(),
            most: 1000,
            sent: As::Text,
            is_optional: false,
        }
    }
    pub(super) fn value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self
    }
    /// Some only have a hint inside, and no label beside them.
    fn name_to_read(&self) -> &str {
        match self.label.as_str() {
            "" => &self.hint,
            label => label,
        }
    }
    pub(super) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }
    pub(super) fn most(mut self, most: usize) -> Self {
        self.most = most;
        self
    }
    pub(super) fn sent(mut self, sent: As) -> Self {
        self.sent = sent;
        self
    }
    pub(super) fn optional(mut self) -> Self {
        self.is_optional = true;
        self
    }
    /// The first value is chosen.
    pub(super) fn choice(
        name: &'static str,
        label: impl Into<String>,
        options: Vec<(String, String)>,
    ) -> Self {
        let value = options.first().map_or("", |option| &option.0).to_string();
        Self::new(name, label, Kind::Choice(options)).value(value)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Form {
    pub title: String,
    pub note: String,
    pub fields: Vec<Field>,
    pub button: String,
    pub style: Style,
    /// The values of the fields are added to its body.
    pub request: Request,
}

const DOT: char = '•';

/// What is shown of a value.
pub(super) fn shown(field: &Field) -> String {
    match &field.kind {
        Kind::Password => field.value.chars().map(|_| DOT).collect(),
        Kind::Choice(options) => options
            .iter()
            .find(|(value, _)| *value == field.value)
            .map(|(_, shown)| shown.clone())
            .unwrap_or_default(),
        _ => field.value.clone(),
    }
}
/// Finds the same letter in what is shown, and the other way around.
pub(super) fn to_shown(field: &Field, at: usize) -> usize {
    match field.kind {
        Kind::Password => field.value[..at].chars().count() * DOT.len_utf8(),
        _ => at,
    }
}
pub(super) fn from_shown(field: &Field, at: usize) -> usize {
    match field.kind {
        Kind::Password => {
            let letters = at / DOT.len_utf8();
            let mut ends = field.value.char_indices().map(|(at, _)| at);
            ends.nth(letters).unwrap_or(field.value.len())
        }
        _ => at,
    }
}

/// What a key does with a field.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Text(String),
    Backspace,
    Delete,
    Return,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

/// Changes a text at the cursor. Returns the new place of the cursor, or None
/// if the key ends the field.
pub(super) fn edit(field: &mut Field, cursor: usize, key: Key) -> Option<usize> {
    let mut cursor = cursor.min(field.value.len());
    while !field.value.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let text = &mut field.value;
    let is_area = field.kind == Kind::Area;
    let before = |text: &str| text[..cursor].char_indices().next_back().map(|(at, _)| at);
    let after = |text: &str| text[cursor..].chars().next().map(|c| cursor + c.len_utf8());
    let line_start = |text: &str, at: usize| text[..at].rfind('\n').map_or(0, |at| at + 1);
    let line_end = |text: &str, at: usize| text[at..].find('\n').map_or(text.len(), |end| at + end);
    Some(match key {
        Key::Text(typed) => {
            let room = field.most.saturating_sub(text.chars().count());
            let typed: String = typed
                .chars()
                .filter(|c| !c.is_control() || (is_area && *c == '\n'))
                .take(room)
                .collect();
            text.insert_str(cursor, &typed);
            cursor + typed.len()
        }
        Key::Return if is_area => return edit(field, cursor, Key::Text("\n".to_string())),
        Key::Return => return None,
        Key::Backspace => match before(text) {
            Some(at) => {
                text.remove(at);
                at
            }
            None => cursor,
        },
        Key::Delete => {
            if cursor < text.len() {
                text.remove(cursor);
            }
            cursor
        }
        Key::Left => before(text).unwrap_or(0),
        Key::Right => after(text).unwrap_or(cursor),
        Key::Home => line_start(text, cursor),
        Key::End => line_end(text, cursor),
        Key::Up | Key::Down if !is_area => cursor,
        Key::Up | Key::Down => {
            let start = line_start(text, cursor);
            let column = text[start..cursor].chars().count();
            let to = if key == Key::Up {
                if start == 0 {
                    return Some(0);
                }
                line_start(text, start - 1)
            } else {
                let end = line_end(text, cursor);
                if end == text.len() {
                    return Some(end);
                }
                end + 1
            };
            let end = line_end(text, to);
            let mut letters = text[to..end].char_indices().map(|(at, _)| to + at);
            letters.nth(column).unwrap_or(end)
        }
    })
}

/// Sends a form. This takes a while, so it's not for the thread of the game.
pub(super) fn send(form: &Form) -> Result<Value, Error> {
    let refuse = |text: &str| Err(Error::refused(text));
    let mut body = match &form.request.body {
        Value::Null => json!({}),
        body => body.clone(),
    };
    let value = |name: &str| {
        let field = form.fields.iter().find(|field| field.name == name);
        field.map(|field| field.value.as_str())
    };
    for field in &form.fields {
        if field.is_optional && field.value.is_empty() {
            continue;
        }
        let text = field.value.as_str();
        if text.trim().is_empty() && field.kind == Kind::Text {
            return Err(Error::missing(field.name_to_read()));
        }
        match field.name {
            // Only a key that is made from it is sent.
            "password" => {
                let name = match value("username") {
                    Some(name) => name.trim().to_string(),
                    None => sync::account().map_or(String::new(), |account| account.user_name),
                };
                body["key"] = password::key_for(&name, text)?.into();
            }
            "new_password" => {
                if value("again") != Some(text) {
                    return Err(Error::Mismatch);
                }
                if text.chars().count() < 10 {
                    return Err(Error::TooShort);
                }
                let (salt, key) = password::new_key(text)?;
                let is_change = form.request.path == "/v1/account/password";
                let names = if is_change {
                    ["new_salt", "new_key"]
                } else {
                    ["salt", "key"]
                };
                body[names[0]] = salt.into();
                body[names[1]] = key.into();
            }
            "again" => (),
            name => {
                body[name] = match (&field.kind, field.sent) {
                    (Kind::Switch, _) => (!text.is_empty()).into(),
                    (Kind::Photo, _) => {
                        let Some(photo) = pictures::chosen() else {
                            if !field.is_optional {
                                return Err(Error::missing(field.name_to_read()));
                            }
                            continue;
                        };
                        let is_avatar = name == "avatar";
                        let side = if is_avatar { 256 } else { 1600 };
                        let photo = pictures::shrink(&photo, side, is_avatar);
                        let Some(bytes) = pictures::encode(&photo) else {
                            return refuse("This picture can't be used");
                        };
                        // This is all that such a form is for.
                        if is_avatar {
                            return sync::upload(form.request.method, &form.request.path, bytes);
                        }
                        sync::upload("POST", "/v1/images", bytes)?["id"].clone()
                    }
                    (_, As::Text) => match field.kind {
                        Kind::Text => text.trim().into(),
                        _ => text.into(),
                    },
                    (_, As::Number) => match text.trim().parse::<i64>() {
                        Ok(number) => number.into(),
                        Err(_) => return Err(Error::missing(field.name_to_read())),
                    },
                    (_, As::Json | As::Entries) => {
                        let Ok(data) = serde_json::from_str::<Value>(text) else {
                            return refuse("This isn't JSON");
                        };
                        if let (As::Entries, Value::Object(entries)) = (field.sent, &data) {
                            for (name, value) in entries {
                                body[name] = value.clone();
                            }
                            continue;
                        }
                        data
                    }
                };
            }
        }
    }
    let Request {
        method,
        path,
        is_open,
        ..
    } = &form.request;
    if *is_open {
        sync::ask_openly(method, path, body)
    } else {
        sync::ask(method, path, Some(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_which_field_is_missing() {
        let field = Field::new("title", "", Kind::Text).hint("Title");
        assert_eq!(field.name_to_read(), "Title");
        let field = Field::new("title", "Name", Kind::Text).hint("Title");
        assert_eq!(field.name_to_read(), "Name");
    }

    #[test]
    fn keys_change_the_text() {
        let mut field = Field::new("text", "", Kind::Area).most(20);
        let mut cursor = 0;
        let mut press = |field: &mut Field, key: Key| {
            cursor = edit(field, cursor, key).unwrap();
            cursor
        };
        press(&mut field, Key::Text("Grüße".to_string()));
        press(&mut field, Key::Return);
        press(&mut field, Key::Text("an alle\u{7}".to_string()));
        assert_eq!(field.value, "Grüße\nan alle");
        press(&mut field, Key::Home);
        press(&mut field, Key::Right);
        press(&mut field, Key::Right);
        // To the third letter of the line above.
        assert_eq!(press(&mut field, Key::Up), 2);
        press(&mut field, Key::Delete);
        press(&mut field, Key::Backspace);
        assert_eq!(field.value, "Gße\nan alle");
        assert_eq!(press(&mut field, Key::Up), 0);
        press(&mut field, Key::Down);
        press(&mut field, Key::End);
        assert_eq!(press(&mut field, Key::Down), field.value.len());
        press(&mut field, Key::Text("x".repeat(50)));
        assert_eq!(field.value.chars().count(), 20);

        field.kind = Kind::Text;
        assert_eq!(edit(&mut field, 3, Key::Return), None);
        let end = field.value.len();
        assert_eq!(edit(&mut field, 1000, Key::Right), Some(end));
    }

    #[test]
    fn passwords_are_hidden() {
        let field = Field::new("password", "", Kind::Password).value("pässword");
        assert_eq!(shown(&field), "••••••••");
        let after = "pä".len();
        assert_eq!(to_shown(&field, after), "••".len());
        assert_eq!(from_shown(&field, "••".len()), after);
        assert_eq!(from_shown(&field, "••••••••".len()), field.value.len());
    }
}
