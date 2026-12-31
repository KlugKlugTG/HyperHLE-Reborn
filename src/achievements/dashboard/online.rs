/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The pages about other players: posts, profiles, rankings, challenges and
//! notifications, and those for the account. All of it comes from the
//! achievement server, see `achievement-server/docs/api.md`.

use super::super::metadata::readable;
use super::super::store::{now, Provider};
use super::form::{Field, Form, Kind};
use super::icons::Icon;
use super::items::{self, Cell, Comment, Count, Face, Fill, Item, Left, Plate, Style, Writing};
use super::pages::{
    cell, confirm, date, date_time, duration, escape, grouped, inline_field, password_field,
    percent, rows_of, Context, Items, SERVER,
};
use super::texts::T;
use super::{Action, Filters, Page, Period, Request, Sheet, Then, COMMENT, SEARCH};
use crate::environment::app_picker::localization::Text;
use serde_json::{json, Value};
use std::collections::HashMap;

const DAY: i64 = 24 * 60 * 60;

/// A button for the bar.
pub(super) type BarButton = Option<(String, Option<Icon>, Action)>;

pub(super) fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}
fn number(value: &Value) -> i64 {
    value.as_i64().unwrap_or_default()
}
fn is_true(value: &Value) -> bool {
    // The database has no other truth than 1.
    *value == true || value.as_i64().is_some_and(|value| value != 0)
}
pub(super) fn filled(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}
pub(super) fn join(parts: impl IntoIterator<Item = Option<String>>) -> String {
    let parts: Vec<_> = parts
        .into_iter()
        .flatten()
        .filter(|t| !t.is_empty())
        .collect();
    parts.join(" · ")
}

pub(super) fn game_path(game: &str) -> String {
    format!("/v1/games/{}", escape(game))
}

/// How long ago something was.
pub(super) fn ago(context: &Context, at: i64) -> String {
    let passed = now() - at;
    let with = |key, number: i64| context.with(key, &[&number.to_string()]);
    match passed {
        ..60 => context.t(T::Now),
        60..3600 => with(T::Minutes, passed / 60),
        3600..DAY => with(T::Hours, passed / 3600),
        _ if passed < 7 * DAY => with(T::Days, passed / DAY),
        _ => date(at),
    }
}

pub(super) fn face(context: &Context, player: &Value) -> Face {
    Face {
        name: player["username"]
            .as_str()
            .map_or_else(|| context.t(T::DeletedAccount), ToString::to_string),
        picture: player["avatar"].as_str().map(ToString::to_string),
        online: is_true(&player["online"]),
    }
}

/// What a player does now, or when they were there.
fn presence(context: &Context, player: &Value) -> String {
    if let Some(game) = player["game"]["name"].as_str() {
        context.with(T::Plays, &[game])
    } else if is_true(&player["online"]) {
        context.t(T::Online)
    } else if let Some(at) = player["last_seen"].as_i64() {
        context.with(T::Seen, &[&ago(context, at)])
    } else {
        String::new()
    }
}

/// One member in a list.
fn player_cell(context: &Context, player: &Value) -> Cell {
    let face = face(context, player);
    let mut row = cell(face.name.clone(), "").detail(presence(context, player));
    if let Some(points) = player["points"].as_i64() {
        row.value = format!("{} P", grouped(points));
    }
    row.left = Left::Face(face);
    let id = player["id"].as_str().map(ToString::to_string);
    row.action = id.map(|id| Action::Open(Page::Player(Some(id))));
    row
}

/// Adds a group with a title. If it's empty, a note takes its place.
fn group(items: &mut Vec<Item>, title: String, rows: Vec<Item>, none: Option<String>) {
    if rows.is_empty() && none.is_none() {
        return;
    }
    if title.is_empty() {
        if !items.is_empty() {
            items.push(Item::Note(String::new()));
        }
    } else {
        items.push(Item::Header(title));
    }
    if rows.is_empty() {
        items.push(Item::Note(none.unwrap_or_default()));
    }
    items.extend(rows);
}

fn score(value: &Value, format: &Value) -> String {
    let text = match value {
        Value::String(text) => text.clone(),
        value => value.to_string(),
    };
    let (unit, digits) = match format.as_str().unwrap_or_default() {
        "seconds" => (1.0, 0),
        "centiseconds" => (100.0, 2),
        "milliseconds" => (1000.0, 3),
        _ => return text.parse().map(grouped).unwrap_or(text),
    };
    let Ok(total) = text.parse::<f64>() else {
        return text;
    };
    let total = total / unit;
    let minutes = (total / 60.0).floor();
    let width = if digits == 0 { 2 } else { digits + 3 };
    format!("{minutes}:{:0width$.digits$}", total - minutes * 60.0)
}

/// A part of a page that can be turned to something else.
fn parts(
    context: &Context,
    labels: Vec<String>,
    selected: usize,
    change: impl Fn(&mut Filters, usize),
) -> Item {
    let parts = labels.into_iter().enumerate().map(|(index, label)| {
        let mut filters = context.filters;
        change(&mut filters, index);
        (label, Action::Filter(Box::new(filters)))
    });
    Item::Segments(parts.collect(), selected)
}
fn toggle(context: &Context, label: T, is_on: bool, change: impl Fn(&mut Filters)) -> Item {
    let mut row = cell(context.t(label), "");
    row.switch = Some(is_on);
    let mut filters = context.filters;
    change(&mut filters);
    row.does(Action::Filter(Box::new(filters)))
}
fn periods(context: &Context) -> Vec<String> {
    vec![
        context.text(Text::PeriodAll),
        context.t(T::Season),
        context.t(T::Month),
        context.text(Text::PeriodWeek),
        context.text(Text::PeriodToday),
    ]
}

fn send(request: Request) -> Action {
    Action::Send(Box::new(request))
}
pub(super) fn fill(form: Form) -> Action {
    Action::Fill(Box::new(form))
}

pub(super) fn page(context: &Context, page: &Page) -> (String, Items) {
    let t = |key| context.t(key);
    match page {
        Page::Post(id) => (t(T::Post), post_page(context, *id)),
        Page::PlayerGames(id) => (context.text(Text::PlayedGames), library(context, id)),
        Page::PlayerGame(id, game) => {
            let path = format!("/v1/players/{id}/achievements?game={}", escape(game));
            let items = context
                .get(&path)
                .map(|data| achievements(context, rows_of(data)));
            (context.text(Text::Achievements), items)
        }
        Page::PlayerScores(id) => (t(T::BestScores), scores(context, id)),
        Page::PlayerPosts(id) => {
            let path = format!("/v1/posts?sort=new&author={id}");
            (
                context.text(Text::PlayerPosts),
                post_list(context, &path, T::NothingWritten),
            )
        }
        Page::Compare(id) => (t(T::Compare), compare(context, id)),
        Page::Rankings => (context.text(Text::Leaderboards), rankings(context)),
        Page::Challenges => (t(T::Challenges), challenges(context)),
        Page::Challenge(id) => (t(T::Challenge), challenge(context, *id)),
        Page::Following => (t(T::Following), following(context)),
        Page::Notifications => (
            context.text(Text::PlayerNotifications),
            notifications(context),
        ),
        Page::Statistics => (t(T::Statistics), statistics(context)),
        Page::Search => (t(T::Search), search(context)),
        Page::Privacy => (t(T::Privacy), privacy(context)),
        Page::Security => (t(T::Security), security(context)),
        Page::Devices => (t(T::Devices), devices(context)),
        Page::Decisions => (t(T::Decisions), decisions(context)),
        Page::Contribute => ("Achievement Database".to_string(), contribute(context)),
        Page::ServerStatus => (t(T::ServerStatus), server_status(context)),
        _ => (String::new(), Ok(Vec::new())),
    }
}

/// What the first page has besides what is on this device.
pub(super) fn home(context: &Context, items: &mut Vec<Item>) {
    let news = context.maybe("/v1/announcements").map_or(&[][..], rows_of);
    let rows = news.iter().take(3).map(|entry| {
        let text = format!("{}\n{}", date(number(&entry["at"])), string(&entry["text"]));
        Item::Text(string(&entry["title"]), text)
    });
    group(items, context.t(T::News), rows.collect(), None);
    if let Some(people) = context.maybe("/v1/following") {
        let online = rows_of(&people["following"])
            .iter()
            .filter(|player| is_true(&player["online"]));
        let rows = online
            .take(5)
            .map(|player| Item::Cell(player_cell(context, player)));
        group(items, context.t(T::Online), rows.collect(), None);
    }
    items.push(Item::Header(context.t(T::HotPosts)));
    match post_list(context, "/v1/posts?sort=hot", T::NoPosts) {
        Ok(rows) | Err(rows) => items.extend(rows),
    }
}

// Posts

