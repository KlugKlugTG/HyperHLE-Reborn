/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! What happens when something is tapped or typed.

use super::texts::{self, T};
use super::*;

impl Dashboard {
    pub(super) fn close(&mut self) {
        self.stop_editing();
        self.is_open = false;
        self.since = Some(Instant::now());
        self.touch = None;
        self.finished.extend(self.owner.take());
        DIRTY.store(true, Ordering::Relaxed);
    }

    /// After the stack has changed.
    pub(super) fn show_page(&mut self) {
        self.scroll = 0.0;
        self.speed = 0.0;
        self.stop_editing();
        let now = Instant::now();
        let memory = self.memory();
        let old = now.checked_sub(FRESH);
        memory.newer_than = memory.newer_than.max(old);
        self.make_stale();
    }

    /// Lets the page that is shown move away, to the left (1) or the right.
    fn push_away(&mut self, direction: f32) {
        self.leave_nothing();
        if self.fixed.is_empty() {
            return;
        }
        let mut tiles = vec![self.fixed.remove(0)];
        tiles.append(&mut self.rows);
        self.leaving = Some((Instant::now(), direction, tiles, self.scroll));
    }

    fn go(&mut self, page: Page) {
        self.push_away(1.0);
        let scroll = self.scroll;
        self.scrolls.push(scroll);
        self.stack.push(page);
        self.show_page();
    }

    fn go_back(&mut self) {
        if self.stack.len() <= 1 {
            self.close();
            return;
        }
        self.push_away(-1.0);
        self.stack.pop();
        let scroll = self.scrolls.pop().unwrap_or(0.0);
        self.show_page();
        self.scroll = scroll;
    }

    /// Closes the form and its other pages.
    fn end_form(&mut self) {
        while self.stack.len() > 1
            && matches!(self.stack.last(), Some(Page::Form | Page::Choose(_)))
        {
            self.go_back();
        }
        self.memory().form = None;
        pictures::choose(None);
    }

    /// Asks for everything again.
    fn reload(&mut self) {
        self.memory().newer_than = Some(Instant::now());
        self.make_stale();
    }

    pub(super) fn tell(&mut self, title: impl Into<String>, text: impl Into<String>) {
        let sheet = Sheet {
            title: title.into(),
            text: text.into(),
            buttons: vec![("OK".to_string(), Style::Plain, Action::Dismiss)],
        };
        self.memory().sheet = Some(sheet);
        self.stop_editing();
        self.make_stale();
    }

    /// When someone has signed in or out, or another profile is active.
    pub(super) fn look_at_account(&mut self) {
        let account = sync::account();
        let memory = self.memory();
        if memory.account != account {
            let is_new = memory.account.is_none();
            memory.account = account;
            memory.answers.clear();
            memory.parts.clear();
            memory.folded.clear();
            pictures::forget();
            // What was wanted when signing in began.
            if is_new && self.stack.last() == Some(&Page::Account) && self.stack.len() > 1 {
                self.go_back();
            }
        }
        if let SignIn::Code { code, url } = sync::sign_in_state() {
            // The player only has to paste it there.
            if self.is_open && self.memory().copied != code {
                self.memory().copied.clone_from(&code);
                self.requests.push(Errand::Copy(code));
                self.requests.push(Errand::Url(url.to_string()));
            }
        }
    }

    // Questions for the server

    /// Asks for what a page needs, unless that is there already.
    pub(super) fn ask_server(&mut self, path: String) {
        let memory = self.memory();
        let answer = memory.answers.entry(path.clone()).or_default();
        let is_known = answer
            .asked
            .is_some_and(|asked| Some(asked) >= memory.newer_than);
        if answer.is_loading || is_known || cfg!(test) {
            return;
        }
        answer.is_loading = true;
        let asked = Instant::now();
        std::thread::spawn(move || {
            let result = if path == pages::SERVER {
                sync::ask_openly("GET", &path, Value::Null)
            } else {
                sync::ask("GET", &path, None)
            };
            let mut dashboard = dashboard();
            let is_done = dashboard.take_answer(&path, asked, result);
            dashboard.make_stale();
            drop(dashboard);
            if let Some(last) = is_done {
                let body = json!({ "until": last });
                if sync::ask("POST", "/v1/notifications/read", Some(body)).is_ok() {
                    sync::set_unread(0);
                    sync::changed();
                }
            }
        });
    }

