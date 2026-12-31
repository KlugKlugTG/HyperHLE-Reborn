/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! What is on the pages of the dashboard, and how rows look.

use super::super::banner::{draw_medal, Settings};
use super::super::canvas::{mix, rounded_rect, text_width, wrap, Canvas, Color};
use super::super::store::{self, backup_path, Achievement, Event, Provider, Score, Store};
use super::super::{current_game, database_path, sync, with_store};
use super::{
    button_colors, Action, Edges, Page, Period, Switch, BLACK, GRAY, HEADER, PADDING, RADIUS,
    VALUE, WHITE,
};
use crate::environment::app_picker::localization::{Language, Text};
use serde_json::Value;

const HISTORY: u32 = 60;
const SCORES: u32 = 10;
const DAY: i64 = 24 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) enum Style {
    Plain,
    Blue,
    Red,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Item {
    Header(String),
    /// Gray text between groups.
    Note(String),
    Cell(Cell),
    /// Large text, for a code.
    Code(String),
    Button(String, Style, Action),
    /// Labels, and which one is selected.
    Segments(Vec<(String, Action)>, usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Cell {
    pub title: String,
    pub detail: String,
    pub value: String,
    pub medal: Option<bool>,
    pub switch: Option<bool>,
    /// From 0 to 1.
    pub progress: Option<f32>,
    pub is_checked: bool,
    pub action: Option<Action>,
}

fn cell(title: impl Into<String>, value: impl ToString) -> Cell {
    Cell {
        title: title.into(),
        value: value.to_string(),
        ..Cell::default()
    }
}

impl Cell {
    fn opens(mut self, page: Page) -> Item {
        self.action = Some(Action::Open(page));
        Item::Cell(self)
    }
    fn does(mut self, action: Action) -> Item {
        self.action = Some(action);
        Item::Cell(self)
    }
}

/// What to ask the server for this page.
pub(super) fn remote_path(page: &Page) -> Option<String> {
    let Page::Board {
        game,
        provider,
        id,
        period,
    } = page
    else {
        return None;
    };
    let period = match period {
        Period::Today => "day",
        Period::Week => "week",
        Period::AllTime => "all",
    };
    let id: String = id
        .bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect();
    Some(format!(
        "/v1/games/{game}/leaderboards/{}/{id}?period={period}",
        provider.key()
    ))
}

/// The title and the rows. `remote` is there if the server was asked, and has
/// its answer when that has arrived.
pub(super) fn build(
    page: &Page,
    language: Language,
    remote: Option<Option<&Value>>,
) -> (String, Vec<Item>) {
    let title = match page {
        Page::Home => Text::Achievements,
        Page::Games => Text::PlayedGames,
        Page::Leaderboards => Text::Leaderboards,
        Page::Achievements => Text::Achievements,
        Page::History => Text::PlayHistory,
        Page::Profiles => Text::PlayerProfiles,
        Page::Account => Text::PlayerAccount,
        Page::Settings => Text::Settings,
        Page::Restore => Text::RestoreBackup,
        Page::Game(game) => {
            let name = with_store(|store| name_of(store, game));
            return (
                name.unwrap_or_default(),
                game_page(game, language, true, true),
            );
        }
        Page::Board {
            game, provider, id, ..
        } => {
            let name = with_store(|store| {
                let boards = store.leaderboards(game, Some(*provider))?;
                let board = boards.into_iter().find(|(_, board)| board.id == *id);
                Ok(board.map(|(_, board)| board.title).unwrap_or_default())
            });
            let title = name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| id.clone());
            return (title, board_page(page, language, remote));
        }
    };
    let items = match page {
        Page::Home => with_store(|store| home_page(store, language)).unwrap_or_default(),
        Page::Games => with_store(games_page).unwrap_or_default(),
        Page::Leaderboards => game_page(&current_game(), language, true, false),
        Page::Achievements => game_page(&current_game(), language, false, true),
        Page::History => with_store(history_page).unwrap_or_default(),
        Page::Profiles => with_store(|store| profiles_page(store, language)).unwrap_or_default(),
        Page::Account => account_page(language),
        Page::Settings => settings_page(language),
        _ => vec![
            Item::Note(language.text(Text::RestoreQuestion).to_string()),
            button(language, Text::RestoreBackup, Style::Red, Action::Restore),
            button(language, Text::Cancel, Style::Plain, Action::Back),
        ],
    };
    let items = if items.is_empty() {
        vec![Item::Note(language.text(Text::NothingYet).to_string())]
    } else {
        items
    };
    (language.text(title).to_string(), items)
}

fn button(language: Language, key: Text, style: Style, action: Action) -> Item {
    Item::Button(language.text(key).to_string(), style, action)
}
fn header(language: Language, key: Text) -> Item {
    Item::Header(language.text(key).to_string())
}
fn note(language: Language, key: Text) -> Item {
    Item::Note(language.text(key).to_string())
}

fn name_of(store: &Store, game: &str) -> store::Result<String> {
    let found = store
        .games()?
        .into_iter()
        .find(|summary| summary.game == game);
    Ok(found.map_or_else(|| game.to_string(), |summary| summary.name))
}

/// As hours and minutes.
fn duration(seconds: i64) -> String {
    format!("{}:{:02}", seconds / 3600, seconds / 60 % 60)
}

/// The date where the player is.
fn date(at: i64) -> String {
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

fn score_text(value: Score) -> String {
    value.to_json().to_string()
}

fn home_page(store: &mut Store, language: Language) -> store::Result<Vec<Item>> {
    let text = |key| language.text(key);
    let games = store.games()?;
    let points: i64 = games.iter().map(|game| game.points).sum();
    let unlocked: i64 = games.iter().map(|game| game.unlocked).sum();
    let mut items = Vec::new();
    let running = current_game();
    if let Some(game) = games.iter().find(|game| game.game == running) {
        let mut row = cell(
            game.name.clone(),
            format!("{} / {}", game.unlocked, game.achievements),
        );
        if game.achievements > 0 {
            row.progress = Some(game.unlocked as f32 / game.achievements as f32);
        }
        items.push(row.opens(Page::Game(running)));
        items.push(Item::Note(String::new()));
    }
    items.extend([
        cell(store.profile()?.name, "").opens(Page::Profiles),
        Item::Cell(cell(text(Text::Achievements), unlocked)),
        Item::Cell(cell(text(Text::AchievementPoints), points)),
        cell(text(Text::PlayedGames), games.len()).opens(Page::Games),
        cell(text(Text::PlayHistory), "").opens(Page::History),
        Item::Note(String::new()),
    ]);
    // The database is in use here, so ask it instead of `sync`.
    let account = sync::account_in(store)?;
    if let Some(account) = &account {
        let unread = match sync::unread() {
            0 => String::new(),
            unread => unread.to_string(),
        };
        items.extend([
            cell(text(Text::PlayerPosts), "").does(Action::Website("posts")),
            cell(text(Text::PlayerNotifications), unread).does(Action::Website("notifications")),
            cell(text(Text::PlayerAccount), &account.user_name).opens(Page::Account),
        ]);
    } else {
        items.push(cell(text(Text::PlayerAccount), text(Text::SignIn)).opens(Page::Account));
    }
    items.push(cell(text(Text::Settings), "").opens(Page::Settings));
    Ok(items)
}

fn games_page(store: &mut Store) -> store::Result<Vec<Item>> {
    let games = store.games()?;
    Ok(games
        .into_iter()
        .map(|game| {
            let mut row = cell(game.name, "");
            row.detail = format!("{}  ·  {}", date(game.last_played), duration(game.seconds));
            if game.achievements > 0 {
                row.value = format!("{} / {}", game.unlocked, game.achievements);
                row.progress = Some(game.unlocked as f32 / game.achievements as f32);
            }
            row.opens(Page::Game(game.game))
        })
        .collect())
}

fn game_page(
    game: &str,
    language: Language,
    with_leaderboards: bool,
    with_achievements: bool,
) -> Vec<Item> {
    let text = |key| language.text(key);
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
    let mut items = Vec::new();
    if with_leaderboards && with_achievements {
        if let Some(game) = summary {
            items.extend([
                Item::Cell(cell(
                    text(Text::Achievements),
                    format!("{} / {}", game.unlocked, game.achievements),
                )),
                Item::Cell(cell(
                    text(Text::AchievementPoints),
                    format!("{} / {}", game.points, game.total_points),
                )),
                Item::Cell(cell(text(Text::PlayTime), duration(game.seconds))),
                Item::Cell(cell(text(Text::TimesPlayed), game.launches)),
            ]);
        }
    }
    if boards.is_empty() && achievements.is_empty() {
        items.push(note(language, Text::NoAchievements));
        return items;
    }
    if with_leaderboards && !boards.is_empty() {
        items.push(header(language, Text::Leaderboards));
        for (provider, board, best) in boards {
            let title = if board.title.is_empty() {
                board.id.clone()
            } else {
                board.title
            };
            let value = best.map_or(String::new(), |best| best_text(best.value, &best.display));
            let mut row = cell(title, value);
            row.detail = provider.title().to_string();
            items.push(row.opens(Page::Board {
                game: game.to_string(),
                provider,
                id: board.id,
                period: Period::AllTime,
            }));
        }
    }
    if with_achievements {
        let (unlocked, locked): (Vec<_>, Vec<_>) = achievements
            .iter()
            .partition(|achievement| achievement.is_unlocked());
        for (key, list) in [
            (Text::UnlockedAchievements, unlocked),
            (Text::LockedAchievements, locked),
        ] {
            if !list.is_empty() {
                items.push(header(language, key));
                items.extend(list.into_iter().map(|one| achievement_row(one, language)));
            }
        }
    }
    items
}

fn best_text(value: Score, display: &str) -> String {
    match display {
        "" => score_text(value),
        display => display.to_string(),
    }
}

fn achievement_row(achievement: &Achievement, language: Language) -> Item {
    let definition = &achievement.definition;
    let is_unlocked = achievement.is_unlocked();
    let mut row = Cell {
        medal: Some(is_unlocked),
        ..Cell::default()
    };
    if definition.points > 0 {
        row.value = definition.points.to_string();
    }
    if definition.hidden && !is_unlocked {
        row.title = language.text(Text::HiddenAchievement).to_string();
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
    if let Some(at) = achievement.unlocked_at {
        if !row.detail.is_empty() {
            row.detail.push('\n');
        }
        row.detail.push_str(&date(at));
    } else if achievement.percent > 0.0 {
        row.progress = Some((achievement.percent / 100.0) as f32);
    }
    Item::Cell(row)
}

fn board_page(page: &Page, language: Language, remote: Option<Option<&Value>>) -> Vec<Item> {
    let Page::Board {
        game,
        provider,
        id,
        period,
    } = page
    else {
        return Vec::new();
    };
    let periods = [
        (Period::Today, Text::PeriodToday, store::now() - DAY),
        (Period::Week, Text::PeriodWeek, store::now() - 7 * DAY),
        (Period::AllTime, Text::PeriodAll, 0),
    ];
    let selected = periods
        .iter()
        .position(|(one, ..)| one == period)
        .unwrap_or(2);
    let segments = periods.iter().map(|(period, key, _)| {
        let page = Page::Board {
            game: game.clone(),
            provider: *provider,
            id: id.clone(),
            period: *period,
        };
        (language.text(*key).to_string(), Action::Replace(page))
    });
    let mut items = vec![Item::Segments(segments.collect(), selected)];

    items.push(header(language, Text::MyScores));
    let since = periods[selected].2;
    let scores = with_store(|store| store.scores(game, *provider, id, since, SCORES));
    let scores = scores.unwrap_or_default();
    if scores.is_empty() {
        items.push(note(language, Text::NothingYet));
    }
    for (index, score) in scores.into_iter().enumerate() {
        let value = best_text(score.value, &score.display);
        items.push(Item::Cell(cell(
            format!("{}.  {}", index + 1, date(score.at)),
            value,
        )));
    }

    items.push(header(language, Text::AllPlayers));
    let Some(answer) = remote else {
        items.push(note(language, Text::AllPlayersNote));
        return items;
    };
    let Some(answer) = answer else {
        items.push(note(language, Text::LoadingScores));
        return items;
    };
    if let Some(error) = answer["error"].as_str() {
        items.push(Item::Note(error.to_string()));
        return items;
    }
    let rows = answer["scores"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if rows.is_empty() {
        items.push(note(language, Text::NothingYet));
    }
    for row in rows {
        let name = row["player"]["username"].as_str().unwrap_or("?");
        let value = match &row["value"] {
            Value::String(value) => value.clone(),
            value => value.to_string(),
        };
        let mut shown = cell(format!("{}.  {name}", row["rank"]), value);
        shown.is_checked = row["player"]["is_me"] == true;
        items.push(Item::Cell(shown));
    }
    items
}

fn history_page(store: &mut Store) -> store::Result<Vec<Item>> {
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
                row.medal = Some(is_unlocked);
                row
            }
            ("score", Some(value)) => cell(name, score_text(value)),
            ("session", Some(Score::Int(seconds))) => cell("▶", duration(seconds)),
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

fn profiles_page(store: &mut Store, language: Language) -> store::Result<Vec<Item>> {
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
    items.push(note(language, Text::ProfilesNote));
    items.push(button(
        language,
        Text::NewProfile,
        Style::Plain,
        Action::NewProfile,
    ));
    Ok(items)
}

fn account_page(language: Language) -> Vec<Item> {
    let text = |key| language.text(key);
    let account = sync::account();
    let mut items = Vec::new();
    if let (Some(account), true) = (&account, sync::is_signed_in()) {
        let status = match with_store(|store| store.pending_count()) {
            Some(0) => text(Text::SyncDone).to_string(),
            Some(waiting) => language.format(Text::SyncWaiting, &[&waiting.to_string()]),
            None => String::new(),
        };
        items.extend([
            Item::Cell(cell(text(Text::PlayerAccount), &account.user_name)),
            Item::Cell(cell(text(Text::ServerAddress), short(&account.server))),
            Item::Cell(cell(text(Text::SyncStatus), status)),
        ]);
        if let Some(error) = sync::last_error() {
            items.push(Item::Note(error));
        }
        items.push(button(
            language,
            Text::SyncNow,
            Style::Plain,
            Action::Synchronize,
        ));
        items.push(button(
            language,
            Text::OpenWebsite,
            Style::Plain,
            Action::Website(""),
        ));
        items.push(button(language, Text::SignOut, Style::Red, Action::SignOut));
        return items;
    }
    match sync::sign_in_state() {
        sync::SignIn::Starting => return vec![note(language, Text::LoadingScores)],
        sync::SignIn::Code { code, url } => {
            return vec![
                note(language, Text::SignInCode),
                Item::Code(code),
                Item::Note(url.clone()),
                button(language, Text::OpenWebsite, Style::Blue, Action::Url(url)),
                button(language, Text::Cancel, Style::Plain, Action::CancelSignIn),
            ]
        }
        sync::SignIn::Failed(error) => items.push(Item::Note(error)),
        sync::SignIn::Idle if account.is_some() => items.push(note(language, Text::SignInAgain)),
        sync::SignIn::Idle => (),
    }
    if let Some(server) = sync::server() {
        items.push(Item::Cell(cell(text(Text::ServerAddress), short(&server))));
        items.push(note(language, Text::SignInNote));
        items.push(button(language, Text::SignIn, Style::Blue, Action::SignIn));
    }
    items.push(button(
        language,
        Text::PasteServer,
        Style::Plain,
        Action::PasteServer,
    ));
    items.push(note(language, Text::PasteServerNote));
    items
}

fn short(server: &str) -> &str {
    server.strip_prefix("https://").unwrap_or(server)
}

fn settings_page(language: Language) -> Vec<Item> {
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
        header(language, Text::AchievementBanners),
        toggle(Text::ShowBanners, settings.enabled, Switch::Banners),
        toggle(Text::BannerSound, settings.sound, Switch::Sound),
        toggle(Text::BannerBottom, settings.at_bottom, Switch::Bottom),
        toggle(Text::BannerPosts, settings.posts, Switch::Posts),
        cell(language.text(Text::BannerSeconds), settings.seconds).does(Action::Seconds),
        header(language, Text::BackupTitle),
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

// How they look

/// Where the text of a cell begins.
fn left(cell: &Cell) -> f32 {
    if cell.medal.is_some() {
        48.0
    } else {
        PADDING
    }
}
/// The space on the right, for what isn't text.
fn right(cell: &Cell) -> f32 {
    if cell.switch.is_some() {
        87.0
    } else if cell.is_checked || opens_something(cell) {
        28.0
    } else {
        PADDING
    }
}
fn opens_something(cell: &Cell) -> bool {
    matches!(cell.action, Some(Action::Open(_) | Action::Website(_)))
}
fn value_width(cell: &Cell, width: f32) -> f32 {
    if cell.value.is_empty() {
        return 0.0;
    }
    let space = width - left(cell) - right(cell);
    (text_width(&cell.value, 16.0, false) + 8.0).min(space * 0.6)
}
fn detail_lines(cell: &Cell, width: f32) -> Vec<String> {
    if cell.detail.is_empty() {
        return Vec::new();
    }
    let space = width - left(cell) - right(cell) - value_width(cell, width);
    wrap(&cell.detail, 13.0, space, 6)
}

pub(super) fn height(item: &Item, width: f32) -> f32 {
    match item {
        Item::Header(_) => 26.0,
        Item::Note(text) if text.is_empty() => 2.0,
        Item::Note(text) => wrap(text, 14.0, width - 20.0, 12).len() as f32 * 18.0 + 2.0,
        Item::Cell(cell) => {
            let lines = detail_lines(cell, width).len() as f32;
            let progress = if cell.progress.is_some() { 12.0 } else { 0.0 };
            44.0 + if lines > 0.0 { lines * 16.0 - 2.0 } else { 0.0 } + progress
        }
        Item::Code(_) => 64.0,
        Item::Button(..) => 44.0,
        Item::Segments(..) => 32.0,
    }
}

pub(super) fn render(
    canvas: &mut Canvas,
    item: &Item,
    size: (f32, f32),
    edges: Edges,
    pressed: bool,
) {
    let (width, height) = size;
    match item {
        Item::Header(text) => {
            canvas.text(text, (9.0, 5.0), 17.0, width - 18.0, WHITE);
            canvas.text(text, (9.0, 4.0), 17.0, width - 18.0, HEADER);
        }
        Item::Note(text) => {
            for (index, line) in wrap(text, 14.0, width - 20.0, 12).iter().enumerate() {
                let y = index as f32 * 18.0;
                let x = ((width - text_width(line, 14.0, false)) / 2.0).max(0.0);
                canvas.plain_text(line, (x, y + 1.0), 14.0, width, WHITE);
                canvas.plain_text(line, (x, y), 14.0, width, HEADER);
            }
        }
        Item::Code(code) => {
            let whole = Edges {
                first: true,
                last: true,
            };
            draw_group(canvas, size, whole, |_| WHITE);
            let x = ((width - text_width(code, 34.0, true)) / 2.0).max(0.0);
            canvas.text(code, (x, 13.0), 34.0, width, VALUE);
        }
        Item::Button(label, style, _) => {
            let (from, to, ink) = button_colors(*style);
            canvas.fill(
                |x, y| rounded_rect((x, y), size, 0.0, RADIUS),
                |_, _| ([0.45, 0.48, 0.53], 1.0),
            );
            canvas.fill(
                |x, y| rounded_rect((x, y), size, 1.0, RADIUS),
                |_, y| {
                    let mut color = mix(from, to, y / height);
                    if *style != Style::Plain && y < height / 2.0 {
                        color = mix(color, WHITE, 0.18);
                    }
                    (
                        if pressed {
                            mix(color, BLACK, 0.3)
                        } else {
                            color
                        },
                        1.0,
                    )
                },
            );
            let x = ((width - text_width(label, 17.0, true)) / 2.0).max(8.0);
            canvas.text(label, (x, 13.0), 17.0, width - 16.0, ink);
        }
        Item::Segments(parts, selected) => {
            let part = width / parts.len() as f32;
            canvas.fill(
                |x, y| rounded_rect((x, y), size, 0.0, 6.0),
                |_, _| ([0.45, 0.48, 0.53], 1.0),
            );
            canvas.fill(
                |x, y| rounded_rect((x, y), size, 1.0, 6.0),
                |x, y| {
                    let (from, to, _) = if (x / part) as usize == *selected {
                        button_colors(Style::Blue)
                    } else {
                        button_colors(Style::Plain)
                    };
                    let is_line = x % part < 1.0 && x > 2.0;
                    let color = mix(from, to, y / height);
                    (
                        if is_line {
                            mix(color, BLACK, 0.3)
                        } else {
                            color
                        },
                        1.0,
                    )
                },
            );
            for (index, (label, _)) in parts.iter().enumerate() {
                let ink = if index == *selected { WHITE } else { HEADER };
                let wide = text_width(label, 13.0, true).min(part - 6.0);
                let x = part * index as f32 + (part - wide) / 2.0;
                canvas.text(label, (x, 9.0), 13.0, part - 6.0, ink);
            }
        }
        Item::Cell(cell) => draw_cell(canvas, cell, size, edges, pressed),
    }
}

/// The white area of a group of cells, or the part of it that this one has.
fn draw_group(
    canvas: &mut Canvas,
    (width, height): (f32, f32),
    edges: Edges,
    color: impl Fn(f32) -> Color,
) {
    // The part that isn't round goes on above and below.
    let above = if edges.first { 0.0 } else { 20.0 };
    let below = if edges.last { 0.0 } else { 20.0 };
    let whole = (width, height + above + below);
    canvas.fill(
        |x, y| rounded_rect((x, y + above), whole, 0.0, RADIUS),
        |_, _| ([0.67, 0.68, 0.7], 1.0),
    );
    canvas.fill(
        |x, y| rounded_rect((x, y + above), whole, 1.0, RADIUS),
        |_, y| {
            let is_line = !edges.last && y >= height - 1.0;
            (
                if is_line {
                    [0.8, 0.81, 0.82]
                } else {
                    color(y / height)
                },
                1.0,
            )
        },
    );
}

fn draw_cell(canvas: &mut Canvas, cell: &Cell, size: (f32, f32), edges: Edges, pressed: bool) {
    let (width, height) = size;
    draw_group(canvas, size, edges, |t| {
        if pressed {
            mix([0.02, 0.55, 0.96], [0.0, 0.36, 0.9], t)
        } else {
            [0.97, 0.97, 0.97]
        }
    });
    let ink = |color| if pressed { WHITE } else { color };
    if let Some(golden) = cell.medal {
        draw_medal(canvas, (26.0, height / 2.0), 15.0, golden);
    }
    let (left, right) = (left(cell), right(cell));
    let value = value_width(cell, width);
    let space = width - left - right - value;
    let lines = detail_lines(cell, width);
    let top = if lines.is_empty() { 13.0 } else { 8.0 };
    canvas.text(&cell.title, (left, top), 17.0, space, ink(BLACK));
    for (index, line) in lines.iter().enumerate() {
        let y = 29.0 + index as f32 * 16.0;
        canvas.plain_text(line, (left, y), 13.0, space, ink(GRAY));
    }
    if value > 0.0 {
        let wide = text_width(&cell.value, 16.0, false).min(value);
        let y = if lines.is_empty() {
            14.0
        } else {
            (height - 18.0) / 2.0
        };
        canvas.plain_text(
            &cell.value,
            (width - right - wide, y),
            16.0,
            value,
            ink(VALUE),
        );
    }
    if let Some(progress) = cell.progress {
        draw_progress(
            canvas,
            (left, height - 16.0),
            width - left - right,
            progress,
        );
    }
    if let Some(is_on) = cell.switch {
        draw_switch(canvas, (width - 87.0, (height - 27.0) / 2.0), is_on);
    } else if cell.is_checked || opens_something(cell) {
        let middle = (width - 15.0, height / 2.0);
        // A chevron, or a check mark: two lines each.
        let lines: [[f32; 4]; 2] = if cell.is_checked {
            [[-6.0, 0.0, -2.0, 4.5], [-2.0, 4.5, 6.0, -5.5]]
        } else {
            [[-2.5, -5.0, 2.5, 0.0], [2.5, 0.0, -2.5, 5.0]]
        };
        let color = if cell.is_checked {
            VALUE
        } else {
            [0.5, 0.5, 0.52]
        };
        canvas.fill(
            |x, y| {
                let (x, y) = (x - middle.0, y - middle.1);
                let distance = |[ax, ay, bx, by]: [f32; 4]| {
                    let (dx, dy) = (bx - ax, by - ay);
                    let t = ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy);
                    let t = t.clamp(0.0, 1.0);
                    (x - ax - t * dx).hypot(y - ay - t * dy)
                };
                distance(lines[0]).min(distance(lines[1])) - 1.4
            },
            |_, _| (ink(color), 1.0),
        );
    }
}

/// `UIProgressView`
fn draw_progress(canvas: &mut Canvas, at: (f32, f32), width: f32, progress: f32) {
    let size = (width, 9.0);
    let done = width * progress.clamp(0.0, 1.0);
    canvas.fill(
        |x, y| rounded_rect((x - at.0, y - at.1), size, 0.0, 4.5),
        |_, _| ([0.55, 0.57, 0.6], 1.0),
    );
    canvas.fill(
        |x, y| rounded_rect((x - at.0, y - at.1), size, 1.0, 4.5),
        |x, y| {
            let t = (y - at.1) / 9.0;
            let color = if x - at.0 < done {
                mix([0.5, 0.68, 0.95], [0.16, 0.4, 0.82], t)
            } else {
                mix([0.82, 0.83, 0.85], [0.98, 0.98, 0.98], t)
            };
            (color, 1.0)
        },
    );
}

/// `UISwitch` as it was in iOS 5 and 6.
fn draw_switch(canvas: &mut Canvas, at: (f32, f32), is_on: bool) {
    let size = (77.0, 27.0);
    let shape =
        |inset: f32| move |x: f32, y: f32| rounded_rect((x - at.0, y - at.1), size, inset, 13.5);
    canvas.fill(shape(0.0), |_, _| ([0.5, 0.52, 0.55], 1.0));
    canvas.fill(shape(1.0), |_, y| {
        let t = (y - at.1) / size.1;
        let color = if is_on {
            mix([0.0, 0.32, 0.78], [0.35, 0.62, 0.95], t)
        } else {
            mix([0.8, 0.8, 0.81], [0.98, 0.98, 0.98], t)
        };
        (color, 1.0)
    });
    let knob = (at.0 + if is_on { size.0 - 13.5 } else { 13.5 }, at.1 + 13.5);
    // The signs that switches have for people who want labels.
    let sign = (at.0 + if is_on { 24.0 } else { 53.0 }, knob.1);
    canvas.fill(
        |x, y| {
            let (x, y) = (x - sign.0, y - sign.1);
            if is_on {
                (x.abs() - 1.0).max(y.abs() - 6.0)
            } else {
                (x.hypot(y) - 5.0).abs() - 1.0
            }
        },
        |_, _| (if is_on { WHITE } else { [0.45, 0.45, 0.47] }, 1.0),
    );
    let circle = |radius: f32| move |x: f32, y: f32| (x - knob.0).hypot(y - knob.1) - radius;
    canvas.fill(circle(13.5), |_, _| ([0.52, 0.54, 0.57], 1.0));
    canvas.fill(circle(12.5), |_, y| {
        (
            mix([0.85, 0.85, 0.86], [1.0, 1.0, 1.0], (y - at.1) / size.1),
            1.0,
        )
    });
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
        let row = format!("{:?}", achievement_row(&achievement, Language::English));
        assert!(row.contains("Hidden achievement") && !row.contains("utler"));
        achievement.unlocked_at = Some(5);
        let row = format!("{:?}", achievement_row(&achievement, Language::English));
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
        assert_eq!(remote_path(&page).unwrap(), expected);
    }

    #[test]
    fn long_texts_get_more_lines() {
        let mut row = cell("Title", "");
        assert_eq!(height(&Item::Cell(row.clone()), 300.0), 44.0);
        row.detail = "Collect all of the coins ".repeat(6);
        let narrow = height(&Item::Cell(row.clone()), 300.0);
        let wide = height(&Item::Cell(row), 900.0);
        assert!(narrow > wide && wide > 44.0);
    }
}