pub(super) fn posts(context: &Context) -> Items {
    let Filters {
        posts_followed,
        posts_order,
        posts_period,
        ..
    } = context.filters;
    if !context.is_signed_in {
        return context.get("/v1/posts").map(|_| Vec::new());
    }
    let t = |key| context.t(key);
    let mut items = vec![
        parts(
            context,
            vec![t(T::All), t(T::Following)],
            usize::from(posts_followed),
            |filters, index| filters.posts_followed = index == 1,
        ),
        parts(
            context,
            vec![t(T::Hot), t(T::New), t(T::Top)],
            posts_order,
            |filters, index| filters.posts_order = index,
        ),
    ];
    let mut path = "/v1/posts?sort=".to_string();
    path.push_str(["hot", "new", "top"][posts_order]);
    if posts_order == 2 {
        items.push(parts(
            context,
            vec![
                context.text(Text::PeriodToday),
                context.text(Text::PeriodWeek),
                t(T::Month),
                context.text(Text::PeriodAll),
            ],
            posts_period,
            |filters, index| filters.posts_period = index,
        ));
        path.push_str("&period=");
        path.push_str(["day", "week", "month", "all"][posts_period]);
    }
    if posts_followed {
        path.push_str("&following=1");
    }
    let none = if posts_followed {
        T::NoFollowedPosts
    } else {
        T::NoPosts
    };
    match post_list(context, &path, none) {
        Ok(rows) | Err(rows) => items.extend(rows),
    }
    Ok(items)
}

fn post_list(context: &Context, path: &str, none: T) -> Items {
    let (rows, more) = context.list(path)?;
    if rows.is_empty() {
        return Ok(vec![Item::Note(context.t(none))]);
    }
    let mut items: Vec<Item> = rows
        .into_iter()
        .map(|post| post_item(context, post, false))
        .collect();
    items.extend(more);
    Ok(items)
}

/// Votes and the like, for a post or a comment.
fn writing(context: &Context, thing: &Value, is_post: bool, more: Action) -> Writing {
    let id = number(&thing["id"]);
    let vote = number(&thing["vote"]);
    let about = join([
        Some(ago(context, number(&thing["at"]))),
        thing["edited_at"].is_i64().then(|| context.t(T::Changed)),
    ]);
    // A second tap takes it back.
    let set = |value| {
        Some(Action::Vote(
            is_post,
            id,
            if vote == value { 0 } else { value },
        ))
    };
    let author = thing["player"]["id"].as_str().map(ToString::to_string);
    Writing {
        face: face(context, &thing["player"]),
        author: author.map(|id| Action::Open(Page::Player(Some(id)))),
        about,
        text: string(&thing["text"]),
        score: number(&thing["score"]),
        vote,
        up: set(1),
        down: set(-1),
        more: Some(more),
    }
}

fn post_item(context: &Context, post: &Value, is_alone: bool) -> Item {
    let id = number(&post["id"]);
    let game = post["game"]["id"].as_str().map(|game| {
        let name = string(&post["game"]["name"]);
        (name, Action::Open(Page::Game(game.to_string())))
    });
    let photo = post["image"]["id"].as_str().map(|photo| {
        let side = |name: &str| post["image"][name].as_f64().unwrap_or(1.0) as f32;
        (photo.to_string(), side("width"), side("height"))
    });
    Item::Post(Box::new(items::Post {
        writing: writing(context, post, true, post_actions(context, post, is_alone)),
        title: string(&post["title"]),
        game,
        photo,
        comments: grouped(number(&post["comments"])),
        open: (!is_alone).then_some(Action::Open(Page::Post(id))),
    }))
}

/// A sheet with these buttons, and one to close it.
pub(super) fn sheet(
    context: &Context,
    title: String,
    mut buttons: Vec<(String, Style, Action)>,
) -> Action {
    buttons.push((context.text(Text::Cancel), Style::Dark, Action::Dismiss));
    Action::Ask(Box::new(Sheet {
        title,
        text: String::new(),
        buttons,
    }))
}

fn follow_action(context: &Context, player: &Value) -> (String, Style, Action) {
    let path = format!("/v1/following/{}", string(&player["id"]));
    if is_true(&player["following"]) {
        let request = Request::new("DELETE", path, Value::Null);
        (context.t(T::Unfollow), Style::Plain, send(request))
    } else {
        let request = Request::new("PUT", path, Value::Null);
        (context.t(T::Follow), Style::Blue, send(request))
    }
}

fn post_actions(context: &Context, post: &Value, is_alone: bool) -> Action {
    let id = number(&post["id"]);
    let path = format!("/v1/posts/{id}");
    let player = &post["player"];
    let mut buttons = Vec::new();
    if player["id"].is_string() && context.me() == player["id"].as_str() {
        let form = text_form(context, T::ChangePost, &path, &post["text"], 10_000);
        buttons.push((context.t(T::Change), Style::Plain, fill(form)));
        let then = if is_alone { Then::Leave } else { Then::Reload };
        let delete = send(Request::new("DELETE", path, Value::Null).then(then));
        let ask = confirm(
            context,
            context.t(T::DeletePost),
            context.t(T::DeletePostNote),
            context.t(T::Delete),
            delete,
        );
        buttons.push((context.t(T::Delete), Style::Red, ask));
    } else {
        if player["id"].is_string() {
            let (label, style, action) = follow_action(context, player);
            buttons.push((label, style, action));
        }
        let form = report_form(context, "post", id.to_string());
        buttons.push((context.t(T::Report), Style::Plain, fill(form)));
    }
    sheet(context, String::new(), buttons)
}

/// Another text for a post or a comment.
fn text_form(context: &Context, title: T, path: &str, text: &Value, most: usize) -> Form {
    Form {
        title: context.t(title),
        note: String::new(),
        fields: vec![Field::new("text", "", Kind::Area)
            .value(string(text))
            .most(most)],
        button: context.t(T::Save),
        style: Style::Blue,
        request: Request::new("PATCH", path, json!({})),
    }
}

fn report_form(context: &Context, kind: &str, target: String) -> Form {
    let reasons = [
        ("spam", T::Spam),
        ("harassment", T::Harassment),
        ("cheating", T::Cheating),
        ("inappropriate", T::Inappropriate),
        ("impersonation", T::Impersonation),
        ("other", T::OtherReason),
    ];
    let reasons = reasons.map(|(value, key)| (value.to_string(), context.t(key)));
    Form {
        title: context.t(T::Report),
        note: context.t(T::ReportNote),
        fields: vec![
            Field::choice("reason", context.t(T::Reason), reasons.to_vec()),
            Field::new("text", context.t(T::MoreAboutIt), Kind::Area),
        ],
        button: context.t(T::Send),
        style: Style::Blue,
        request: Request::new(
            "POST",
            "/v1/reports",
            json!({ "kind": kind, "target": target }),
        )
        .then(Then::Tell(context.t(T::ThankYou), context.t(T::ReportSent))),
    }
}

/// A new post, about a game if there is one.
pub(super) fn write_action(context: &Context, game: Option<&str>) -> Action {
    let mut games = vec![(String::new(), context.t(T::NoGame))];
    let known = super::with_store(|store| store.games()).unwrap_or_default();
    // The server only knows those that were synchronized.
    let mut add = |id: &str, name: &str| {
        if !games.iter().any(|(known, _)| known == id) {
            games.push((id.to_string(), name.to_string()));
        }
    };
    if let Some(game) = game {
        let name = known.iter().find(|one| one.game == game);
        add(game, name.map_or(game, |one| &one.name));
    }
    for game in &known {
        add(&game.game, &game.name);
    }
    let running = super::super::current_game();
    let about = game.map_or(running, ToString::to_string);
    let about = games.iter().any(|(id, _)| *id == about).then_some(about);
    fill(Form {
        title: context.t(T::NewPost),
        note: String::new(),
        fields: vec![
            Field::new("title", "", Kind::Text)
                .hint(context.t(T::Title))
                .most(200),
            Field::new("text", "", Kind::Area)
                .hint(context.t(T::OptionalText))
                .most(10_000),
            Field::choice("game", context.t(T::Game), games)
                .value(about.unwrap_or_default())
                .optional(),
            Field::new("image", context.t(T::AddPhoto), Kind::Photo).optional(),
        ],
        button: context.t(T::Send),
        style: Style::Blue,
        request: Request::new("POST", "/v1/posts", json!({})).then(Then::OpenPost),
    })
}

fn post_page(context: &Context, id: i64) -> Items {
    let is_new = context.filters.comments_new;
    let sort = if is_new { "new" } else { "best" };
    let data = context.get(&format!("/v1/posts/{id}?sort={sort}"))?;
    let mut items = vec![post_item(context, &data["post"], true)];
    let field = inline_field(context.language, COMMENT, context.comment);
    items.push(Item::Field(field, COMMENT, context.cursor(COMMENT)));
    items.push(context.button(T::Send, Style::Blue, Action::SendComment(id)));

    let mut below: HashMap<i64, Vec<&Value>> = HashMap::new();
    for comment in rows_of(&data["comments"]) {
        below
            .entry(number(&comment["parent"]))
            .or_default()
            .push(comment);
    }
    let mut comments = Vec::new();
    // The first ones have no parent, which is read as 0.
    add_comments(context, id, &below, (0, 0), &mut comments);
    if comments.is_empty() {
        items.push(Item::Note(context.t(T::NoComments)));
        return Ok(items);
    }
    items.push(parts(
        context,
        vec![context.t(T::Best), context.t(T::New)],
        usize::from(is_new),
        |filters, index| filters.comments_new = index == 1,
    ));
    items.extend(comments);
    Ok(items)
}