    /// Returns the last notification if the player sees new ones now.
    fn take_answer(
        &mut self,
        path: &str,
        asked: Instant,
        result: Result<Value, Error>,
    ) -> Option<i64> {
        let is_seen = self.stack.last() == Some(&Page::Notifications);
        // Another account may be active by now, and this was for the old one.
        let answer = self.memory().answers.get_mut(path)?;
        answer.is_loading = false;
        answer.asked = Some(asked);
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                answer.error = Some(error);
                return None;
            }
        };
        answer.error = None;
        let unread = value["unread"]["notifications"].as_i64().unwrap_or(0);
        let last = value["notifications"][0]["id"].as_i64();
        answer.value = Some(value);
        last.filter(|_| is_seen && unread > 0 && path == "/v1/notifications")
    }

    /// Does something on the server.
    fn send(&mut self, request: Request) {
        let form = Form {
            title: String::new(),
            note: String::new(),
            fields: Vec::new(),
            button: String::new(),
            style: Style::Blue,
            request,
        };
        self.send_form(form);
    }
    fn send_form(&mut self, form: Form) {
        // One after the other: nothing is done twice by a second tap.
        if std::mem::replace(&mut self.memory().is_busy, true) {
            return;
        }
        self.make_stale();
        std::thread::spawn(move || {
            let result = form::send(&form);
            let mut dashboard = dashboard();
            dashboard.memory().is_busy = false;
            match result {
                Ok(answer) => dashboard.finish(form.request, &answer),
                Err(error) => dashboard.fail(form.request, error),
            }
            dashboard.make_stale();
        });
    }

    fn finish(&mut self, request: Request, answer: &Value) {
        let codes = || -> Vec<String> {
            let codes = answer["recovery_codes"].as_array().into_iter().flatten();
            codes
                .filter_map(|code| code.as_str().map(ToString::to_string))
                .collect()
        };
        let id = answer["id"].as_i64().unwrap_or_default();
        self.end_form();
        match request.then {
            Then::Reload => (),
            Then::Tell(title, text) => self.tell(title, text),
            Then::Leave => self.go_back(),
            Then::OpenPost => self.go(Page::Post(id)),
            Then::OpenChallenge => self.go(Page::Challenge(id)),
            Then::ShowCodes => self.go(Page::Codes(codes())),
            Then::Save => {
                let path = super::super::store::export_path(&super::super::database_path());
                let text = serde_json::to_string_pretty(answer).unwrap_or_default();
                let text = match std::fs::write(&path, text) {
                    Ok(()) => {
                        let path = path.display().to_string();
                        texts::format(super::super::language(), T::SavedTo, &[&path])
                    }
                    Err(error) => error.to_string(),
                };
                self.tell("", text);
            }
            Then::TryKey => {
                let key = answer["secret"].as_str().unwrap_or_default();
                let form = pages::key_form(super::super::language(), key);
                self.requests.push(Errand::Copy(key.to_string()));
                self.fill(form);
            }
            Then::ShowCode(text) => {
                let code = answer["code"].as_str().unwrap_or_default();
                self.go(Page::Codes(vec![code.to_string()]));
                self.tell("", text);
            }
            Then::SignedIn => {
                self.stack = vec![Page::Home];
                self.scrolls.clear();
                let codes = codes();
                if codes.is_empty() {
                    self.show_page();
                } else {
                    self.go(Page::Codes(codes));
                }
            }
            Then::SignOut => {
                std::thread::spawn(sync::sign_out);
                self.stack = vec![Page::Home];
                self.scrolls.clear();
                self.show_page();
                self.tell("", texts::say(T::Goodbye));
            }
            Then::Rename => {
                if let Some(name) = answer["username"].as_str() {
                    let account = sync::account();
                    if account.is_some_and(|account| account.user_name != name) {
                        sync::rename_account(name);
                        // It's the same account.
                        self.memory().account = sync::account();
                    }
                }
            }
            Then::Repeat(request) => {
                self.reload();
                if !request.path.is_empty() {
                    self.send(*request);
                }
                return;
            }
            Then::Invited | Then::ConnectGitHub | Then::ChooseServer => (),
        }
        self.reload();
    }

    fn fail(&mut self, request: Request, error: Error) {
        let language = super::super::language();
        match error.code() {
            "mfa_required" => {
                self.end_form();
                self.fill(pages::code_form(language, request));
            }
            "mfa_setup" => {
                self.end_form();
                self.go(Page::Security);
                self.tell("", texts::say(T::NeedsTwoFactors));
            }
            "code_required" => {
                let label = texts::text(language, T::Code);
                if let Some(form) = &mut self.memory().form {
                    if !form.fields.iter().any(|field| field.name == "code") {
                        form.fields.push(Field::new("code", label, Kind::Text));
                    }
                }
                self.tell("", texts::say(T::EnterCode));
            }
            _ => {
                let text = pages::explain(language, &error);
                self.tell("", text);
                self.reload();
            }
        }
    }

    // Forms

    pub(super) fn fill(&mut self, form: Form) {
        pictures::choose(None);
        // The first text can be typed at once.
        let first = form
            .fields
            .iter()
            .position(|field| matches!(field.kind, Kind::Text | Kind::Password | Kind::Area));
        let is_empty = first.is_some_and(|index| form.fields[index].value.is_empty());
        self.memory().form = Some(form);
        self.go(Page::Form);
        if let Some(first) = first.filter(|_| is_empty) {
            self.begin_editing(first);
        }
    }

    fn submit(&mut self) {
        self.stop_editing();
        let Some(form) = self.memory().form.clone() else {
            return;
        };
        let value = |name: &str| {
            let field = form.fields.iter().find(|field| field.name == name);
            field.map(|field| field.value.trim().to_string())
        };
        let purpose = match form.request.then {
            Then::Invited => Purpose::SignIn(value("invitation")),
            Then::ConnectGitHub => Purpose::Connect(value("password")),
            Then::ChooseServer => {
                let address = value("address").unwrap_or_default();
                match sync::choose_server(&address) {
                    Ok(()) => {
                        self.end_form();
                        self.memory().answers.clear();
                    }
                    Err(error) => self.tell("", error.to_string()),
                }
                return;
            }
            _ => return self.send_form(form),
        };
        self.end_form();
        sync::begin_sign_in(purpose);
        if self.stack.last() != Some(&Page::Account) {
            self.go(Page::Account);
        }
    }

    pub(super) fn set_photo(&mut self, photo: Picture) {
        let photo = pictures::shrink(&photo, 1600, false);
        let size = format!("{} × {}", photo.width, photo.height);
        pictures::choose(Some(photo));
        if let Some(form) = &mut self.memory().form {
            for field in &mut form.fields {
                if field.kind == Kind::Photo {
                    field.value.clone_from(&size);
                }
            }
        }
        wake();
        self.make_stale();
    }

    /// Lets the function change the field with this number.
    fn with_field<R>(&mut self, index: usize, f: impl FnOnce(&mut Field) -> R) -> Option<R> {
        let memory = self.memory();
        let text = match index {
            SEARCH => &mut memory.search,
            COMMENT => &mut memory.comment,
            _ => return Some(f(memory.form.as_mut()?.fields.get_mut(index)?)),
        };
        let mut field = pages::inline_field(super::super::language(), index, text);
        let result = f(&mut field);
        *text = field.value;
        Some(result)
    }

    fn begin_editing(&mut self, index: usize) {
        let end = self.with_field(index, |field| field.value.len());
        self.memory().editing = end.map(|end| (index, end));
        self.requests.push(Errand::Keyboard(true));
        self.make_stale();
    }
    pub(super) fn stop_editing(&mut self) {
        if self.memory().editing.take().is_some() {
            self.requests.push(Errand::Keyboard(false));
            self.make_stale();
        }
    }

    /// After a tap on a field.
    pub(super) fn place_cursor(&mut self, index: usize, width: f32, place: (f32, f32)) {
        let at = self.with_field(index, |field| items::letter_at(field, width, place));
        self.memory().editing = at.map(|at| (index, at));
        // So that no keyboard covers it.
        let action = Action::Edit(index);
        let is_it = |tile: &&Tile| tile.hits.iter().any(|(_, hit)| *hit == action);
        if let Some(tile) = self.rows.iter().find(is_it) {
            let line = (place.1 - 60.0).max(0.0);
            self.scroll = (tile.y - BAR - 12.0 + line).clamp(0.0, self.limit().max(0.0));
        }
        self.make_stale();
    }

    pub(super) fn edit(&mut self, key: Key) {
        let Some((index, cursor)) = self.memory().editing else {
            return;
        };
        let is_return = key == Key::Return;
        let next = self.with_field(index, |field| form::edit(field, cursor, key));
        let memory = self.memory();
        if index == SEARCH {
            memory.typed_at = Some(Instant::now());
        }
        match next.flatten() {
            Some(cursor) => memory.editing = Some((index, cursor)),
            None if is_return && index < SEARCH => {
                // To the next text, or that was all.
                let fields = memory.form.as_ref().map_or(&[][..], |form| &form.fields);
                let next = fields
                    .iter()
                    .enumerate()
                    .skip(index + 1)
                    .find(|(_, field)| !matches!(field.kind, Kind::Switch | Kind::Choice(_)))
                    .filter(|(_, field)| field.kind != Kind::Photo)
                    .map(|(index, _)| index);
                match next {
                    Some(next) => self.begin_editing(next),
                    None => self.submit(),
                }
            }
            None => self.stop_editing(),
        }
        self.make_stale();
    }

    // Actions

    pub(super) fn act(&mut self, action: Action) {
        if !matches!(action, Action::Edit(_)) {
            self.stop_editing();
        }
        if !matches!(action, Action::Ask(_)) {
            self.memory().sheet = None;
        }
        self.make_stale();
        match action {
            Action::Open(page) => self.go(page),
            Action::Replace(page) => {
                self.stack.pop();
                self.stack.push(page);
                self.show_page();
            }
            Action::Tab(page) => {
                self.stack = vec![page];
                self.scrolls.clear();
                self.show_page();
            }
            Action::Back => {
                if self.stack.last() == Some(&Page::Form) {
                    self.end_form();
                } else {
                    self.go_back();
                }
            }
            Action::Done => self.close(),
            Action::Toggle(_) | Action::Seconds => {
                let changed = with_store(|store| {
                    let mut settings = banner::Settings::load(store)?;
                    let flag = match action {
                        Action::Toggle(Switch::Banners) => &mut settings.enabled,
                        Action::Toggle(Switch::Sound) => &mut settings.sound,
                        Action::Toggle(Switch::Bottom) => &mut settings.at_bottom,
                        Action::Toggle(Switch::Posts) => &mut settings.posts,
                        _ => {
                            settings.seconds = match settings.seconds {
                                0..=2 => 4,
                                3..=4 => 6,
                                5..=6 => 10,
                                _ => 2,
                            };
                            &mut false
                        }
                    };
                    *flag = !*flag;
                    settings.save(store)?;
                    Ok(settings)
                });
                if let Some(settings) = changed {
                    banner::change(settings);
                }
            }
            Action::SelectProfile(id) => {
                sync::cancel_sign_in();
                with_store(|store| store.select_profile(id));
                sync::start();
                sync::changed();
            }
            Action::NewProfile => {
                sync::cancel_sign_in();
                with_store(|store| {
                    let count = store.profiles()?.len();
                    let id = store.create_profile(&format!("Player {}", count + 1))?;
                    store.select_profile(id)
                });
                sync::changed();
            }
            Action::GitHub => {
                self.memory().copied.clear();
                // How to go on is on that page.
                if self.stack.last() != Some(&Page::Account) {
                    self.go(Page::Account);
                }
                if sync::server().is_some() {
                    sync::begin_sign_in(Purpose::SignIn(None));
                }
            }
            Action::CancelSignIn => sync::cancel_sign_in(),
            Action::SignOut => {
                // It asks the server.
                std::thread::spawn(sync::sign_out);
            }
            Action::Synchronize => sync::start(),
            Action::Url(url) => self.requests.push(Errand::Url(url)),
            Action::Copy(text) => self.requests.push(Errand::Copy(text)),
            Action::BackUp => {
                let result = with_store(|store| Ok(store.backup()));
                if let Some(Err(error)) = result {
                    self.tell("", error);
                }
            }
            Action::Restore => {
                let backup = super::super::store::backup_path(&super::super::database_path());
                let result = with_store(|store| Ok(store.restore(&backup)));
                self.go_back();
                if let Some(Err(error)) = result {
                    self.tell("", error);
                } else {
                    super::super::settings_changed();
                    sync::changed();
                }
            }
            Action::Fill(form) => self.fill(*form),
            Action::Submit => self.submit(),
            Action::Edit(index) => {
                if self.memory().editing.is_none() {
                    self.begin_editing(index);
                }
            }
            Action::Flip(index) => {
                self.with_field(index, |field| {
                    field.value = match field.value.is_empty() {
                        true => "1".to_string(),
                        false => String::new(),
                    }
                });
            }
            Action::Pick(index, value) => {
                self.with_field(index, |field| field.value = value);
                self.go_back();
            }
            Action::ChoosePhoto => self.choose_photo(),
            Action::TakePhoto => CAPTURE.store(true, Ordering::Relaxed),
            Action::OpenPhoto => dialog::choose_photo(use_photo),
            Action::DropPhoto => {
                pictures::choose(None);
                if let Some(form) = &mut self.memory().form {
                    let fields = form.fields.iter_mut();
                    fields
                        .filter(|field| field.kind == Kind::Photo)
                        .for_each(|field| field.value.clear());
                }
            }
            Action::Ask(sheet) => self.memory().sheet = Some(*sheet),
            Action::Dismiss => (),
            Action::Send(request) => self.send(*request),
            Action::SendComment(post) => {
                let text = self.memory().comment.trim().to_string();
                if !text.is_empty() {
                    let path = format!("/v1/posts/{post}/comments");
                    self.send(Request::new("POST", path, json!({ "text": text })));
                    self.memory().comment.clear();
                }
            }
            Action::Vote(is_post, id, value) => self.vote(is_post, id, value),
            Action::Fold(id) => {
                let folded = &mut self.memory().folded;
                if !folded.remove(&id) {
                    folded.insert(id);
                }
            }
            Action::Filter(filters) => {
                self.memory().filters = *filters;
                self.speed = 0.0;
            }
            Action::Extend(path) => *self.memory().parts.entry(path).or_insert(1) += 1,
            Action::Reload => self.reload(),
        }
    }

    fn choose_photo(&mut self) {
        let mut buttons = Vec::new();
        if !super::super::current_game().is_empty() {
            let label = texts::say(T::PictureOfGame).to_string();
            buttons.push((label, Style::Plain, Action::TakePhoto));
        }
        if dialog::is_available() {
            let label = texts::say(T::ChooseFile).to_string();
            buttons.push((label, Style::Plain, Action::OpenPhoto));
        }
        if pictures::chosen().is_some() {
            let label = texts::say(T::RemovePicture).to_string();
            buttons.push((label, Style::Red, Action::DropPhoto));
        }
        let cancel = super::super::language().text(Text::Cancel).to_string();
        buttons.push((cancel, Style::Dark, Action::Dismiss));
        self.memory().sheet = Some(Sheet {
            title: texts::say(T::AddPhoto).to_string(),
            text: String::new(),
            buttons,
        });
    }

    /// Shows the vote at once, and tells the server.
    fn vote(&mut self, is_post: bool, id: i64, value: i64) {
        for answer in self.memory().answers.values_mut() {
            if let Some(answer) = &mut answer.value {
                set_vote(answer, is_post, id, value);
            }
        }
        let kind = if is_post { "posts" } else { "comments" };
        let path = format!("/v1/{kind}/{id}/vote");
        std::thread::spawn(move || {
            let body = json!({ "value": value });
            if let Err(error) = sync::ask("PUT", &path, Some(body)) {
                let mut dashboard = dashboard();
                dashboard.fail(Request::new("PUT", path, Value::Null), error);
            }
        });
    }
}

