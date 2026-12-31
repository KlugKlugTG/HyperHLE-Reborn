/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! What is on the pages, as far as it comes from this device. The pages of the
//! server are in [super::online].

use super::super::banner::Settings;
use super::super::store::{self, backup_path, Achievement, Event, Provider, Score, Store};
use super::super::{current_game, database_path, sync, with_store};
use super::form::{Field, Form, Kind};
use super::icons::Icon;
use super::items::{Cell, Count, Face, Item, Left, Plate, Style};
use super::sync::{Error, SignIn};
use super::texts::{self, T};
use super::{
    admin, online, Action, Answer, Filters, Memory, Page, Period, Request, Sheet, Switch, Then,
};
use crate::environment::app_picker::localization::{Language, Text};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const HISTORY: u32 = 60;
const SCORES: u32 = 10;
const DAY: i64 = 24 * 60 * 60;
/// What anybody may know about the server.
pub(super) const SERVER: &str = "/v1/server";
/// How many rows the server sends at once.
const PART: usize = 30;

/// A page. What it shows instead when something is missing isn't an error, but
/// it ends the building in the same way.
pub(super) type Items = Result<Vec<Item>, Vec<Item>>;

pub(super) struct Built {
    pub title: String,
    pub is_felt: bool,
    /// On the right of the bar.
    pub button: Option<(String, Option<Icon>, Action)>,
    pub items: Vec<Item>,
}

/// What pages are built from.
pub(super) struct Context<'a> {
    pub language: Language,
    pub filters: Filters,
    pub folded: &'a HashSet<i64>,
    pub form: Option<&'a Form>,
    pub editing: Option<(usize, usize)>,
    pub search: &'a str,
    pub searched: &'a str,
    pub comment: &'a str,
    pub is_signed_in: bool,
    answers: &'a HashMap<String, Answer>,
    parts: &'a HashMap<String, usize>,
    /// What to ask the server for.
    pub wanted: RefCell<Vec<String>>,
}

impl<'a> Context<'a> {
    pub(super) fn new(language: Language, memory: &'a Memory) -> Self {
        Context {
            language,
            filters: memory.filters,
            folded: &memory.folded,
            form: memory.form.as_ref(),
            editing: memory.editing,
            search: &memory.search,
            searched: &memory.searched,
            comment: &memory.comment,
            is_signed_in: sync::is_signed_in(),
            answers: &memory.answers,
            parts: &memory.parts,
            wanted: RefCell::new(Vec::new()),
        }
    }

    pub(super) fn t(&self, key: T) -> String {
        texts::text(self.language, key).to_string()
    }
    pub(super) fn with(&self, key: T, values: &[&str]) -> String {
        texts::format(self.language, key, values)
    }
    pub(super) fn text(&self, key: Text) -> String {
        self.language.text(key).to_string()
    }
    pub(super) fn button(&self, key: T, style: Style, action: Action) -> Item {
        Item::Button(self.t(key), style, action)
    }
    /// Where the cursor is, if it's in this field.
    pub(super) fn cursor(&self, field: usize) -> Option<usize> {
        self.editing
            .filter(|(index, _)| *index == field)
            .map(|(_, at)| at)
    }

    fn answer(&self, path: &str) -> Option<&'a Answer> {
        self.wanted.borrow_mut().push(path.to_string());
        self.answers.get(path)
    }
    /// What the server says, or what to show until it does. The path is asked
    /// for if that is necessary.
    pub(super) fn get(&self, path: &str) -> Result<&'a Value, Vec<Item>> {
        if !self.is_signed_in && path != SERVER {
            return Err(self.invitation());
        }
        let answer = self.answer(path);
        if let Some(value) = answer.and_then(|answer| answer.value.as_ref()) {
            return Ok(value);
        }
        let Some(error) = answer.and_then(|answer| answer.error.as_ref()) else {
            return Err(vec![Item::Note(self.text(Text::LoadingScores))]);
        };
        let mut items = vec![Item::Note(explain(self.language, error))];
        match error.code() {
            "mfa_required" => {
                let request = Request::new("GET", "", Value::Null);
                let form = Box::new(code_form(self.language, request));
                items.push(self.button(T::Code, Style::Blue, Action::Fill(form)));
            }
            "mfa_setup" => {
                items = vec![Item::Note(self.t(T::NeedsTwoFactors))];
                items.push(self.button(T::Security, Style::Blue, Action::Open(Page::Security)));
            }
            _ if *error == Error::SignedOut => return Err(self.invitation()),
            _ => items.push(self.button(T::TryAgain, Style::Plain, Action::Reload)),
        }
        Err(items)
    }
    /// The same for something that a page can do without.
    pub(super) fn maybe(&self, path: &str) -> Option<&'a Value> {
        if !self.is_signed_in && path != SERVER {
            return None;
        }
        self.answer(path)?.value.as_ref()
    }
    /// A list that comes in parts, and the button for the next one.
    pub(super) fn list(&self, path: &str) -> Result<(Vec<&'a Value>, Option<Item>), Vec<Item>> {
        let count = self.parts.get(path).copied().unwrap_or(1);
        let sign = if path.contains('?') { '&' } else { '?' };
        let mut rows = Vec::new();
        for part in 0..count {
            let path = match part {
                0 => path.to_string(),
                part => format!("{path}{sign}page={part}"),
            };
            let answer = match self.get(&path) {
                Ok(answer) => rows_of(answer),
                Err(items) if part == 0 => return Err(items),
                Err(items) => return Ok((rows, items.into_iter().last())),
            };
            rows.extend(answer);
            if answer.len() < PART {
                return Ok((rows, None));
            }
        }
        let more = self.button(T::ShowMore, Style::Plain, Action::Extend(path.to_string()));
        Ok((rows, Some(more)))
    }
    /// The number of the player's account.
    pub(super) fn me(&self) -> Option<&'a str> {
        self.maybe("/v1/account")?["id"].as_str()
    }

    /// What those see who have no account.
    fn invitation(&self) -> Vec<Item> {
        vec![
            Item::Logo("HyperHLE Achievement".to_string()),
            Item::Note(self.t(T::SignInFirst)),
            Item::Button(
                self.text(Text::SignIn),
                Style::Blue,
                Action::Open(Page::Account),
            ),
        ]
    }
}