/// Returns whether there were any to show.
fn add_comments(
    context: &Context,
    post: i64,
    below: &HashMap<i64, Vec<&Value>>,
    (parent, depth): (i64, usize),
    items: &mut Vec<Item>,
) -> bool {
    let mut has_any = false;
    for comment in below.get(&parent).into_iter().flatten() {
        let id = number(&comment["id"]);
        let is_folded = context.folded.contains(&id);
        let mut children = Vec::new();
        // The server sends 500 at most, so this isn't deep.
        let has_children = add_comments(context, post, below, (id, depth + 1), &mut children);
        let is_gone = is_true(&comment["gone"]);
        // A gap without answers is of no use.
        if is_gone && !has_children {
            continue;
        }
        has_any = true;
        let path = format!("/v1/comments/{id}");
        let is_mine =
            comment["player"]["id"].is_string() && context.me() == comment["player"]["id"].as_str();
        let buttons = if is_mine {
            let form = text_form(context, T::Comment, &path, &comment["text"], 5000);
            let delete = send(Request::new("DELETE", path, Value::Null));
            vec![
                (context.t(T::Change), Style::Plain, fill(form)),
                (context.t(T::Delete), Style::Red, delete),
            ]
        } else {
            let form = report_form(context, "comment", id.to_string());
            vec![(context.t(T::Report), Style::Plain, fill(form))]
        };
        let mut writing = writing(
            context,
            comment,
            false,
            sheet(context, String::new(), buttons),
        );
        if is_gone {
            writing.about = context.t(T::Deleted);
        }
        let answer = Form {
            title: context.t(T::Answer),
            note: format!("{}:\n{}", writing.face.name, writing.text),
            fields: vec![Field::new("text", "", Kind::Area).most(5000)],
            button: context.t(T::Send),
            style: Style::Blue,
            request: Request::new(
                "POST",
                format!("/v1/posts/{post}/comments"),
                json!({ "parent": id }),
            ),
        };
        items.push(Item::Comment(Box::new(Comment {
            writing,
            depth,
            is_folded: Some(is_folded),
            fold: Some(Action::Fold(id)),
            answer: Some((context.t(T::Answer), fill(answer))),
            is_gone,
        })));
        if !is_folded {
            items.extend(children);
        }
    }
    has_any
}

// Players

fn badge_color(name: &str) -> super::Color {
    match name {
        "gold" => [0.66, 0.46, 0.03],
        "silver" => [0.435, 0.465, 0.51],
        "bronze" => [0.59, 0.34, 0.165],
        "green" => [0.17, 0.49, 0.17],
        "red" => [0.69, 0.13, 0.13],
        "purple" => [0.43, 0.25, 0.64],
        _ => [0.2, 0.4, 0.71],
    }
}
pub(super) fn badges(badges: &Value) -> Option<Item> {
    let badges = rows_of(badges).iter().map(|badge| {
        let color = badge["color"].as_str().unwrap_or_default();
        (string(&badge["title"]), badge_color(color))
    });
    let badges: Vec<_> = badges.collect();
    (!badges.is_empty()).then_some(Item::Badges(badges))
}

pub(super) fn player(context: &Context, who: Option<&str>) -> (BarButton, String, Items) {
    let title = context.t(T::MyProfile);
    let id = match who {
        Some(id) => id.to_string(),
        None => match context.get("/v1/account") {
            Ok(me) => string(&me["id"]),
            Err(items) => return (None, title, Err(items)),
        },
    };
    let player = match context.get(&format!("/v1/players/{id}")) {
        Ok(player) => player,
        Err(items) => return (None, title, Err(items)),
    };
    let is_me = is_true(&player["is_me"]);
    let name = string(&player["username"]);
    if is_me {
        let button = context
            .maybe("/v1/account")
            .map(|me| (context.t(T::Edit), None, fill(profile_form(context, me))));
        return (button, title, Ok(profile(context, player, &id, true)));
    }
    let follow = follow_action(context, player);
    let report = fill(report_form(context, "user", id.clone()));
    let block = Request::new("PUT", format!("/v1/blocked/{id}"), Value::Null).then(Then::Leave);
    let block = confirm(
        context,
        context.with(T::BlockQuestion, &[&name]),
        context.t(T::BlockNote),
        context.t(T::Block),
        send(block),
    );
    let buttons = vec![
        follow,
        (context.t(T::Report), Style::Plain, report),
        (context.t(T::Block), Style::Red, block),
    ];
    let more = sheet(context, name.clone(), buttons);
    (
        Some((context.t(T::More), None, more)),
        name,
        Ok(profile(context, player, &id, false)),
    )
}

fn profile(context: &Context, player: &Value, id: &str, is_me: bool) -> Vec<Item> {
    let t = |key| context.t(key);
    let mut lines = vec![presence(context, player)];
    if lines[0].is_empty() {
        let since = date(number(&player["created_at"]));
        lines[0] = context.with(T::MemberSince, &[&since]);
    }
    if is_true(&player["staff"]) {
        lines.push(t(T::Team));
    }
    let mut items = vec![Item::Plate(Plate {
        face: face(context, player),
        verified: is_true(&player["verified"]),
        lines,
        text: string(&player["bio"]),
        action: None,
    })];
    items.extend(badges(&player["badges"]));
    if let Some(me) = context.maybe("/v1/account").filter(|_| is_me) {
        let action = avatar_action(context, me);
        if let Some(Item::Plate(plate)) = items.first_mut() {
            plate.action = Some(action.clone());
        }
        items.push(context.button(T::Picture, Style::Plain, action));
    }
    if !is_me {
        let (label, style, action) = follow_action(context, player);
        items.push(Item::Button(label, style, action));
    }
    if is_true(&player["private"]) {
        items.push(Item::Note(t(T::PrivateProfile)));
        return items;
    }
    let (achievements, statistics) = (&player["achievements"], &player["statistics"]);
    if achievements.is_object() {
        let count = |icon, number, label| Count {
            icon,
            number,
            label,
            action: None,
        };
        let sum = |name: &str| grouped(number(&achievements[name]));
        let rank = achievements["rank"].as_i64();
        items.push(Item::Counts(vec![
            count(
                Icon::Trophy,
                sum("unlocked"),
                context.text(Text::Achievements),
            ),
            count(
                Icon::Ranking,
                sum("points"),
                context.text(Text::AchievementPoints),
            ),
            count(Icon::Games, sum("completed_games"), t(T::CompletedGames)),
            count(
                Icon::Statistics,
                rank.map_or("–".to_string(), |rank| format!("#{rank}")),
                t(T::Rank),
            ),
        ]));
    }
    let page = |title: String, icon, page| cell(title, "").icon(icon).opens(page);
    let mut rows = Vec::new();
    let id = id.to_string();
    if achievements.is_object() {
        rows.push(page(
            context.text(Text::PlayedGames),
            Icon::Games,
            Page::PlayerGames(id.clone()),
        ));
        if !is_me {
            rows.push(page(
                t(T::CompareWithMe),
                Icon::Ranking,
                Page::Compare(id.clone()),
            ));
        }
    }
    if statistics.is_object() {
        rows.push(page(
            t(T::BestScores),
            Icon::Trophy,
            Page::PlayerScores(id.clone()),
        ));
    }
    let posts = number(&player["posts"]);
    let row = cell(context.text(Text::PlayerPosts), posts).icon(Icon::Posts);
    rows.push(row.opens(Page::PlayerPosts(id)));
    let karma = grouped(number(&player["karma"]));
    rows.push(Item::Cell(cell(t(T::Karma), karma).icon(Icon::Statistics)));
    let followers = cell(t(T::Followers), number(&player["followers"])).icon(Icon::Friends);
    rows.push(if is_me {
        followers.opens(Page::Following)
    } else {
        Item::Cell(followers)
    });
    group(&mut items, String::new(), rows, None);

    let favorites = rows_of(&player["favorite_games"]).iter().map(|game| {
        page(
            string(&game["name"]),
            Icon::Games,
            Page::Game(string(&game["id"])),
        )
    });
    group(&mut items, t(T::FavoriteGames), favorites.collect(), None);
    for (title, name) in [
        (T::NewestAchievements, "recent"),
        (T::RarestAchievements, "rarest"),
    ] {
        let rows = rows_of(&achievements[name]).iter().take(5);
        let rows = rows.map(|entry| unlocked_row(context, entry)).collect();
        group(&mut items, t(title), rows, None);
    }
    if statistics.is_object() {
        let seconds = |name: &str| duration(statistics[name].as_f64().unwrap_or(0.0) as i64);
        let rows = vec![
            Item::Cell(cell(t(T::Altogether), seconds("seconds"))),
            Item::Cell(cell(
                context.text(Text::PlayedGames),
                number(&statistics["games"]),
            )),
            Item::Cell(cell(
                context.text(Text::TimesPlayed),
                number(&statistics["launches"]),
            )),
            Item::Cell(cell(t(T::EachTime), seconds("average_seconds"))),
        ];
        group(&mut items, context.text(Text::PlayTime), rows, None);
        let days = rows_of(&statistics["days"]);
        if !days.is_empty() {
            items.push(Item::Header(t(T::Last30Days)));
            items.push(chart(context, days, now()));
        }
    }
    items
}