/// Changes a post or a comment wherever it is in an answer of the server.
fn set_vote(answer: &mut Value, is_post: bool, id: i64, value: i64) {
    match answer {
        Value::Array(list) => {
            for part in list {
                set_vote(part, is_post, id, value);
            }
        }
        Value::Object(entries) => {
            // Only posts have a title, and only comments have a parent.
            let kind = if is_post { "title" } else { "parent" };
            let is_it =
                entries.contains_key(kind) && entries.get("id").and_then(Value::as_i64) == Some(id);
            let number = |name: &str| entries.get(name).and_then(Value::as_i64);
            if let (true, Some(old), Some(score)) = (is_it, number("vote"), number("score")) {
                entries.insert("vote".to_string(), value.into());
                entries.insert("score".to_string(), (score - old + value).into());
                return;
            }
            for name in ["post", "comments"] {
                if let Some(part) = entries.get_mut(name) {
                    set_vote(part, is_post, id, value);
                }
            }
        }
        _ => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn votes_are_shown_at_once() {
        let mut answer = json!({
            "post": { "id": 1, "title": "One", "score": 5, "vote": 1 },
            "comments": [
                { "id": 1, "parent": null, "score": 0, "vote": 0 },
                { "id": 2, "parent": 1, "score": 3, "vote": 0 },
            ],
        });
        set_vote(&mut answer, true, 1, -1);
        assert_eq!(answer["post"]["score"], 3);
        assert_eq!(answer["post"]["vote"], -1);
        assert_eq!(answer["comments"][0]["score"], 0);
        set_vote(&mut answer, false, 2, 1);
        assert_eq!(answer["comments"][1]["score"], 4);
        set_vote(&mut answer, false, 2, 0);
        assert_eq!(answer["comments"][1]["score"], 3);
    }
}