pub(super) fn rows_of(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// Why something didn't work.
pub(super) fn explain(language: Language, error: &Error) -> String {
    let text = |key| texts::text(language, key).to_string();
    match error {
        Error::Missing(what) => texts::format(language, T::Missing, &[what]),
        Error::Mismatch => text(T::Mismatch),
        Error::TooShort => text(T::TooShort),
        Error::SignedOut => language.text(Text::SignInAgain).to_string(),
        Error::Offline(reason) => {
            log!("The achievement server can't be reached: {reason}");
            text(T::Unreachable)
        }
        Error::Refused { code, text: reason } => match code.as_str() {
            "bad_credentials" => text(T::WrongPassword),
            "bad_code" => text(T::WrongCode),
            "name_taken" => text(T::NameTaken),
            "invitation_required" => text(T::NeedsInvitation),
            "expired_token" => text(T::CodeExpired),
            "github_taken" => text(T::GitHubTaken),
            _ => reason.clone(),
        },
    }
}

pub(super) const TAB_ICONS: [Icon; 5] = [
    Icon::Home,
    Icon::Posts,
    Icon::Games,
    Icon::Trophy,
    Icon::More,
];
pub(super) fn tabs(language: Language) -> Vec<(String, Page)> {
    vec![
        (texts::text(language, T::Home).to_string(), Page::Home),
        (language.text(Text::PlayerPosts).to_string(), Page::Posts),
        (language.text(Text::PlayedGames).to_string(), Page::Games),
        (
            language.text(Text::Achievements).to_string(),
            Page::Collection,
        ),
        (texts::text(language, T::More).to_string(), Page::More),
    ]
}

pub(super) fn cell(title: impl Into<String>, value: impl ToString) -> Cell {
    Cell {
        title: title.into(),
        value: value.to_string(),
        ..Cell::default()
    }
}

impl Cell {
    pub(super) fn opens(mut self, page: Page) -> Item {
        self.action = Some(Action::Open(page));
        Item::Cell(self)
    }
    pub(super) fn does(mut self, action: Action) -> Item {
        self.action = Some(action);
        Item::Cell(self)
    }
    pub(super) fn left(mut self, left: Left) -> Self {
        self.left = left;
        self
    }
    pub(super) fn icon(self, icon: Icon) -> Self {
        self.left(Left::Icon(icon))
    }
    pub(super) fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
    pub(super) fn badge(mut self, badge: i64) -> Self {
        self.badge = badge;
        self
    }
    pub(super) fn red(mut self) -> Self {
        self.is_red = true;
        self
    }
}

/// Makes a text a part of a path.
pub(super) fn escape(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

pub(super) fn build(page: &Page, context: &Context) -> Built {
    let text = |key| context.text(key);
    let t = |key| context.t(key);
    let mut button = None;
    let edit = |label: T, action: Action| Some((t(label), None, action));
    let (title, items): (String, Items) = match page {
        Page::Home => {
            button = Some((t(T::Search), Some(Icon::Search), Action::Open(Page::Search)));
            ("HyperHLE".to_string(), Ok(home_page(context)))
        }
        Page::Games => {
            button = Some((t(T::Search), Some(Icon::Search), Action::Open(Page::Search)));
            (text(Text::PlayedGames), games_page(context))
        }
        Page::Collection => (text(Text::Achievements), Ok(collection_page(context))),
        Page::Leaderboards => (
            text(Text::Leaderboards),
            Ok(game_page(&current_game(), context, true, false)),
        ),
        Page::Achievements => (
            text(Text::Achievements),
            Ok(game_page(&current_game(), context, false, true)),
        ),
        Page::Game(game) => {
            let known = with_store(|store| name_of(store, game)).flatten();
            let name = known.or_else(|| {
                let data = context.maybe(&online::game_path(game))?;
                Some(data["name"].as_str()?.to_string())
            });
            (
                name.unwrap_or_else(|| game.clone()),
                Ok(game_page(game, context, true, true)),
            )
        }
        Page::Board {
            game, provider, id, ..
        } => {
            let name = with_store(|store| {
                let boards = store.leaderboards(game, Some(*provider))?;
                let board = boards.into_iter().find(|(_, board)| board.id == *id);
                Ok(board.map(|(_, board)| board.title).unwrap_or_default())
            });
            let name = name.filter(|name| !name.is_empty()).or_else(|| {
                let data = context.maybe(&board_path(page, &context.filters))?;
                let title = data["title"].as_str()?;
                (!title.is_empty()).then(|| title.to_string())
            });
            (
                name.unwrap_or_else(|| id.clone()),
                Ok(board_page(page, context)),
            )
        }
        Page::History => (
            text(Text::PlayHistory),
            Ok(with_store(|store| history_page(store, context)).unwrap_or_default()),
        ),
        Page::Profiles => (
            text(Text::PlayerProfiles),
            Ok(with_store(|store| profiles_page(store, context)).unwrap_or_default()),
        ),
        Page::Account => (text(Text::PlayerAccount), Ok(account_page(context))),
        Page::Settings => (text(Text::Settings), Ok(settings_page(context))),
        Page::Restore => (
            text(Text::RestoreBackup),
            Ok(vec![
                Item::Note(text(Text::RestoreQuestion)),
                Item::Button(text(Text::RestoreBackup), Style::Red, Action::Restore),
                Item::Button(text(Text::Cancel), Style::Plain, Action::Back),
            ]),
        ),
        Page::More => (t(T::More), Ok(more_page(context))),
        Page::Codes(codes) => (t(T::Codes), Ok(codes_page(codes, context))),
        Page::Form => {
            let title = context.form.map(|form| form.title.clone());
            if let Some(form) = context.form {
                button = Some((form.button.clone(), None, Action::Submit));
            }
            (title.unwrap_or_default(), Ok(form_page(context)))
        }
        Page::Choose(index) => {
            let field = context.form.and_then(|form| form.fields.get(*index));
            let options = match field.map(|field| &field.kind) {
                Some(Kind::Choice(options)) => options.as_slice(),
                _ => &[],
            };
            let rows = options.iter().map(|(value, shown)| {
                let mut row = cell(shown.clone(), "");
                row.is_checked = field.is_some_and(|field| field.value == *value);
                row.does(Action::Pick(*index, value.clone()))
            });
            (
                field.map(|field| field.label.clone()).unwrap_or_default(),
                Ok(rows.collect()),
            )
        }
        Page::Posts => {
            if context.is_signed_in {
                button = edit(T::Write, online::write_action(context, None));
            }
            (text(Text::PlayerPosts), online::posts(context))
        }
        Page::Player(who) => {
            let (more, title, items) = online::player(context, who.as_deref());
            button = more;
            (title, items)
        }
        Page::Admin(page) => {
            let (more, title, items) = admin::page(context, page);
            button = more;
            (title, items)
        }
        page => online::page(context, page),
    };
    let is_felt = matches!(
        page,
        Page::Home
            | Page::Collection
            | Page::Player(_)
            | Page::Board { .. }
            | Page::Rankings
            | Page::Challenges
            | Page::Challenge(_)
            | Page::Following
            | Page::Account
            | Page::Codes(_)
    );
    let mut items = items.unwrap_or_else(|instead| instead);
    if items.is_empty() {
        items.push(Item::Note(text(Text::NothingYet)));
    }
    Built {
        title,
        is_felt,
        button,
        items,
    }
}

fn name_of(store: &Store, game: &str) -> store::Result<Option<String>> {
    let mut games = store.games()?.into_iter();
    let found = games.find(|summary| summary.game == game);
    Ok(found.map(|summary| summary.name))
}

/// As hours and minutes.
pub(super) fn duration(seconds: i64) -> String {
    format!("{}:{:02}", seconds / 3600, seconds / 60 % 60)
}

/// The date where the player is.
pub(super) fn date(at: i64) -> String {
    let local = at + crate::libc::time::host_utc_offset();
    // https://howardhinnant.github.io/date_algorithms.html#civil_from_days
    let days = local.div_euclid(DAY) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02}")
}

/// The time of day, too.
pub(super) fn date_time(at: i64) -> String {
    let local = at + crate::libc::time::host_utc_offset();
    let minutes = local.rem_euclid(DAY) / 60;
    format!("{} {:02}:{:02}", date(at), minutes / 60, minutes % 60)
}

fn score_text(value: Score) -> String {
    value.to_json().to_string()
}

fn home_page(context: &Context) -> Vec<Item> {
    let data = with_store(|store| {
        let account = sync::account_in(store)?;
        Ok((store.games()?, store.profile()?.name, account))
    });
    let Some((games, name, account)) = data else {
        return Vec::new();
    };
    let me = context.maybe("/v1/account");
    let lines = vec![match (&account, context.is_signed_in) {
        (Some(_), true) => context.t(T::Welcome),
        _ => context.t(T::NotSignedIn),
    }];
    let plate = Plate {
        face: Face {
            name: account.map_or(name, |account| account.user_name),
            picture: me.and_then(|me| me["avatar"].as_str().map(ToString::to_string)),
            online: false,
        },
        verified: false,
        lines,
        text: me
            .and_then(|me| me["bio"].as_str())
            .unwrap_or_default()
            .to_string(),
        action: Some(Action::Open(if context.is_signed_in {
            Page::Player(None)
        } else {
            Page::Account
        })),
    };
    let mut items = vec![Item::Plate(plate)];

    // What was played last is what most people look for.
    let running = current_game();
    let game = games
        .iter()
        .find(|game| game.game == running)
        .or(games.first());
    let points: i64 = games.iter().map(|game| game.points).sum();
    let unlocked: i64 = games.iter().map(|game| game.unlocked).sum();
    let seconds: i64 = games.iter().map(|game| game.seconds).sum();
    let count = |icon, number: String, label: String, page| Count {
        icon,
        number,
        label,
        action: Some(Action::Open(page)),
    };
    let tab = |mut count: Count, page| {
        count.action = Some(Action::Tab(page));
        count
    };
    let fourth = if context.is_signed_in {
        count(
            Icon::Bell,
            sync::unread().to_string(),
            context.text(Text::PlayerNotifications),
            Page::Notifications,
        )
    } else {
        count(
            Icon::Statistics,
            duration(seconds),
            context.text(Text::PlayTime),
            Page::History,
        )
    };
    items.push(Item::Counts(vec![
        tab(
            count(
                Icon::Trophy,
                grouped(unlocked),
                context.text(Text::Achievements),
                Page::Collection,
            ),
            Page::Collection,
        ),
        count(
            Icon::Ranking,
            grouped(points),
            context.text(Text::AchievementPoints),
            Page::Rankings,
        ),
        tab(
            count(
                Icon::Games,
                grouped(games.len() as i64),
                context.text(Text::PlayedGames),
                Page::Games,
            ),
            Page::Games,
        ),
        fourth,
    ]));
    if !context.is_signed_in {
        items.push(context.button(T::GitHub, Style::Blue, Action::GitHub));
    }
    if let Some(game) = game {
        items.push(Item::Header(context.t(T::PlayedLast)));
        items.push(game_row(game));
    }
    if context.is_signed_in {
        online::home(context, &mut items);
    }
    items
}

fn more_page(context: &Context) -> Vec<Item> {
    let mut items = Vec::new();
    let mut add = |title: String, icon, page| {
        items.push(cell(title, "").icon(icon).opens(page));
    };
    if context.is_signed_in {
        add(context.t(T::MyProfile), Icon::Person, Page::Player(None));
    }
    add(
        context.text(Text::Leaderboards),
        Icon::Ranking,
        Page::Rankings,
    );
    add(context.t(T::Challenges), Icon::Trophy, Page::Challenges);
    add(context.t(T::Following), Icon::Friends, Page::Following);
    add(context.t(T::Statistics), Icon::Statistics, Page::Statistics);
    add(context.t(T::Search), Icon::Search, Page::Search);
    let bell = cell(context.text(Text::PlayerNotifications), "")
        .icon(Icon::Bell)
        .badge(sync::unread());
    items.push(bell.opens(Page::Notifications));
    items.push(Item::Note(String::new()));
    let mut add = |title: String, icon, page| {
        items.push(cell(title, "").icon(icon).opens(page));
    };
    add(context.text(Text::PlayHistory), Icon::List, Page::History);
    add(
        context.text(Text::PlayerProfiles),
        Icon::Friends,
        Page::Profiles,
    );
    add(
        context.text(Text::PlayerAccount),
        Icon::Person,
        Page::Account,
    );
    add(context.text(Text::Settings), Icon::Settings, Page::Settings);
    if admin::is_for(context) {
        let title = "Administration".to_string();
        add(title, Icon::Admin, Page::Admin(admin::AdminPage::Overview));
    }
    items
}

/// Digits in groups, as in 12,345.
pub(super) fn grouped(number: i64) -> String {
    let digits = number.unsigned_abs().to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    if number < 0 {
        text.insert(0, '-');
    }
    text
}

fn game_row(game: &store::GameSummary) -> Item {
    let mut row = cell(game.name.clone(), "").icon(Icon::Games);
    row.detail = format!("{}  ·  {}", date(game.last_played), duration(game.seconds));
    if game.achievements > 0 {
        row.value = format!("{} / {}", game.unlocked, game.achievements);
        row.progress = Some(game.unlocked as f32 / game.achievements as f32);
    }
    row.opens(Page::Game(game.game.clone()))
}

fn games_page(context: &Context) -> Items {
    let filters = context.filters;
    let part = |all_games| {
        Action::Filter(Box::new(Filters {
            all_games,
            ..filters
        }))
    };
    let mut items = vec![Item::Segments(
        vec![
            (context.t(T::Mine), part(false)),
            (context.t(T::All), part(true)),
        ],
        usize::from(filters.all_games),
    )];
    if filters.all_games {
        match online::all_games(context) {
            Ok(rows) | Err(rows) => items.extend(rows),
        }
        return Ok(items);
    }
    let games = with_store(|store| store.games()).unwrap_or_default();
    if games.is_empty() {
        items.push(Item::Note(context.text(Text::NothingYet)));
    }
    items.extend(games.iter().map(game_row));
    Ok(items)
}

/// The games that have achievements.
fn collection_page(context: &Context) -> Vec<Item> {
    let games = with_store(|store| store.games()).unwrap_or_default();
    let having: Vec<_> = games.iter().filter(|game| game.achievements > 0).collect();
    if having.is_empty() {
        return vec![Item::Note(context.t(T::NoCollection))];
    }
    having.into_iter().map(game_row).collect()
}

fn game_page(
    game: &str,
    context: &Context,
    with_leaderboards: bool,
    with_achievements: bool,
) -> Vec<Item> {
    let text = |key| context.text(key);
    let data = with_store(|store| {
        let summary = store
            .games()?
            .into_iter()
            .find(|summary| summary.game == game);
        let mut boards = Vec::new();
        for (provider, board) in store.leaderboards(game, None)? {
            let best = store.scores(game, provider, &board.id, 0, 1)?;
            boards.push((provider, board, best.into_iter().next()));
        }
        Ok((summary, boards, store.achievements(game, None)?))
    });
    let Some((summary, boards, achievements)) = data else {
        return Vec::new();
    };
    let is_whole = with_leaderboards && with_achievements;
    let shared = if game.is_empty() {
        None
    } else {
        context.maybe(&online::game_path(game))
    };
    let mut items = Vec::new();
    if is_whole {
        if let Some(game) = &summary {
            let mut row = cell(
                text(Text::Achievements),
                format!("{} / {}", game.unlocked, game.achievements),
            );
            if game.achievements > 0 {
                row.progress = Some(game.unlocked as f32 / game.achievements as f32);
            }
            items.push(Item::Cell(row));
            // Many games have none.
            if game.total_points > 0 {
                let points = format!("{} / {}", game.points, game.total_points);
                items.push(Item::Cell(cell(text(Text::AchievementPoints), points)));
            }
            items.extend([
                Item::Cell(cell(text(Text::PlayTime), duration(game.seconds))),
                Item::Cell(cell(text(Text::TimesPlayed), game.launches)),
            ]);
        }
        if let Some(shared) = shared {
            items.push(Item::Header(text(Text::AllPlayers)));
            items.extend(online::game_facts(context, game, shared));
        }
    }
    let board_row = |title: &str, provider: Provider, id: &str, value: String| {
        let title = if title.is_empty() { id } else { title };
        cell(title, value)
            .icon(Icon::Ranking)
            .detail(provider.title())
            .opens(Page::Board {
                game: game.to_string(),
                provider,
                id: id.to_string(),
                period: Period::AllTime,
            })
    };
    let mut rows: Vec<Item> = Vec::new();
    if with_leaderboards {
        for (provider, board, best) in &boards {
            let value = best
                .as_ref()
                .map_or(String::new(), |best| best_text(best.value, &best.display));
            rows.push(board_row(&board.title, *provider, &board.id, value));
        }
        // Those that others have found.
        for board in shared.map_or(&[][..], |shared| rows_of(&shared["leaderboards"])) {
            let provider = board["provider"].as_str().and_then(Provider::from_key);
            let (Some(provider), Some(id)) = (provider, board["id"].as_str()) else {
                continue;
            };
            let is_known = boards
                .iter()
                .any(|(known, board, _)| *known == provider && board.id == id);
            if !is_known {
                let title = board["title"].as_str().unwrap_or_default();
                rows.push(board_row(title, provider, id, String::new()));
            }
        }
        if !rows.is_empty() {
            items.push(Item::Header(text(Text::Leaderboards)));
            items.append(&mut rows);
        }
    }
    if with_achievements && !achievements.is_empty() {
        let (unlocked, locked): (Vec<_>, Vec<_>) = achievements
            .iter()
            .partition(|achievement| achievement.is_unlocked());
        let shared = shared.map_or(&[][..], |shared| rows_of(&shared["achievements"]));
        for (key, list) in [
            (Text::UnlockedAchievements, unlocked),
            (Text::LockedAchievements, locked),
        ] {
            if !list.is_empty() {
                items.push(Item::Header(text(key)));
                items.extend(list.into_iter().map(|one| {
                    let same = shared.iter().find(|other| {
                        other["id"] == one.definition.id.as_str()
                            && other["provider"] == one.provider.key()
                    });
                    achievement_row(one, same, context)
                }));
            }
        }
    } else if with_achievements {
        if let Some(shared) = shared {
            items.extend(online::achievements(
                context,
                rows_of(&shared["achievements"]),
            ));
        }
    }
    let is_empty = items
        .iter()
        .all(|item| !matches!(item, Item::Cell(cell) if cell.left != Left::Nothing));
    if is_empty {
        items.push(Item::Note(text(Text::NoAchievements)));
    }
    if let (true, Some(shared)) = (is_whole, shared) {
        items.extend(online::game_posts(context, game, shared));
    }
    items
}

fn best_text(value: Score, display: &str) -> String {
    match display {
        "" => score_text(value),
        display => display.to_string(),
    }
}

fn achievement_row(achievement: &Achievement, shared: Option<&Value>, context: &Context) -> Item {
    let definition = &achievement.definition;
    let is_unlocked = achievement.is_unlocked();
    let mut row = Cell {
        left: Left::Medal(is_unlocked),
        ..Cell::default()
    };
    if definition.points > 0 {
        row.value = definition.points.to_string();
    }
    if definition.hidden && !is_unlocked {
        row.title = context.text(Text::HiddenAchievement);
        return Item::Cell(row);
    }
    row.title = match definition.title.as_str() {
        "" => definition.id.clone(),
        title => title.to_string(),
    };
    row.detail = if is_unlocked && !definition.unlocked_text.is_empty() {
        definition.unlocked_text.clone()
    } else {
        definition.locked_text.clone()
    };
    let mut facts = Vec::new();
    if let Some(at) = achievement.unlocked_at {
        facts.push(date(at));
    } else if achievement.percent > 0.0 {
        row.progress = Some((achievement.percent / 100.0) as f32);
    }
    if let Some(rarity) = shared.and_then(|shared| shared["rarity"].as_f64()) {
        facts.push(context.with(T::HaveIt, &[&percent(rarity)]));
    }
    if !facts.is_empty() {
        if !row.detail.is_empty() {
            row.detail.push('\n');
        }
        row.detail.push_str(&facts.join("  ·  "));
    }
    Item::Cell(row)
}

/// From a part of one.
pub(super) fn percent(part: f64) -> String {
    let digits = usize::from(part < 0.1);
    format!("{:.digits$}%", part * 100.0)
}

fn board_path(page: &Page, filters: &Filters) -> String {
    let Page::Board {
        game,
        provider,
        id,
        period,
    } = page
    else {
        return String::new();
    };
    let period = match period {
        Period::Today => "day",
        Period::Week => "week",
        Period::Month => "month",
        Period::Season => "season",
        Period::AllTime => "all",
    };
    let mut path = format!(
        "/v1/games/{}/leaderboards/{}/{}?period={period}",
        escape(game),
        provider.key(),
        escape(id)
    );
    if filters.board_followed {
        path.push_str("&following=1");
    }
    if filters.board_verified {
        path.push_str("&verified=1");
    }
    path
}

fn board_page(page: &Page, context: &Context) -> Vec<Item> {
    let Page::Board {
        game,
        provider,
        id,
        period,
    } = page
    else {
        return Vec::new();
    };
    let now = store::now();
    let periods = [
        (Period::AllTime, context.text(Text::PeriodAll), 0),
        (Period::Season, context.t(T::Season), now - 90 * DAY),
        (Period::Month, context.t(T::Month), now - 30 * DAY),
        (Period::Week, context.text(Text::PeriodWeek), now - 7 * DAY),
        (Period::Today, context.text(Text::PeriodToday), now - DAY),
    ];
    let selected = periods.iter().position(|(one, ..)| one == period);
    let selected = selected.unwrap_or(0);
    let segments = periods.iter().map(|(period, label, _)| {
        let page = Page::Board {
            game: game.clone(),
            provider: *provider,
            id: id.clone(),
            period: *period,
        };
        (label.clone(), Action::Replace(page))
    });
    let mut items = vec![Item::Segments(segments.collect(), selected)];

    match online::board(context, &board_path(page, &context.filters)) {
        Ok(rows) => items.extend(rows),
        Err(rows) if context.is_signed_in => items.extend(rows),
        // The own scores are here in any case.
        Err(_) => items.push(Item::Note(context.text(Text::AllPlayersNote))),
    }

    items.push(Item::Header(context.text(Text::MyScores)));
    let since = periods[selected].2;
    let scores = with_store(|store| store.scores(game, *provider, id, since, SCORES));
    let scores = scores.unwrap_or_default();
    if scores.is_empty() {
        items.push(Item::Note(context.text(Text::NothingYet)));
    }
    for (index, score) in scores.into_iter().enumerate() {
        let value = best_text(score.value, &score.display);
        let title = format!("{}.  {}", index + 1, date(score.at));
        items.push(Item::Cell(cell(title, value)));
    }
    items
}

fn history_page(store: &mut Store, context: &Context) -> store::Result<Vec<Item>> {
    let events = store.history(None, HISTORY)?;
    let games = store.games()?;
    let mut titles = std::collections::HashMap::new();
    let mut items = Vec::new();
    let mut day = String::new();
    for event in events {
        let Event {
            kind,
            game,
            provider,
            subject,
            value,
            at,
            ..
        } = event;
        if !titles.contains_key(&game) {
            let mut names = std::collections::HashMap::new();
            for one in store.achievements(&game, None)? {
                names.insert(
                    (one.provider.key(), one.definition.id),
                    one.definition.title,
                );
            }
            for (provider, board) in store.leaderboards(&game, None)? {
                names.insert((provider.key(), board.id), board.title);
            }
            titles.insert(game.clone(), names);
        }
        let name = Provider::from_key(&provider)
            .and_then(|provider| {
                titles[&game]
                    .get(&(provider.key(), subject.clone()))
                    .cloned()
            })
            .filter(|title| !title.is_empty())
            .unwrap_or(subject);
        let mut row = match (kind.as_str(), value) {
            ("progress", Some(value)) => {
                let percent = match value {
                    Score::Int(value) => value as f64,
                    Score::Real(value) => value,
                };
                let is_unlocked = percent >= 100.0;
                let mut row = cell(name, "");
                if !is_unlocked {
                    row.value = format!("{percent:.0} %");
                }
                row.left = Left::Medal(is_unlocked);
                row
            }
            ("score", Some(value)) => cell(name, score_text(value)).icon(Icon::Ranking),
            ("session", Some(Score::Int(seconds))) => {
                cell(context.text(Text::PlayTime), duration(seconds)).icon(Icon::Games)
            }
            _ => continue,
        };
        let title = games.iter().find(|one| one.game == game);
        row.detail = title.map_or(game, |one| one.name.clone());
        let today = date(at);
        if today != day {
            items.push(Item::Header(today.clone()));
            day = today;
        }
        items.push(Item::Cell(row));
    }
    Ok(items)
}

fn profiles_page(store: &mut Store, context: &Context) -> store::Result<Vec<Item>> {
    let active = store.profile()?.id;
    let mut items: Vec<Item> = store
        .profiles()?
        .into_iter()
        .map(|profile| {
            let mut row = cell(profile.name, "");
            row.is_checked = profile.id == active;
            row.detail = date(profile.created_at);
            row.does(Action::SelectProfile(profile.id))
        })
        .collect();
    items.push(Item::Note(context.text(Text::ProfilesNote)));
    items.push(Item::Button(
        context.text(Text::NewProfile),
        Style::Plain,
        Action::NewProfile,
    ));
    Ok(items)
}

fn account_page(context: &Context) -> Vec<Item> {
    let text = |key| context.text(key);
    let state = sync::sign_in_state();
    match state {
        SignIn::Starting => return vec![Item::Note(text(Text::LoadingScores))],
        SignIn::Code { code, url } => {
            return vec![
                Item::Header(context.t(T::GitHub)),
                Item::Note(context.t(T::GitHubSteps)),
                Item::Code(code.clone()),
                context.button(T::OpenGitHub, Style::Blue, Action::Url(url.to_string())),
                context.button(T::Copy, Style::Plain, Action::Copy(code)),
                Item::Button(text(Text::Cancel), Style::Plain, Action::CancelSignIn),
                Item::Note(context.t(T::GitHubWaiting)),
            ]
        }
        SignIn::Failed(_) | SignIn::Idle => (),
    }
    let mut items = Vec::new();
    if let SignIn::Failed(error) = &state {
        items.push(Item::Note(explain(context.language, error)));
        if error.code() == "invitation_required" {
            let form = Box::new(invitation_form(context));
            items.push(context.button(T::Invitation, Style::Blue, Action::Fill(form)));
        }
    }
    let account = sync::account();
    if let (Some(account), true) = (&account, context.is_signed_in) {
        let status = match with_store(|store| store.pending_count()) {
            Some(0) => text(Text::SyncDone),
            Some(waiting) => context
                .language
                .format(Text::SyncWaiting, &[&waiting.to_string()]),
            None => String::new(),
        };
        let me = context.maybe("/v1/account");
        let face = Face {
            name: account.user_name.clone(),
            picture: me.and_then(|me| me["avatar"].as_str().map(ToString::to_string)),
            online: false,
        };
        items.push(
            cell(account.user_name.clone(), "")
                .left(Left::Face(face))
                .detail(context.t(T::MyProfile))
                .opens(Page::Player(None)),
        );
        items.push(Item::Cell(cell(text(Text::SyncStatus), status)));
        if let Some(error) = sync::last_error() {
            items.push(Item::Note(error));
        }
        items.push(Item::Button(
            text(Text::SyncNow),
            Style::Plain,
            Action::Synchronize,
        ));
        online::account(context, &mut items);
        items.push(Item::Button(
            text(Text::SignOut),
            Style::Red,
            Action::SignOut,
        ));
        return items;
    }
    items.insert(0, Item::Logo("HyperHLE Achievement".to_string()));
    if account.is_some() {
        items.push(Item::Note(text(Text::SignInAgain)));
    }
    let Some(server) = sync::server() else {
        items.push(Item::Note(context.t(T::NoServer)));
        items.push(server_row(context, String::new()));
        return items;
    };
    let about = context.maybe(SERVER);
    let is = |name: &str, value: Value| about.is_some_and(|about| about[name] == value);
    if is("maintenance", true.into()) {
        items.push(Item::Note(context.t(T::Maintenance)));
    }
    // Until the server has answered, it's assumed to be there.
    if !is("github", false.into()) {
        items.push(context.button(T::GitHub, Style::Blue, Action::GitHub));
    }
    items.push(Item::Note(text(Text::SignInNote)));
    let form = |form: Form| Action::Fill(Box::new(form));
    items.push(cell(context.t(T::WithPassword), "").does(form(sign_in_form(context))));
    items.push(cell(context.t(T::NewAccount), "").does(form(register_form(context, about))));
    items.push(cell(context.t(T::CantSignIn), "").does(form(recover_form(context))));
    items.push(Item::Note(String::new()));
    items.push(server_row(context, short(&server).to_string()));
    items
}

fn server_row(context: &Context, address: String) -> Item {
    let label = context.text(Text::ServerAddress);
    let form = Form {
        title: label.clone(),
        note: context.t(T::ServerNote),
        fields: vec![Field::new("address", label.clone(), Kind::Text)
            .value(address.clone())
            .hint("https://")
            .optional()],
        button: context.t(T::Save),
        style: Style::Blue,
        request: Request::new("GET", "", Value::Null).then(Then::ChooseServer),
    };
    cell(label, address).does(Action::Fill(Box::new(form)))
}

fn invitation_form(context: &Context) -> Form {
    Form {
        title: context.t(T::Invitation),
        note: context.t(T::NeedsInvitation),
        fields: vec![invitation_field(context)],
        button: context.text(Text::SignIn),
        style: Style::Blue,
        request: Request::new("POST", "", Value::Null).then(Then::Invited),
    }
}
fn invitation_field(context: &Context) -> Field {
    Field::new("invitation", context.t(T::Invitation), Kind::Text)
        .hint("XXXX-XXXX-XXXX-XXXX")
        .most(40)
}
pub(super) fn password_field(context: &Context, name: &'static str, label: T) -> Field {
    Field::new(name, context.t(label), Kind::Password)
}
fn name_field(context: &Context) -> Field {
    Field::new("username", context.t(T::Name), Kind::Text).most(24)
}

fn sign_in_form(context: &Context) -> Form {
    Form {
        title: context.text(Text::SignIn),
        note: String::new(),
        fields: vec![
            name_field(context),
            password_field(context, "password", T::Password),
        ],
        button: context.text(Text::SignIn),
        style: Style::Blue,
        request: Request::new("POST", "/v1/auth/login", json!({}))
            .openly()
            .then(Then::SignedIn),
    }
}

fn register_form(context: &Context, about: Option<&Value>) -> Form {
    let mut fields = vec![
        name_field(context),
        password_field(context, "new_password", T::Password),
        password_field(context, "again", T::Again),
    ];
    if about.is_some_and(|about| about["registration"] == "invitation") {
        fields.insert(0, invitation_field(context));
    }
    let rules = about
        .and_then(|about| about["rules"].as_str())
        .filter(|rules| !rules.is_empty())
        .map_or(String::new(), |rules| {
            format!("\n\n{}:\n{rules}", context.t(T::Rules))
        });
    Form {
        title: context.t(T::NewAccount),
        note: format!(
            "{}\n{}: {}{rules}",
            context.t(T::ProfileNote),
            context.t(T::Password),
            context.t(T::PasswordNote)
        ),
        fields,
        button: context.t(T::Create),
        style: Style::Blue,
        request: Request::new("POST", "/v1/auth/register", json!({}))
            .openly()
            .then(Then::SignedIn),
    }
}

fn recover_form(context: &Context) -> Form {
    Form {
        title: context.t(T::NewPassword),
        note: context.t(T::RecoverNote),
        fields: vec![
            name_field(context),
            Field::new("code", context.t(T::Code), Kind::Text)
                .hint("XXXX-XXXX-XXXX-XXXX")
                .most(40),
            password_field(context, "new_password", T::NewPassword),
            password_field(context, "again", T::Again),
        ],
        button: context.t(T::Save),
        style: Style::Blue,
        request: Request::new("POST", "/v1/auth/recover", json!({}))
            .openly()
            .then(Then::Tell(String::new(), context.t(T::PasswordChanged))),
    }
}

/// Asks for the second factor, and does something after that.
pub(super) fn code_form(language: Language, next: Request) -> Form {
    let text = |key| texts::text(language, key).to_string();
    Form {
        title: text(T::TwoFactors),
        note: text(T::EnterCode),
        fields: vec![Field::new("code", text(T::Code), Kind::Text).most(40)],
        button: "OK".to_string(),
        style: Style::Blue,
        request: Request::new("POST", "/v1/auth/mfa", json!({})).then(Then::Repeat(Box::new(next))),
    }
}
/// Tries the new key for the second factor.
pub(super) fn key_form(language: Language, key: &str) -> Form {
    let text = |key| texts::text(language, key).to_string();
    let parts: Vec<_> = key
        .as_bytes()
        .chunks(4)
        .map(String::from_utf8_lossy)
        .collect();
    Form {
        title: text(T::TwoFactors),
        note: texts::format(language, T::KeyNote, &[&parts.join(" ")]),
        fields: vec![Field::new("code", text(T::Code), Kind::Text).most(40)],
        button: text(T::TurnOn),
        style: Style::Blue,
        request: Request::new("POST", "/v1/account/totp/enable", json!({})).then(Then::ShowCodes),
    }
}

fn codes_page(codes: &[String], context: &Context) -> Vec<Item> {
    let mut items = vec![Item::Note(context.t(T::CodesNote))];
    items.extend(codes.iter().map(|code| Item::Cell(cell(code.clone(), ""))));
    let copy = Action::Copy(codes.join("\n"));
    items.push(context.button(T::Copy, Style::Blue, copy));
    items
}

fn form_page(context: &Context) -> Vec<Item> {
    let Some(form) = context.form else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for (index, field) in form.fields.iter().enumerate() {
        let cursor = context.cursor(index);
        items.push(Item::Field(field.clone(), index, cursor));
    }
    if let Some(photo) = super::pictures::chosen() {
        let id = super::pictures::CHOSEN.to_string();
        items.push(Item::Photo(id, photo.width as f32, photo.height as f32));
    }
    if !form.note.is_empty() {
        items.push(Item::Note(form.note.clone()));
    }
    items.push(Item::Button(
        form.button.clone(),
        form.style,
        Action::Submit,
    ));
    items
}

/// The fields that are on a page without a form.
pub(super) fn inline_field(language: Language, index: usize, value: &str) -> Field {
    if index == super::SEARCH {
        let label = texts::text(language, T::Search);
        return Field::new("search", "", Kind::Text)
            .hint(label)
            .value(value)
            .most(60);
    }
    let label = texts::text(language, T::Comment);
    Field::new("text", "", Kind::Area)
        .hint(label)
        .value(value)
        .most(5000)
}

/// Asks before something is done.
pub(super) fn confirm(
    context: &Context,
    title: String,
    text: String,
    label: String,
    action: Action,
) -> Action {
    Action::Ask(Box::new(Sheet {
        title,
        text,
        buttons: vec![
            (label, Style::Red, action),
            (context.text(Text::Cancel), Style::Dark, Action::Dismiss),
        ],
    }))
}

fn short(server: &str) -> &str {
    server.strip_prefix("https://").unwrap_or(server)
}

fn settings_page(context: &Context) -> Vec<Item> {
    let language = context.language;
    let header = |key| Item::Header(context.text(key));
    let settings = with_store(|store| Settings::load(store)).unwrap_or_default();
    let toggle = |key, value, switch| {
        let mut row = cell(language.text(key), "");
        row.switch = Some(value);
        row.does(Action::Toggle(switch))
    };
    let backup = backup_path(&database_path());
    let made = std::fs::metadata(&backup)
        .and_then(|data| data.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|time| date(time.as_secs() as i64));
    let mut items = vec![
        header(Text::AchievementBanners),
        toggle(Text::ShowBanners, settings.enabled, Switch::Banners),
        toggle(Text::BannerSound, settings.sound, Switch::Sound),
        toggle(Text::BannerBottom, settings.at_bottom, Switch::Bottom),
        toggle(Text::BannerPosts, settings.posts, Switch::Posts),
        cell(language.text(Text::BannerSeconds), settings.seconds).does(Action::Seconds),
        header(Text::BackupTitle),
        cell(
            language.text(Text::BackUpNow),
            made.as_deref().unwrap_or(""),
        )
        .does(Action::BackUp),
    ];
    if made.is_some() {
        items.push(cell(language.text(Text::RestoreBackup), "").opens(Page::Restore));
    }
    let path = backup.display().to_string();
    items.push(Item::Note(language.format(Text::BackupNote, &[&path])));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        let offset = crate::libc::time::host_utc_offset();
        for (at, expected) in [
            (0, "1970-01-01"),
            (951_782_400, "2000-02-29"),
            (1_355_270_399, "2012-12-11"),
            (1_355_270_400, "2012-12-12"),
        ] {
            assert_eq!(date(at - offset), expected);
        }
        assert_eq!(duration(3 * 3600 + 7 * 60 + 59), "3:07");
    }

    #[test]
    fn secrets_are_not_told() {
        let mut definition =
            store::Definition::new("secret", "The Butler Did It", store::Source::Reported);
        definition.hidden = true;
        definition.locked_text = "Find the butler".to_string();
        let mut achievement = Achievement {
            provider: Provider::GameCenter,
            definition,
            percent: 50.0,
            unlocked_at: None,
            updated_at: None,
            assisted: false,
        };
        let memory = Memory::default();
        let context = Context::new(Language::English, &memory);
        let row = format!("{:?}", achievement_row(&achievement, None, &context));
        assert!(row.contains("Hidden achievement") && !row.contains("utler"));
        achievement.unlocked_at = Some(5);
        let row = format!("{:?}", achievement_row(&achievement, None, &context));
        assert!(row.contains("The Butler Did It"));
    }

    #[test]
    fn leaderboard_ids_are_escaped() {
        let page = Page::Board {
            game: "org.example".to_string(),
            provider: Provider::GameCenter,
            id: "best/50%?é".to_string(),
            period: Period::Week,
        };
        let expected =
            "/v1/games/org.example/leaderboards/game_center/best%2F50%25%3F%C3%A9?period=week";
        assert_eq!(board_path(&page, &Filters::default()), expected);
    }
}