/// The play time of the last 30 days.
fn chart(context: &Context, days: &[Value], now: i64) -> Item {
    const DAYS: i64 = 30;
    // The server counts the days of Greenwich.
    let offset = crate::libc::time::host_utc_offset();
    let name = |back: i64| date(now - back * DAY - offset);
    let seconds: Vec<i64> = (0..DAYS)
        .rev()
        .map(|back| {
            let day = name(back);
            let found = days.iter().find(|entry| entry["day"] == day.as_str());
            found.map_or(0, |entry| number(&entry["seconds"]))
        })
        .collect();
    let highest = seconds.iter().copied().max().unwrap_or(0);
    // The line on top is a round number of hours, or of 10 minutes.
    let unit = if highest > 3600 { 3600 } else { 600 };
    let top = (highest + unit - 1).div_euclid(unit).max(1) * unit;
    let bars = seconds.iter().map(|&value| value as f32 / top as f32);
    Item::Chart(
        bars.collect(),
        duration(top),
        name(DAYS - 1),
        context.text(Text::PeriodToday),
    )
}

/// An achievement of someone, with its game.
fn unlocked_row(context: &Context, entry: &Value) -> Item {
    let title = if is_true(&entry["secret"]) {
        context.text(Text::HiddenAchievement)
    } else {
        filled(string(&entry["title"])).unwrap_or_else(|| readable(&string(&entry["id"])))
    };
    let mut row = cell(title, "").left(Left::Medal(true));
    row.detail = join([
        Some(string(&entry["game_name"])),
        entry["unlocked_at"].as_i64().map(date),
        entry["rarity"]
            .as_f64()
            .map(|rarity| context.with(T::HaveIt, &[&percent(rarity)])),
    ]);
    if number(&entry["points"]) > 0 {
        row.value = format!("{} P", number(&entry["points"]));
    }
    row.opens(Page::Game(string(&entry["game"])))
}

/// The achievements of a game, for one player.
pub(super) fn achievements(context: &Context, entries: &[Value]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut providers: Vec<&str> = Vec::new();
    for entry in entries {
        let provider = entry["provider"].as_str().unwrap_or_default();
        if !providers.contains(&provider) {
            providers.push(provider);
        }
    }
    for provider in providers {
        let entries = entries.iter().filter(|entry| entry["provider"] == provider);
        let entries: Vec<_> = entries.collect();
        let done = entries
            .iter()
            .filter(|entry| entry["unlocked_at"].is_i64())
            .count();
        let known = Provider::from_key(provider);
        let name = known.map_or(provider, |known| known.title());
        let title = format!("{name}: {done} / {}", entries.len());
        let rows = entries.into_iter().map(|entry| {
            let is_done = entry["unlocked_at"].is_i64();
            let is_secret = is_true(&entry["secret"]);
            let mut row = cell("", "").left(Left::Medal(is_done));
            row.title = if is_secret {
                context.text(Text::HiddenAchievement)
            } else {
                filled(string(&entry["title"])).unwrap_or_else(|| readable(&string(&entry["id"])))
            };
            let text = if is_done {
                filled(string(&entry["unlocked_text"]))
            } else {
                None
            };
            let text = text.unwrap_or_else(|| string(&entry["locked_text"]));
            let status = match entry["status"].as_str() {
                Some("imported") => Some(T::BeforeAccount),
                Some("offline") => Some(T::SentLater),
                Some("validated") => Some(T::SeenByServer),
                Some("reviewed") => Some(T::CheckedByPerson),
                _ => None,
            };
            let facts = join([
                entry["unlocked_at"].as_i64().map(|at| ago(context, at)),
                status.filter(|_| is_done).map(|key| context.t(key)),
                is_true(&entry["assisted"]).then(|| context.t(T::WithCheat)),
                is_true(&entry["suspicious"]).then(|| context.t(T::LooksOdd)),
                entry["rarity"]
                    .as_f64()
                    .map(|rarity| context.with(T::HaveIt, &[&percent(rarity)])),
            ]);
            let texts = [if is_secret { String::new() } else { text }, facts];
            let texts: Vec<_> = texts.into_iter().filter(|text| !text.is_empty()).collect();
            row.detail = texts.join("\n");
            let part = entry["percent"].as_f64().unwrap_or(0.0);
            if !is_done && part > 0.0 {
                row.progress = Some((part / 100.0) as f32);
            }
            if number(&entry["points"]) > 0 {
                row.value = format!("{} P", number(&entry["points"]));
            }
            Item::Cell(row)
        });
        let rows = rows.collect();
        group(&mut items, title, rows, None);
    }
    items
}

fn library(context: &Context, id: &str) -> Items {
    let games = context.get(&format!("/v1/players/{id}/games"))?;
    let rows = rows_of(games).iter().map(|game| {
        let mut row = cell(string(&game["name"]), "").icon(Icon::Games);
        let unlocked = number(&game["unlocked"]);
        row.detail = join([
            (unlocked > 0).then(|| format!("{}: {unlocked}", context.text(Text::Achievements))),
            Some(duration(number(&game["seconds"]))),
            game["last_at"].as_i64().map(|at| ago(context, at)),
        ]);
        if let Some(percent) = game["percent"].as_f64() {
            row.value = format!("{}%", percent.floor());
            row.progress = Some((percent / 100.0) as f32);
        }
        row.opens(Page::PlayerGame(id.to_string(), string(&game["id"])))
    });
    Ok(rows.collect())
}

fn scores(context: &Context, id: &str) -> Items {
    let rows = rows_of(context.get(&format!("/v1/players/{id}/scores"))?).iter();
    Ok(rows
        .map(|entry| {
            let board = string(&entry["leaderboard"]);
            let title = filled(string(&entry["title"])).unwrap_or_else(|| readable(&board));
            let row = cell(title, score(&entry["value"], &entry["format"]))
                .icon(Icon::Ranking)
                .detail(join([
                    Some(string(&entry["game_name"])),
                    entry["last_at"].as_i64().map(|at| ago(context, at)),
                ]));
            match entry["provider"].as_str().and_then(Provider::from_key) {
                Some(provider) => row.opens(Page::Board {
                    game: string(&entry["game"]),
                    provider,
                    id: board,
                    period: Period::AllTime,
                }),
                None => Item::Cell(row),
            }
        })
        .collect())
}

fn compare(context: &Context, id: &str) -> Items {
    let data = context.get(&format!("/v1/players/{id}/compare"))?;
    let me = context.maybe("/v1/account").unwrap_or(&Value::Null);
    let (mine, theirs) = (face(context, me), face(context, &data["player"]));
    let names = format!("{} : {}", mine.name, theirs.name);
    let mut items = vec![Item::Header(names)];
    let games = rows_of(&data["games"]);
    if games.is_empty() {
        items.push(Item::Note(context.text(Text::NothingYet)));
    }
    items.extend(games.iter().map(|game| {
        let count = |part: &Value| match part["unlocked"].as_i64() {
            Some(count) => count.to_string(),
            None => "–".to_string(),
        };
        let value = format!("{} : {}", count(&game["mine"]), count(&game["theirs"]));
        let points = |part: &Value| part["points"].as_i64().unwrap_or(0);
        let detail = format!(
            "{}: {} : {}",
            context.text(Text::AchievementPoints),
            points(&game["mine"]),
            points(&game["theirs"])
        );
        cell(string(&game["name"]), value)
            .icon(Icon::Games)
            .detail(detail)
            .opens(Page::Game(string(&game["id"])))
    }));
    Ok(items)
}

fn following(context: &Context) -> Items {
    let data = context.get("/v1/following")?;
    let rows = |name: &str| -> Vec<Item> {
        let players = rows_of(&data[name]).iter();
        players
            .map(|player| Item::Cell(player_cell(context, player)))
            .collect()
    };
    let mut items = Vec::new();
    let none = Some(context.t(T::NobodyFollowed));
    group(&mut items, context.t(T::YouFollow), rows("following"), none);
    let none = Some(context.t(T::Nobody));
    group(&mut items, context.t(T::FollowYou), rows("followers"), none);
    let blocked = rows_of(&data["blocked"]).iter().map(|player| {
        let mut row = player_cell(context, player).detail("");
        row.value = context.t(T::Unblock);
        let path = format!("/v1/blocked/{}", string(&player["id"]));
        row.does(send(Request::new("DELETE", path, Value::Null)))
    });
    group(&mut items, context.t(T::Blocked), blocked.collect(), None);
    Ok(items)
}

fn search(context: &Context) -> Items {
    let field = inline_field(context.language, SEARCH, context.search);
    let mut items = vec![Item::Field(field, SEARCH, context.cursor(SEARCH))];
    let text = escape(context.searched);
    let players = match context.get(&format!("/v1/players?q={text}")) {
        Ok(players) => rows_of(players),
        Err(instead) => {
            items.extend(instead);
            return Ok(items);
        }
    };
    let rows = players
        .iter()
        .map(|entry| Item::Cell(player_cell(context, &entry["player"])));
    let none = || Some(context.t(T::Nobody));
    group(&mut items, context.t(T::Members), rows.collect(), none());
    let games = context.maybe(&format!("/v1/games?q={text}"));
    let rows = games.map_or(&[][..], rows_of).iter();
    let rows = rows.map(|game| shared_game_row(context, game)).collect();
    group(&mut items, context.text(Text::PlayedGames), rows, None);
    Ok(items)
}

// Games

fn shared_game_row(context: &Context, game: &Value) -> Item {
    let count = |label: String, name: &str| match number(&game[name]) {
        0 => None,
        count => Some(format!("{label}: {count}")),
    };
    let detail = join([
        count(context.t(T::Members), "players"),
        count(context.text(Text::Achievements), "achievements"),
        count(context.text(Text::Leaderboards), "leaderboards"),
    ]);
    cell(string(&game["name"]), "")
        .icon(Icon::Games)
        .detail(detail)
        .opens(Page::Game(string(&game["id"])))
}

/// The games that anybody has played.
pub(super) fn all_games(context: &Context) -> Items {
    let (rows, more) = context.list("/v1/games")?;
    let mut items: Vec<Item> = rows
        .into_iter()
        .map(|game| shared_game_row(context, game))
        .collect();
    items.extend(more);
    Ok(items)
}

pub(super) fn game_facts(context: &Context, game: &str, data: &Value) -> Vec<Item> {
    let mut items = vec![
        Item::Cell(cell(context.t(T::Members), number(&data["players"]))),
        Item::Cell(cell(context.t(T::PlayingNow), number(&data["online"]))),
        Item::Cell(cell(
            context.text(Text::PlayTime),
            duration(number(&data["statistics"]["seconds"])),
        )),
    ];
    if let Some(me) = context.maybe("/v1/account") {
        let mut favorites: Vec<Value> = rows_of(&me["favorite_games"]).to_vec();
        let is_one = favorites.iter().any(|other| *other == game);
        if is_one {
            favorites.retain(|other| *other != game);
        } else {
            favorites.push(game.into());
        }
        let mut row = cell(context.t(T::Favorite), "");
        row.switch = Some(is_one);
        let body = json!({ "favorite_games": favorites });
        items.push(row.does(send(Request::new("PATCH", "/v1/account", body))));
    }
    if !is_true(&data["known"]) {
        items.push(Item::Note(context.t(T::NotInDatabase)));
    }
    items
}

pub(super) fn game_posts(context: &Context, game: &str, data: &Value) -> Vec<Item> {
    let mut items = Vec::new();
    let path = format!("/v1/posts?sort=hot&game={}", escape(game));
    if let Ok((rows, more)) = context.list(&path) {
        if !rows.is_empty() {
            items.push(Item::Header(context.text(Text::PlayerPosts)));
            items.extend(rows.into_iter().map(|post| post_item(context, post, false)));
            items.extend(more);
        }
    }
    let write = write_action(context, Some(game));
    items.push(context.button(T::WritePost, Style::Blue, write));
    if let Some(form) = challenge_form(context, game, data) {
        items.push(context.button(T::NewChallenge, Style::Plain, fill(form)));
    }
    items
}

/// The rows of a ranking, with medals for the first three.
fn ranking(context: &Context, rows: &[Value], value: impl Fn(&Value) -> String) -> Vec<Item> {
    let me = context.me();
    rows.iter()
        .map(|entry| {
            let player = &entry["player"];
            let mut row = player_cell(context, player).detail("");
            if entry["status"] == "validated" {
                row.detail = context.t(T::SeenByServer);
            }
            row.value = value(entry);
            if me.is_some() && player["id"].as_str() == me {
                row.fill = Fill::Mine;
            }
            let place = number(&entry["rank"]);
            row.left = Left::Place(place, face(context, player));
            Item::Cell(row)
        })
        .collect()
}

/// A leaderboard of a game.
pub(super) fn board(context: &Context, path: &str) -> Items {
    let filters = context.filters;
    let mut items = Vec::new();
    let data = context.get(path);
    if let Ok(data) = data {
        let value = |entry: &Value| score(&entry["value"], &data["format"]);
        if data["mine"].is_object() {
            let place = [
                number(&data["mine"]["rank"]).to_string(),
                number(&data["total"]).to_string(),
            ];
            let title = context.with(T::YouAreOf, &[&place[0], &place[1]]);
            let me = context.maybe("/v1/account").unwrap_or(&Value::Null);
            let mut row = cell(title, value(&data["mine"]));
            row.left = Left::Face(face(context, me));
            items.push(Item::Cell(row));
        }
        let rows = ranking(context, rows_of(&data["scores"]), value);
        let none = Some(context.t(T::BeTheFirst));
        group(&mut items, string(&data["game_name"]), rows, none);
    }
    if let Err(instead) = data {
        items.extend(instead);
        if !context.is_signed_in {
            return Err(items);
        }
    }
    items.push(Item::Note(String::new()));
    items.push(toggle(
        context,
        T::OnlyFollowed,
        filters.board_followed,
        |filters| filters.board_followed = !filters.board_followed,
    ));
    items.push(toggle(
        context,
        T::OnlySeen,
        filters.board_verified,
        |filters| filters.board_verified = !filters.board_verified,
    ));
    items.push(Item::Note(context.t(T::ResultsNote)));
    Ok(items)
}

fn rankings(context: &Context) -> Items {
    const COMPLETED: usize = 3;
    let filters = context.filters;
    let kind = filters.ranking;
    let mut items = vec![parts(
        context,
        vec![
            context.text(Text::AchievementPoints),
            context.text(Text::UnlockedAchievements),
            context.t(T::Rare),
            context.t(T::Completed),
            context.text(Text::PlayTime),
        ],
        kind,
        |filters, index| filters.ranking = index,
    )];
    let name = ["points", "achievements", "rare", "completed", "playtime"][kind];
    let mut path = format!("/v1/rankings/{name}?period=");
    // Nobody knows when a game was completed.
    if kind == COMPLETED {
        path.push_str("all");
    } else {
        let period = filters.ranking_period;
        items.push(parts(
            context,
            periods(context),
            period,
            |filters, index| filters.ranking_period = index,
        ));
        path.push_str(["all", "season", "month", "week", "day"][period]);
    }
    if filters.ranking_followed {
        path.push_str("&following=1");
    }
    match context.get(&path) {
        Err(instead) if !context.is_signed_in => return Err(instead),
        Err(instead) => items.extend(instead),
        Ok(data) => {
            let value = |entry: &Value| match name {
                "playtime" => duration(number(&entry["value"])),
                _ => grouped(number(&entry["value"])),
            };
            if data["mine"].is_object() {
                let place = number(&data["mine"]["rank"]).to_string();
                let me = context.maybe("/v1/account").unwrap_or(&Value::Null);
                let mut row = cell(context.with(T::YouAre, &[&place]), value(&data["mine"]));
                row.left = Left::Face(face(context, me));
                items.push(Item::Cell(row));
            }
            let rows = ranking(context, rows_of(&data["players"]), value);
            let none = Some(context.t(T::Nobody));
            group(&mut items, String::new(), rows, none);
        }
    }
    items.push(Item::Note(String::new()));
    items.push(toggle(
        context,
        T::OnlyFollowed,
        filters.ranking_followed,
        |filters| filters.ranking_followed = !filters.ranking_followed,
    ));
    items.push(Item::Note(context.t(T::BoardsNote)));
    Ok(items)
}

fn statistics(context: &Context) -> Items {
    let data = context.get("/v1/statistics")?;
    let sum = |title: String, name: &str| Item::Cell(cell(title, grouped(number(&data[name]))));
    let mut items = Vec::new();
    let rows = vec![
        sum(context.t(T::Altogether), "players"),
        sum(context.t(T::Online), "online"),
        sum(context.text(Text::PeriodToday), "active_day"),
        sum(context.text(Text::PeriodWeek), "active_week"),
        sum(context.t(T::Month), "active_month"),
    ];
    group(&mut items, context.t(T::Members), rows, None);
    let rows = vec![
        sum(context.text(Text::PlayedGames), "games"),
        sum(context.text(Text::UnlockedAchievements), "unlocks"),
        Item::Cell(cell(
            context.text(Text::PlayTime),
            duration(number(&data["seconds"])),
        )),
    ];
    group(&mut items, context.text(Text::PlayedGames), rows, None);
    let rows = rows_of(&data["most_played"]).iter().map(|game| {
        cell(string(&game["name"]), duration(number(&game["seconds"])))
            .icon(Icon::Games)
            .detail(format!(
                "{}: {}",
                context.t(T::Members),
                number(&game["players"])
            ))
            .opens(Page::Game(string(&game["id"])))
    });
    group(&mut items, context.t(T::MostPlayed), rows.collect(), None);
    let rows = rows_of(&data["rarest"]).iter();
    let rows = rows.map(|entry| unlocked_row(context, entry)).collect();
    group(&mut items, context.t(T::RarestAchievements), rows, None);
    if let Some(players) = context.maybe("/v1/players?q=") {
        let rows = rows_of(players)
            .iter()
            .map(|entry| Item::Cell(player_cell(context, &entry["player"])));
        group(&mut items, context.t(T::AllMembers), rows.collect(), None);
    }
    Ok(items)
}

// Challenges

fn challenge_form(context: &Context, game: &str, data: &Value) -> Option<Form> {
    let option = |entry: &Value, kind: &str, label: T| {
        let id = string(&entry["id"]);
        let title = filled(string(&entry["title"])).unwrap_or_else(|| readable(&id));
        let body = json!({ "provider": entry["provider"], kind: id });
        (body.to_string(), format!("{}: {title}", context.t(label)))
    };
    let boards = rows_of(&data["leaderboards"]).iter();
    let goals = rows_of(&data["achievements"]).iter();
    let options: Vec<_> = boards
        .map(|board| option(board, "leaderboard", T::BestScore))
        .chain(
            goals
                .filter(|entry| !is_true(&entry["secret"]))
                .map(|entry| option(entry, "achievement", T::WhoIsFirst)),
        )
        .collect();
    if options.is_empty() {
        return None;
    }
    let days = [
        ("7", context.t(T::OneWeek)),
        ("1", context.t(T::OneDay)),
        ("30", context.t(T::ThirtyDays)),
    ];
    let days = days.map(|(days, label)| (days.to_string(), label));
    Some(Form {
        title: context.t(T::NewChallenge),
        note: context.t(T::ChallengeNote),
        fields: vec![
            Field::new("title", context.t(T::Title), Kind::Text).most(80),
            Field::choice("goal", context.t(T::Goal), options).sent(super::form::As::Entries),
            Field::choice("days", context.t(T::HowLong), days.to_vec())
                .sent(super::form::As::Number),
        ],
        button: context.t(T::Create),
        style: Style::Blue,
        request: Request::new("POST", "/v1/challenges", json!({ "game": game }))
            .then(Then::OpenChallenge),
    })
}

fn challenges(context: &Context) -> Items {
    let is_past = context.filters.past_challenges;
    let path = if is_past {
        "/v1/challenges?past=1"
    } else {
        "/v1/challenges"
    };
    let data = context.get(path);
    if !context.is_signed_in {
        return data.map(|_| Vec::new());
    }
    let mut items = vec![parts(
        context,
        vec![context.t(T::Running), context.t(T::Over)],
        usize::from(is_past),
        |filters, index| filters.past_challenges = index == 1,
    )];
    let rows = match data {
        Ok(rows) => rows_of(rows),
        Err(instead) => {
            items.extend(instead);
            return Ok(items);
        }
    };
    if rows.is_empty() {
        items.push(Item::Note(context.t(T::NoChallenges)));
    }
    items.extend(rows.iter().map(|entry| {
        let ends = date_time(number(&entry["ends"]));
        cell(string(&entry["title"]), "")
            .icon(Icon::Trophy)
            .detail(join([
                Some(string(&entry["game_name"])),
                Some(format!(
                    "{}: {}",
                    context.t(T::Members),
                    number(&entry["members"])
                )),
                Some(context.with(T::Until, &[&ends])),
            ]))
            .opens(Page::Challenge(number(&entry["id"])))
    }));
    Ok(items)
}

fn challenge(context: &Context, id: i64) -> Items {
    let data = context.get(&format!("/v1/challenges/{id}"))?;
    let ends = number(&data["ends"]);
    let is_board = data["leaderboard"].is_string();
    let from = face(context, &data["player"]).name;
    let mut items = vec![Item::Cell(
        cell(string(&data["title"]), "")
            .icon(Icon::Trophy)
            .detail(context.with(T::From, &[&from])),
    )];
    if let Some(text) = filled(string(&data["text"])) {
        items.push(Item::Text(String::new(), text));
    }
    let goal = if is_board {
        T::BestScore
    } else {
        T::WhoIsFirst
    };
    items.push(Item::Cell(
        cell(context.t(goal), "").detail(string(&data["goal"])),
    ));
    items.push(
        cell(string(&data["game_name"]), "")
            .icon(Icon::Games)
            .opens(Page::Game(string(&data["game"]))),
    );
    items.push(Item::Cell(cell(
        context.with(T::Until, &[&date_time(ends)]),
        "",
    )));
    if ends > now() {
        let path = format!("/v1/challenges/{id}/member");
        items.push(if is_true(&data["joined"]) {
            let request = Request::new("DELETE", path, Value::Null);
            context.button(T::Leave, Style::Plain, send(request))
        } else {
            let request = Request::new("PUT", path, Value::Null);
            context.button(T::TakePart, Style::Blue, send(request))
        });
    }
    let rows = rows_of(&data["ranking"]).iter().enumerate();
    let rows = rows.map(|(index, entry)| {
        let mut row = player_cell(context, &entry["player"]).detail("");
        row.value = if is_board {
            score(&entry["value"], &data["format"])
        } else {
            date_time(number(&entry["value"]))
        };
        row.left = Left::Place(index as i64 + 1, face(context, &entry["player"]));
        Item::Cell(row)
    });
    let none = Some(context.t(T::Nobody));
    group(&mut items, context.t(T::Results), rows.collect(), none);
    Ok(items)
}

// Notifications

pub(super) fn sanction_name(context: &Context, kind: &str) -> String {
    context.t(match kind {
        "warning" => T::Warning,
        "mute" => T::Muted,
        "social" => T::NoSocial,
        "leaderboards" => T::NotRanked,
        "suspension" => T::Suspended,
        _ => T::Banned,
    })
}

fn notifications(context: &Context) -> Items {
    let data = context.get("/v1/notifications")?;
    let rows = rows_of(&data["notifications"]).iter();
    let rows: Vec<Item> = rows
        .map(|entry| {
            let mut row = notification(context, entry);
            row.value = ago(context, number(&entry["at"]));
            if entry["read"] == false {
                row.fill = Fill::New;
            }
            Item::Cell(row)
        })
        .collect();
    Ok(rows)
}

/// The page with what a notification is about, if there is one.
fn subject(entry: &Value) -> Option<Page> {
    let data = &entry["data"];
    let text = |value: &Value| value.as_str().map(ToString::to_string);
    match entry["kind"].as_str()? {
        "follower" => text(&data["player"]["id"]).map(|id| Page::Player(Some(id))),
        "post" | "comment" | "answer" => data["post"].as_i64().map(Page::Post),
        "sanction" | "sanction_lifted" | "appeal" => Some(Page::Decisions),
        "removed" => text(&data["game"]).map(Page::Game),
        "badge" => Some(Page::Player(None)),
        "contribution" => Some(Page::Contribute),
        "usage" | "backup_failed" | "backup_late" => {
            Some(Page::Admin(super::admin::AdminPage::Overview))
        }
        _ => None,
    }
}
/// What a tap on the banner of a notification opens.
pub fn notification_page(entry: &Value) -> Page {
    subject(entry).unwrap_or(Page::Notifications)
}

fn notification(context: &Context, entry: &Value) -> Cell {
    let data = &entry["data"];
    let what = data["what"].as_str().unwrap_or_default();
    let player = face(context, &data["player"]);
    let name = player.name.clone();
    let with = |key| context.with(key, &[&name]);
    let kind = entry["kind"].as_str().unwrap_or_default();
    let (title, text) = match kind {
        "follower" => (context.text(Text::NewFollower), name.clone()),
        "post" => (
            context.language.format(Text::NewPostFrom, &[&name]),
            string(&data["title"]),
        ),
        "comment" => (with(T::Commented), string(&data["text"])),
        "answer" => (with(T::AnsweredYou), string(&data["text"])),
        "sanction" => (sanction_name(context, what), string(&data["reason"])),
        "sanction_lifted" => (context.t(T::DecisionOver), sanction_name(context, what)),
        "appeal" => (
            context.t(if is_true(&data["granted"]) {
                T::AppealGranted
            } else {
                T::AppealRefused
            }),
            string(&data["answer"]),
        ),
        "cleaned" => {
            let key = match what {
                "avatar" => T::PictureRemoved,
                "bio" => T::TextRemoved,
                _ => T::NameRemoved,
            };
            (context.t(key), string(&data["reason"]))
        }
        "removed" => (context.t(T::ResultRemoved), string(&data["reason"])),
        "report" => (
            context.t(T::YourReport),
            context.t(if data["status"] == "resolved" {
                T::ReportHelped
            } else {
                T::ReportDismissed
            }),
        ),
        "role" => (context.t(T::YourRole), string(&data["role"])),
        "badge" => (
            context.t(T::NewBadge),
            filled(string(&data["title"])).unwrap_or_else(|| string(&data["badge"])),
        ),
        "contribution" => (
            "Achievement Database".to_string(),
            format!(
                "{}: {}",
                string(&data["game"]),
                if is_true(&data["accept"]) {
                    "accepted, thank you"
                } else {
                    "not accepted"
                }
            ),
        ),
        "recovery_code" => (context.t(T::Security), context.t(T::AdminMadeCode)),
        // For administrators, whose pages are in English.
        "usage" => {
            let shares = data["shares"].as_object().into_iter().flatten();
            let shares = shares
                .map(|(name, share)| format!("{name} {}", percent(share.as_f64().unwrap_or(0.0))));
            let shares: Vec<_> = shares.collect();
            ("Close to a limit".to_string(), shares.join(", "))
        }
        "backup_failed" | "backup_late" => (
            "The weekly backup didn't work".to_string(),
            string(&data["error"]),
        ),
        kind => (kind.to_string(), String::new()),
    };
    let mut row = cell(title, "").detail(text);
    row.left = if data["player"].is_object() {
        Left::Face(player)
    } else {
        Left::Icon(Icon::Bell)
    };
    row.action = subject(entry).map(Action::Open);
    row
}

// The account

/// The rows of the account page.
pub(super) fn account(context: &Context, items: &mut Vec<Item>) {
    let me = match context.get("/v1/account") {
        Ok(me) => me,
        Err(instead) => return items.extend(instead),
    };
    let open = rows_of(&me["sanctions"]).iter().filter(|sanction| {
        let until = sanction["until"].as_i64();
        !sanction["lifted_at"].is_i64() && until.is_none_or(|until| until > now())
    });
    let open = open.count() as i64;
    let page = |title: T, page| cell(context.t(title), "").opens(page);
    if !is_true(&me["has_password"]) {
        items.push(Item::Note(context.t(T::PasswordNeeded)));
        let form = password_form(context, false);
        items.push(Item::Button(form.title.clone(), Style::Blue, fill(form)));
    }
    if open > 0 {
        let row = cell(context.t(T::Decisions), "").badge(open).red();
        items.push(row.opens(Page::Decisions));
        items.push(Item::Note(String::new()));
    }
    items.push(cell(context.t(T::EditProfile), "").does(fill(profile_form(context, me))));
    items.push(cell(context.t(T::Picture), "").does(avatar_action(context, me)));
    let mut invisible = cell(context.t(T::AppearOffline), "");
    invisible.switch = Some(is_true(&me["invisible"]));
    let body = json!({ "invisible": !is_true(&me["invisible"]) });
    items.push(invisible.does(send(Request::new("PATCH", "/v1/account", body))));
    items.push(page(T::Privacy, Page::Privacy));
    items.push(page(T::Security, Page::Security));
    items.push(page(T::Devices, Page::Devices));
    items.push(Item::Note(String::new()));
    if me["role"] != "user" {
        let title = "Achievement Database".to_string();
        items.push(cell(title, "").opens(Page::Contribute));
    }
    items.push(page(T::ServerStatus, Page::ServerStatus));
    let export = Request::new("GET", "/v1/account/export", Value::Null).then(Then::Save);
    items.push(cell(context.t(T::SaveData), "").does(send(export)));
    let form = prove_form(
        context,
        me,
        true,
        Form {
            title: context.t(T::DeleteAccount),
            note: context.t(T::DeleteNote),
            fields: vec![Field::new("username", context.t(T::Name), Kind::Text)
                .hint(string(&me["username"]))],
            button: context.t(T::Delete),
            style: Style::Red,
            request: Request::new("POST", "/v1/account/delete", json!({})).then(Then::SignOut),
        },
    );
    items.push(cell(context.t(T::DeleteAccount), "").red().does(fill(form)));
}

fn profile_form(context: &Context, me: &Value) -> Form {
    Form {
        title: context.t(T::MyProfile),
        note: context.t(T::ProfileNote),
        fields: vec![
            Field::new("username", context.t(T::Name), Kind::Text)
                .value(string(&me["username"]))
                .most(24),
            Field::new("bio", context.t(T::AboutYou), Kind::Area)
                .value(string(&me["bio"]))
                .most(500),
        ],
        button: context.t(T::Save),
        style: Style::Blue,
        request: Request::new("PATCH", "/v1/account", json!({})).then(Then::Rename),
    }
}

fn avatar_action(context: &Context, me: &Value) -> Action {
    let form = Form {
        title: context.t(T::Picture),
        note: String::new(),
        fields: vec![Field::new("avatar", context.t(T::AddPhoto), Kind::Photo)],
        button: context.t(T::Save),
        style: Style::Blue,
        request: Request::new("PUT", "/v1/account/avatar", json!({})),
    };
    if me["avatar"].is_string() {
        let remove = send(Request::new("DELETE", "/v1/account/avatar", Value::Null));
        let buttons = vec![
            (context.t(T::Change), Style::Plain, fill(form)),
            (context.t(T::RemovePicture), Style::Red, remove),
        ];
        sheet(context, context.t(T::Picture), buttons)
    } else {
        fill(form)
    }
}

/// Accounts that began with GitHub have none.
fn password_form(context: &Context, has_password: bool) -> Form {
    let mut fields = vec![
        password_field(context, "new_password", T::NewPassword),
        password_field(context, "again", T::Again),
    ];
    if has_password {
        fields.insert(0, password_field(context, "password", T::Password));
    }
    let title = context.t(if has_password {
        T::ChangePassword
    } else {
        T::SetPassword
    });
    Form {
        title,
        note: context.t(T::PasswordNote),
        fields,
        button: context.t(T::Save),
        style: Style::Blue,
        request: Request::new("POST", "/v1/account/password", json!({}))
            .then(Then::Tell(String::new(), context.t(T::PasswordChanged))),
    }
}

/// Adds what proves who this is.
fn prove_form(context: &Context, me: &Value, with_code: bool, mut form: Form) -> Form {
    if is_true(&me["has_password"]) {
        form.fields
            .push(password_field(context, "password", T::Password));
    }
    if with_code && is_true(&me["totp_enabled"]) {
        form.fields
            .push(Field::new("code", context.t(T::Code), Kind::Text).most(40));
    }
    form
}

fn privacy(context: &Context) -> Items {
    let me = context.get("/v1/account")?;
    let mut items = Vec::new();
    for (name, label) in [
        ("profile", T::PrivacyProfile),
        ("presence", T::PrivacyPresence),
        ("achievements", T::PrivacyAchievements),
        ("statistics", T::PrivacyStatistics),
    ] {
        let is_public = me["privacy"][name] != "private";
        let mut row = cell(context.t(label), "");
        row.switch = Some(is_public);
        let value = if is_public { "private" } else { "public" };
        let body = json!({ "privacy": { name: value } });
        items.push(row.does(send(Request::new("PATCH", "/v1/account", body))));
    }
    items.push(Item::Note(context.t(T::PrivacyNote)));
    Ok(items)
}

fn security(context: &Context) -> Items {
    let me = context.get("/v1/account")?;
    let is_on = is_true(&me["totp_enabled"]);
    let has_password = is_true(&me["has_password"]);
    let form = |title: T, note: T, button: T, path: &str, then: Then, with_code: bool| {
        let form = Form {
            title: context.t(title),
            note: context.t(note),
            fields: Vec::new(),
            button: context.t(button),
            style: Style::Blue,
            request: Request::new("POST", path, json!({})).then(then),
        };
        let form = prove_form(context, me, with_code, form);
        // Without a password, there may be nothing to ask for.
        if form.fields.is_empty() {
            return send(form.request);
        }
        fill(form)
    };
    let mut items = vec![Item::Header(context.t(T::TwoFactors))];
    if is_on {
        let path = "/v1/account/totp/disable";
        let action = form(
            T::TwoFactors,
            T::TwoFactorsNote,
            T::TurnOff,
            path,
            Then::Reload,
            true,
        );
        items.push(cell(context.t(T::TurnOff), "").red().does(action));
        let left = number(&me["recovery_codes"]).to_string();
        let path = "/v1/account/recovery-codes";
        let action = form(
            T::NewCodes,
            T::CodesNote,
            T::Create,
            path,
            Then::ShowCodes,
            true,
        );
        items.push(cell(context.t(T::NewCodes), context.with(T::Left, &[&left])).does(action));
    } else {
        let path = "/v1/account/totp";
        let action = form(
            T::TwoFactors,
            T::TwoFactorsNote,
            T::TurnOn,
            path,
            Then::TryKey,
            true,
        );
        items.push(cell(context.t(T::TurnOn), "").does(action));
    }
    items.push(Item::Note(context.t(T::TwoFactorsNote)));
    let form = password_form(context, has_password);
    items.push(cell(form.title.clone(), "").does(fill(form)));
    Ok(items)
}

fn devices(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/account/sessions")?);
    let mut items: Vec<Item> = rows
        .iter()
        .map(|session| {
            let name = string(&session["device_name"]);
            let since = date(number(&session["created_at"]));
            let row = cell(name.clone(), "").detail(context.with(T::Since, &[&since]));
            if is_true(&session["current"]) {
                let mut row = row;
                row.value = context.t(T::ThisDevice);
                return Item::Cell(row);
            }
            let mut row = row;
            row.value = ago(context, number(&session["last_used"]));
            let path = format!("/v1/account/sessions/{}", string(&session["id"]));
            row.does(confirm(
                context,
                name,
                String::new(),
                context.text(Text::SignOut),
                send(Request::new("DELETE", path, Value::Null)),
            ))
        })
        .collect();
    if rows.len() > 1 {
        let request = Request::new("DELETE", "/v1/account/sessions", Value::Null);
        items.push(context.button(T::SignOutOthers, Style::Red, send(request)));
    }
    Ok(items)
}

fn decisions(context: &Context) -> Items {
    let me = context.get("/v1/account")?;
    let mut items = Vec::new();
    for sanction in rows_of(&me["sanctions"]) {
        let kind = sanction["kind"].as_str().unwrap_or_default();
        items.push(Item::Header(sanction_name(context, kind)));
        items.push(Item::Text(String::new(), string(&sanction["reason"])));
        let since = date_time(number(&sanction["at"]));
        items.push(Item::Cell(cell(context.with(T::Since, &[&since]), "")));
        let until = match (sanction["lifted_at"].as_i64(), sanction["until"].as_i64()) {
            (Some(_), _) => context.t(T::Over),
            (None, Some(until)) => context.with(T::Until, &[&date_time(until)]),
            (None, None) => context.t(T::NoEnd),
        };
        items.push(Item::Cell(cell(until, "")));
        let appeal = match sanction["appeal"].as_str() {
            Some("open") => Some(T::NotReadYet),
            Some("granted") => Some(T::AppealGranted),
            Some(_) => Some(T::AppealRefused),
            None => None,
        };
        items.push(if let Some(state) = appeal {
            let text = join([Some(context.t(state)), Some(string(&sanction["answer"]))]);
            Item::Cell(cell(context.t(T::Appeal), "").detail(text))
        } else {
            let id = number(&sanction["id"]);
            let form = Form {
                title: context.t(T::Appeal),
                note: context.t(T::AppealNote),
                fields: vec![Field::new("text", "", Kind::Area).most(2000)],
                button: context.t(T::Send),
                style: Style::Blue,
                request: Request::new(
                    "POST",
                    format!("/v1/account/sanctions/{id}/appeal"),
                    json!({}),
                ),
            };
            cell(context.t(T::Appeal), "").does(fill(form))
        });
    }
    if items.is_empty() {
        items.push(Item::Note(context.t(T::NoDecisions)));
    }
    Ok(items)
}

/// For those who help with the database. They read its documentation, which
/// is in English, so this is, too.
fn contribute(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/contributions")?);
    let form = Form {
        title: "Suggest a File".to_string(),
        note: "The format is explained in achievement-database/README.md.".to_string(),
        fields: vec![
            Field::new("data", "File", Kind::Area)
                .hint("{\"schema\": 1, \"game\": …")
                .most(300_000)
                .sent(super::form::As::Json),
            Field::new("comment", "Comment", Kind::Area),
        ],
        button: context.t(T::Send),
        style: Style::Blue,
        request: Request::new("POST", "/v1/contributions", json!({})).then(Then::Tell(
            context.t(T::ThankYou),
            "An administrator will look at it.".to_string(),
        )),
    };
    let mut items = vec![Item::Note(
        "The names, texts and points of achievements come from a collection that everybody can \
         help with."
            .to_string(),
    )];
    items.push(Item::Button(
        "Suggest a File".to_string(),
        Style::Blue,
        fill(form),
    ));
    items.extend(rows.iter().map(|entry| {
        let text = filled(string(&entry["answer"])).unwrap_or_else(|| string(&entry["comment"]));
        let row = cell(string(&entry["game"]), string(&entry["status"]));
        Item::Cell(row.icon(Icon::Trophy).detail(text))
    }));
    Ok(items)
}

fn server_status(context: &Context) -> Items {
    let server = context.get(SERVER)?;
    let is_down = is_true(&server["maintenance"]);
    let state = if is_down { T::Maintenance } else { T::Works };
    let address = super::sync::server().unwrap_or_default();
    let mut items = vec![
        Item::Cell(cell(context.text(Text::ServerAddress), "").detail(address)),
        Item::Cell(cell(context.t(T::State), "").detail(context.t(state))),
    ];
    if let Some(rules) = filled(string(&server["rules"])) {
        items.push(Item::Header(context.t(T::Rules)));
        items.push(Item::Text(String::new(), rules));
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_open_their_page() {
        let page =
            |kind: &str, data: Value| notification_page(&json!({"kind": kind, "data": data}));
        assert_eq!(page("comment", json!({"post": 7})), Page::Post(7));
        assert_eq!(page("answer", json!({})), Page::Notifications);
        let player = json!({"player": {"id": "a"}});
        assert_eq!(
            page("follower", player),
            Page::Player(Some("a".to_string()))
        );
        assert_eq!(page("something new", json!({})), Page::Notifications);
    }

    #[test]
    fn scores_are_written_as_the_game_wants() {
        for (value, format, expected) in [
            (
                json!("9007199254740993"),
                "integer",
                "9,007,199,254,740,993",
            ),
            (json!(-1234), "integer", "-1,234"),
            (json!("59.25"), "integer", "59.25"),
            (json!("75"), "seconds", "1:15"),
            (json!("6512"), "centiseconds", "1:05.12"),
            (json!("61007"), "milliseconds", "1:01.007"),
        ] {
            assert_eq!(score(&value, &json!(format)), expected);
        }
    }

    #[test]
    fn play_time_is_shown_for_each_day() {
        let memory = super::super::Memory::default();
        let language = crate::environment::app_picker::localization::Language::English;
        let context = Context::new(language, &memory);
        // Noon of a day in Greenwich.
        let time = 1_355_313_600;
        let days = [
            json!({ "day": "2012-12-12", "seconds": 1800 }),
            json!({ "day": "2012-11-13", "seconds": 3000 }),
            json!({ "day": "2012-11-12", "seconds": 3000 }),
        ];
        let Item::Chart(bars, top, from, to) = chart(&context, &days, time) else {
            panic!();
        };
        assert_eq!(bars.len(), 30);
        assert_eq!((bars[0], bars[29]), (1.0, 0.6));
        assert_eq!(bars[1..29].iter().sum::<f32>(), 0.0);
        assert_eq!((top.as_str(), from.as_str()), ("0:50", "2012-11-13"));
        assert_eq!(to, "Today");
    }

    /// Real answers of the server, some of them shortened, for an administrator
    /// called Ada. Their paths are those that the pages ask for.
    const ANSWERS: &str = include_str!("answers.json");

    /// Every page finds what it needs in the answers of the server.
    #[test]
    fn answers_of_the_server_are_shown() {
        use super::super::admin::AdminPage as Admin;
        use super::super::{pages, Answer, Memory};
        use crate::environment::app_picker::localization::Language;

        let answers: HashMap<String, Value> = serde_json::from_str(ANSWERS).unwrap();
        let mut memory = Memory::default();
        for (path, value) in answers {
            let answer = Answer {
                value: Some(value),
                ..Answer::default()
            };
            memory.answers.insert(path, answer);
        }
        let game = || "com.robtop.geometryjump".to_string();
        let id = |name: &str| name.to_string();
        let board = Page::Board {
            game: game(),
            provider: Provider::GameCenter,
            id: "stars".to_string(),
            period: Period::AllTime,
        };
        let test_app = || "com.yourcompany.TestApp".to_string();
        // Each with something that has to be there, and not only be asked for.
        let expected = [
            (Page::Home, "Welcome!"),
            (Page::Posts, "I finally got all three coins"),
            (Page::Post(1), "Good luck with that one!"),
            (Page::Game(game()), "Write a Post"),
            (board, "You are #6 of 6"),
            (Page::Player(None), "Early Member"),
            (Page::Player(Some(id("marie"))), "Stop Following"),
            (Page::PlayerGames(id("marie")), "Geometry Dash"),
            (Page::PlayerGame(id("marie"), test_app()), "First Steps"),
            (Page::PlayerScores(id("marie")), "stars"),
            (
                Page::PlayerPosts(id("marie")),
                "I finally got all three coins",
            ),
            (Page::Compare(id("marie")), "Ada : Marie"),
            (Page::Rankings, "Olena"),
            (Page::Challenges, "Most stars by Sunday"),
            (Page::Challenge(1), "Everybody is welcome."),
            (Page::Following, "Bob"),
            (Page::Notifications, "New comment from"),
            (Page::Statistics, "Geometry Dash"),
            (Page::Search, "Kenji"),
            (Page::Account, ""),
            (Page::Privacy, "Show Achievements"),
            (Page::Security, "Change Password"),
            (Page::Devices, "This Device"),
            (Page::Decisions, "Everything is fine"),
            (Page::Contribute, "Suggest a File"),
            (Page::ServerStatus, "Everything works"),
            (Page::Admin(Admin::Overview), "Requests today"),
            (Page::Admin(Admin::Users), "contributor"),
            (Page::Admin(Admin::User(id("bob"))), "Too many posts"),
            (Page::Admin(Admin::Reports), "Seen this before"),
            (Page::Admin(Admin::Appeals), "different games"),
            (Page::Admin(Admin::Odd), "don't count for rankings"),
            (Page::Admin(Admin::Contributions), "Contributed"),
            (Page::Admin(Admin::Invitations), "Grace"),
            (Page::Admin(Admin::Badges), "Early Member"),
            (Page::Admin(Admin::Announcements), "Welcome!"),
            (Page::Admin(Admin::Settings), "Everybody"),
            (Page::Admin(Admin::Games), "TestApp"),
            (Page::Admin(Admin::Audit), "Too many posts"),
            (Page::Admin(Admin::Security), "Ada · 192.0.2."),
            (Page::Admin(Admin::Errors), ""),
        ];
        let mut missing = Vec::new();
        for (page, text) in expected {
            for language in [Language::English, Language::Arabic] {
                let mut context = Context::new(language, &memory);
                context.is_signed_in = true;
                let built = pages::build(&page, &context);
                for path in context.wanted.borrow().iter() {
                    if !memory.answers.contains_key(path) {
                        missing.push(format!("{page:?}: {path}"));
                    }
                }
                let shown = format!("{:?} {:?}", built.title, built.items);
                if language == Language::English && !shown.contains(text) {
                    missing.push(format!("{page:?}: {text} in {shown}"));
                }
                for width in [300.0, 640.0] {
                    for item in &built.items {
                        let edges = items::Edges::default();
                        let layout = items::layout(item, width, edges, built.is_felt);
                        assert!(layout.height > 0.0 || matches!(item, Item::Note(_)));
                        for ((x, _, wide, _), action) in &layout.hits {
                            let is_inside = *x >= 0.0 && *x + *wide <= width + 1.0;
                            assert!(is_inside, "{page:?} {language:?}: {action:?}");
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }
}
