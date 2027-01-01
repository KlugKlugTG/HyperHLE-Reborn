/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Moderation and administration of the achievement server. The server decides
//! what is allowed: hiding something here is only for order. These pages are
//! for a few people, and only in English.

use super::super::store::{now, Provider};
use super::form::{As, Field, Form, Kind};
use super::icons::Icon;
use super::items::{Item, Left, Style};
use super::online::{ago, face, fill, filled, join, sanction_name, sheet, string, BarButton};
use super::pages::{cell, confirm, date, date_time, percent, rows_of, Context, Items};
use super::{Action, Filters, Page, Request, Then};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum AdminPage {
    Overview,
    Users,
    User(String),
    Reports,
    Appeals,
    Odd,
    Contributions,
    Invitations,
    Badges,
    Announcements,
    Settings,
    Games,
    Audit,
    Security,
    Errors,
}

const MODERATOR: usize = 2;
const ADMINISTRATOR: usize = 3;
const OWNER: usize = 4;
const ROLES: [&str; 5] = ["user", "contributor", "moderator", "administrator", "owner"];

fn rank_of(role: &Value) -> usize {
    ROLES.iter().position(|name| *role == *name).unwrap_or(0)
}
fn rank(context: &Context) -> usize {
    context
        .maybe("/v1/account")
        .map_or(0, |me| rank_of(&me["role"]))
}
pub(super) fn is_for(context: &Context) -> bool {
    rank(context) >= MODERATOR
}

fn number(value: &Value) -> i64 {
    value.as_i64().unwrap_or_default()
}
fn is_set(value: &Value) -> bool {
    *value == true || number(value) != 0
}
fn some(value: &Value) -> Option<String> {
    filled(string(value))
}
fn row(title: impl Into<String>, value: impl ToString) -> Item {
    Item::Cell(cell(title, value))
}
fn header(title: &str) -> Item {
    Item::Header(title.to_string())
}
fn none_yet(items: Vec<Item>, text: &str) -> Vec<Item> {
    if items.is_empty() {
        return vec![Item::Note(text.to_string())];
    }
    items
}
fn note(text: &str) -> Item {
    Item::Note(text.to_string())
}

fn form(title: &str, text: &str, request: Request, fields: Vec<Field>) -> Form {
    Form {
        title: title.to_string(),
        note: text.to_string(),
        fields,
        button: "OK".to_string(),
        style: Style::Blue,
        request,
    }
}
fn reason() -> Field {
    Field::new("reason", "Reason", Kind::Text)
}
fn typed(name: &str) -> Field {
    Field::new("confirm", "Their name", Kind::Text).hint(name)
}
/// Asks for a reason, and does it.
fn decide(title: &str, text: &str, path: &str, body: Value, mut fields: Vec<Field>) -> Action {
    fields.push(reason());
    fill(form(title, text, Request::new("POST", path, body), fields))
}
fn send(request: Request) -> Action {
    Action::Send(Box::new(request))
}
fn options(values: &[(&str, &str)]) -> Vec<(String, String)> {
    let values = values.iter();
    values
        .map(|(value, label)| (value.to_string(), label.to_string()))
        .collect()
}

pub(super) fn page(context: &Context, page: &AdminPage) -> (BarButton, String, Items) {
    let mut button = None;
    let is_admin = rank(context) >= ADMINISTRATOR;
    let plus = |form: Form| Some(("+".to_string(), None, fill(form)));
    let (title, items) = match page {
        AdminPage::Overview => ("Administration", overview(context)),
        AdminPage::Users => ("Users", users(context)),
        AdminPage::User(id) => ("Member", user(context, id)),
        AdminPage::Reports => ("Reports", reports(context)),
        AdminPage::Appeals => ("Appeals", appeals(context)),
        AdminPage::Odd => ("Odd Results", odd(context)),
        AdminPage::Contributions => ("Contributions", contributions(context)),
        AdminPage::Invitations => {
            button = plus(invitation_form());
            ("Invitations", invitations(context))
        }
        AdminPage::Badges => {
            if is_admin {
                button = plus(badge_form(None));
            }
            ("Badges", badges(context))
        }
        AdminPage::Announcements => {
            let request = Request::new("POST", "/v1/admin/announcements", json!({}));
            let fields = vec![
                Field::new("title", "Title", Kind::Text).most(100),
                Field::new("text", "Text", Kind::Area).most(5000),
            ];
            button = plus(form("New Announcement", "", request, fields));
            ("Announcements", announcements(context))
        }
        AdminPage::Settings => ("Server Settings", settings(context)),
        AdminPage::Games => {
            let request = Request::new("PUT", "/v1/admin/metadata", json!({}));
            let field = Field::new("data", "File", Kind::Area)
                .hint("{\"schema\": 1, \"game\": …")
                .most(300_000)
                .sent(As::Json);
            let text = "Changes in the repository arrive by themselves within some hours. This \
                        is for one file at once.";
            button = plus(form("Achievement Database", text, request, vec![field]));
            ("Games", games(context))
        }
        AdminPage::Audit => ("Audit Log", audit(context)),
        AdminPage::Security => ("Security", security(context)),
        AdminPage::Errors => ("Errors", errors(context)),
    };
    (button, title.to_string(), items)
}

fn overview(context: &Context) -> Items {
    let data = context.get("/v1/admin/overview")?;
    let is_admin = rank(context) >= ADMINISTRATOR;
    let page = |title: &str, icon, badge: &Value, page| {
        cell(title, "")
            .icon(icon)
            .badge(number(badge))
            .opens(Page::Admin(page))
    };
    let zero = &Value::Null;
    let waiting = &data["waiting"];
    let sums = &data["statistics"];
    let mut items = vec![
        header("Waiting"),
        page(
            "Reports",
            Icon::Bell,
            &waiting["reports"],
            AdminPage::Reports,
        ),
        page(
            "Appeals",
            Icon::Posts,
            &waiting["appeals"],
            AdminPage::Appeals,
        ),
        page(
            "Odd results",
            Icon::Ranking,
            &waiting["suspicious"],
            AdminPage::Odd,
        ),
    ];
    if is_admin {
        items.push(page(
            "Contributions",
            Icon::Trophy,
            &waiting["contributions"],
            AdminPage::Contributions,
        ));
    }
    items.push(header("Members"));
    items.push(page("Users", Icon::Friends, zero, AdminPage::Users));
    if is_admin {
        items.push(page(
            "Invitations",
            Icon::Person,
            zero,
            AdminPage::Invitations,
        ));
    }
    items.push(page("Badges", Icon::Star, zero, AdminPage::Badges));
    if is_admin {
        items.extend([
            header("Platform"),
            page("Announcements", Icon::List, zero, AdminPage::Announcements),
            page("Settings", Icon::Settings, zero, AdminPage::Settings),
            page("Games", Icon::Games, zero, AdminPage::Games),
        ]);
    }
    items.push(header("Records"));
    items.push(page("Audit log", Icon::List, zero, AdminPage::Audit));
    if is_admin {
        items.push(page("Security", Icon::Admin, zero, AdminPage::Security));
        items.push(page(
            "Errors",
            Icon::Statistics,
            &sums["errors"],
            AdminPage::Errors,
        ));
    }

    items.push(header("Free plan"));
    for (name, title) in [
        ("requests", "Requests today"),
        ("rows_read", "Database: read today"),
        ("rows_written", "Database: written today"),
        ("writes", "Photos in R2: changes this month"),
        ("reads", "Photos in R2: read this month"),
        ("database", "Size of the database"),
    ] {
        let share = data["usage"]["shares"][name].as_f64().unwrap_or(0.0);
        let mut row = cell(title, percent(share));
        row.progress = Some(share as f32);
        row.is_red = share >= 0.7;
        items.push(Item::Cell(row));
    }
    items.push(note(
        "From 70% on, administrators get a notification. From 85% on, there are no new photos and \
         clients ask less often. Nothing here can cost money.",
    ));

    let backups = &data["backups"];
    let last = &backups["list"][0];
    let is_configured = is_set(&backups["configured"]);
    let state = if !is_configured {
        "Not set up"
    } else if last.is_null() {
        "Soon"
    } else if last["error"].is_string() {
        "Failed"
    } else if last["finished_at"].is_i64() {
        "Works"
    } else {
        "Running"
    };
    items.push(header("Backup"));
    items.push(row("State", state));
    if last.is_object() {
        let at = last["finished_at"].as_i64();
        let at = at.unwrap_or_else(|| number(&last["started_at"]));
        let row = cell("Last one", date_time(at)).detail(string(&last["error"]));
        items.push(Item::Cell(row));
    }
    if is_configured && is_admin {
        let text = "It is made in small steps and takes some hours.".to_string();
        let request = Request::new("POST", "/v1/admin/backup", Value::Null)
            .then(Then::Tell("The backup begins".to_string(), text));
        items.push(cell("Back up now", "").does(send(request)));
    }
    items.push(note(if is_configured {
        "Once a day, encrypted, in a private repository."
    } else {
        "Without backups, data can be lost. See docs/backups.md."
    }));

    let megabytes = number(&sums["image_bytes"]) as f64 / 1024.0 / 1024.0;
    items.extend([
        header("Now"),
        row("Members", number(&sums["players"])),
        row("New today", number(&sums["new_players"])),
        row("Online", number(&sums["online"])),
        row(
            "Photos",
            format!("{} · {megabytes:.1} MB", number(&sums["images"])),
        ),
    ]);
    Ok(items)
}

fn users(context: &Context) -> Items {
    let field = super::pages::inline_field(context.language, super::SEARCH, context.search)
        .hint("Name, GitHub or number");
    let cursor = context.cursor(super::SEARCH);
    let mut items = vec![Item::Field(field, super::SEARCH, cursor), note("")];
    let path = format!(
        "/v1/admin/users?q={}",
        super::pages::escape(context.searched)
    );
    let rows = match context.get(&path) {
        Ok(rows) => rows_of(rows),
        Err(instead) => {
            items.extend(instead);
            return Ok(items);
        }
    };
    items.extend(rows.iter().map(|entry| {
        let sanctions = rows_of(&entry["sanctions"]).iter();
        let sanctions = sanctions.map(|kind| {
            let kind = kind.as_str().unwrap_or_default();
            Some(sanction_name(context, kind))
        });
        let github = entry["github_login"].as_str();
        let first = [
            some(&entry["role"]),
            github.map(|login| format!("GitHub: {login}")),
        ];
        let seen = entry["last_seen"].as_i64();
        cell(
            string(&entry["username"]),
            seen.map_or(String::new(), |at| ago(context, at)),
        )
        .left(Left::Face(face(context, entry)))
        .detail(join(first.into_iter().chain(sanctions)))
        .opens(Page::Admin(AdminPage::User(string(&entry["id"]))))
    }));
    Ok(items)
}

fn user(context: &Context, id: &str) -> Items {
    let path = format!("/v1/admin/users/{id}");
    let data = context.get(&path)?;
    let mine = rank(context);
    let is_above = mine > rank_of(&data["role"]);
    let is_admin = mine >= ADMINISTRATOR;
    let name = string(&data["username"]);
    let role = string(&data["role"]);
    let github = data["github_login"]
        .as_str()
        .map_or("–".to_string(), |login| {
            format!("{login} ({})", number(&data["github_id"]))
        });
    let is_on = is_set(&data["totp_enabled"]);
    let mut items = vec![
        cell(name.clone(), "")
            .left(Left::Face(face(context, data)))
            .detail(role.clone())
            .opens(Page::Player(Some(id.to_string()))),
        row("Member since", date(number(&data["created_at"]))),
        row("Seen", ago(context, number(&data["last_seen"]))),
        row("Number", string(&data["id"])),
        row("GitHub", github),
        row("Two factors", if is_on { "On" } else { "Off" }),
        row("Odd results", number(&data["suspicious"])),
    ];
    if is_above {
        let clean = |title: &str, what: &str| {
            let body = json!({ "what": what });
            decide(title, "", &format!("{path}/clean"), body, Vec::new())
        };
        let mut kinds = vec!["warning", "mute", "social", "leaderboards", "suspension"];
        if is_admin {
            kinds.push("ban");
        }
        let kinds = kinds
            .into_iter()
            .map(|kind| (kind.to_string(), sanction_name(context, kind)))
            .collect();
        let times = options(&[
            ("1", "One hour"),
            ("24", "One day"),
            ("168", "One week"),
            ("720", "30 days"),
            ("", "Without an end"),
        ]);
        let punish = decide(
            "Sanction",
            &format!("For {name}. They see the reason."),
            &format!("{path}/sanctions"),
            json!({}),
            vec![
                Field::choice("kind", "Kind", kinds),
                Field::choice("hours", "Time", times)
                    .sent(As::Number)
                    .optional(),
            ],
        );
        items.push(header("Moderation"));
        items.push(cell("Sanction", "").does(punish));
        if data["avatar"].is_string() {
            items.push(cell("Remove picture", "").does(clean("Remove Picture", "avatar")));
        }
        if let Some(bio) = some(&data["bio"]) {
            let row = cell("Remove text", "").detail(bio);
            items.push(row.does(clean("Remove Text", "bio")));
        }
        items.push(cell("Replace name", "").does(clean("Replace Name", "username")));
    }
    if is_above && is_admin {
        administration(context, &path, data, &mut items);
    }

    items.push(header("Sanctions"));
    let sanctions = rows_of(&data["sanctions"]).iter().map(|entry| {
        let kind = sanction_name(context, entry["kind"].as_str().unwrap_or_default());
        let until = entry["until"].as_i64();
        let is_over = entry["lifted_at"].is_i64() || until.is_some_and(|until| until < now());
        let actor = entry["actor_name"].as_str().unwrap_or("deleted account");
        let state = match until {
            _ if is_over => "Over".to_string(),
            Some(until) => format!("until {}", date_time(until)),
            None => "No end".to_string(),
        };
        let row = cell(kind.clone(), "")
            .detail(format!("{} ({actor})\n{state}", string(&entry["reason"])));
        if is_over || !is_above {
            return Item::Cell(row);
        }
        let path = format!("/v1/admin/sanctions/{}/lift", number(&entry["id"]));
        row.does(decide(
            "Lift This Sanction",
            &kind,
            &path,
            json!({}),
            Vec::new(),
        ))
    });
    items.extend(none_yet(sanctions.collect(), "None"));
    let mut list = |title: &str, rows: Vec<Item>| {
        if !rows.is_empty() {
            items.push(header(title));
            items.extend(rows);
        }
    };
    let rows = rows_of(&data["reports"]).iter().map(|entry| {
        let row = cell(string(&entry["reason"]), string(&entry["status"]));
        Item::Cell(row.detail(string(&entry["text"])))
    });
    list("Reports about them", rows.collect());
    let rows = rows_of(&data["sessions"]).iter().map(|entry| {
        let used = ago(context, number(&entry["last_used"]));
        row(string(&entry["device_name"]), used)
    });
    list("Devices", rows.collect());
    let rows = rows_of(&data["security_events"]).iter().take(15);
    let rows = rows.map(|entry| {
        let row = cell(string(&entry["kind"]), ago(context, number(&entry["at"])));
        Item::Cell(row.detail(string(&entry["address"])))
    });
    list("Security", rows.collect());
    Ok(items)
}

/// What administrators can do with a member below them.
fn administration(context: &Context, path: &str, data: &Value, items: &mut Vec<Item>) {
    let is_owner = rank(context) == OWNER;
    let name = string(&data["username"]);
    let role = string(&data["role"]);
    let to = |part: &str| format!("{path}/{part}");
    items.push(header("Administration"));
    let roles = if is_owner { &ROLES[..4] } else { &ROLES[..2] };
    let roles: Vec<_> = roles.iter().map(|role| (*role, *role)).collect();
    let choice = Field::choice("role", "Role", options(&roles)).value(role.clone());
    let set_role = decide(
        "Role",
        "Moderators and administrators need two-factor authentication.",
        &to("role"),
        json!({}),
        vec![choice, typed(&name)],
    );
    items.push(cell("Role", role).does(set_role));
    let is_verified = is_set(&data["verified"]);
    let title = if is_verified {
        "Not verified anymore"
    } else {
        "Verify"
    };
    let body = json!({ "verified": !is_verified });
    let verify = decide(title, "", &to("verified"), body, Vec::new());
    items.push(cell(title, "").does(verify));
    let badges = context.maybe("/v1/admin/badges").map_or(&[][..], rows_of);
    if !badges.is_empty() {
        let buttons = badges.iter().map(|badge| {
            let path = to(&format!("badges/{}", string(&badge["id"])));
            let action = send(Request::new("PUT", path, Value::Null));
            (string(&badge["title"]), Style::Plain, action)
        });
        let give = sheet(context, "Give a badge".to_string(), buttons.collect());
        items.push(cell("Give a badge", "").does(give));
    }
    for badge in rows_of(&data["badges"]) {
        let badge = string(&badge["badge"]);
        let request = Request::new("DELETE", to(&format!("badges/{badge}")), Value::Null);
        items.push(cell(format!("Take the badge “{badge}”"), "").does(send(request)));
    }
    let sign_out = decide(
        "Sign Out Everywhere",
        "",
        &to("sign-out"),
        json!({}),
        Vec::new(),
    );
    items.push(cell("Sign out everywhere", "").does(sign_out));
    let recovery = form(
        "Recovery Code",
        "Only if you know that it is really them who asks: call them, or meet them.",
        Request::new("POST", to("recovery-code"), json!({})).then(Then::ShowCode(
            "This works once, for 24 hours, under “I can't sign in”.",
        )),
        vec![reason()],
    );
    items.push(cell("Make a recovery code", "").does(fill(recovery)));
    if is_owner {
        let reset = decide(
            "Reset Two Factors",
            "Also removes the recovery codes.",
            &to("reset-mfa"),
            json!({}),
            vec![typed(&name)],
        );
        items.push(cell("Reset two factors", "").does(reset));
    }
    let mut delete = form(
        "Delete Account",
        "Everything of this member is deleted. This can't be undone.",
        Request::new("POST", to("delete"), json!({})).then(Then::Leave),
        vec![typed(&name), reason()],
    );
    delete.style = Style::Red;
    items.push(cell("Delete account", "").red().does(fill(delete)));
}

fn reports(context: &Context) -> Items {
    let filters = context.filters;
    let states = [
        ("open", "Open"),
        ("resolved", "Resolved"),
        ("dismissed", "Dismissed"),
    ];
    let parts = states.iter().enumerate().map(|(reports, (_, label))| {
        let filters = Box::new(Filters { reports, ..filters });
        (label.to_string(), Action::Filter(filters))
    });
    let mut items = vec![Item::Segments(parts.collect(), filters.reports)];
    let path = format!("/v1/admin/reports?status={}", states[filters.reports].0);
    let rows = match context.get(&path) {
        Ok(rows) => rows_of(rows),
        Err(instead) => {
            items.extend(instead);
            return Ok(items);
        }
    };
    if rows.is_empty() {
        items.push(note("None"));
    }
    for entry in rows {
        let at = ago(context, number(&entry["at"]));
        items.push(header(&format!("{} · {at}", string(&entry["reason"]))));
        let shown = &entry["snapshot"];
        let text = if shown["title"].is_string() || shown["text"].is_string() {
            [some(&shown["title"]), some(&shown["text"])]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n\n")
        } else {
            format!("{}: {}", string(&shown["username"]), string(&shown["bio"]))
        };
        let owner = entry["owner_name"].as_str().unwrap_or("Deleted account");
        items.push(Item::Text(owner.to_string(), text));
        if let Some(text) = some(&entry["text"]) {
            let reporter = entry["reporter_name"].as_str().unwrap_or("Someone");
            let row = cell(format!("{reporter} says"), "").detail(text);
            items.push(Item::Cell(row));
        }
        if let Some(answer) = some(&entry["answer"]) {
            items.push(Item::Cell(cell("Answer", "").detail(answer)));
        }
        items.push(cell("Actions", "").does(report_actions(context, entry, owner)));
        if let Some(image) = shown["image"].as_str() {
            items.push(Item::Photo(image.to_string(), 320.0, 240.0));
        }
    }
    Ok(items)
}

fn report_actions(context: &Context, entry: &Value, owner: &str) -> Action {
    let kind = string(&entry["target_kind"]);
    let target = string(&entry["target"]);
    let mut buttons = Vec::new();
    if kind != "user" {
        let path = format!("/v1/admin/content/{kind}/{target}");
        for (label, text, style, removed) in [
            ("Remove it", "Nobody sees it anymore.", Style::Red, true),
            ("Show it again", "", Style::Plain, false),
        ] {
            let body = json!({ "removed": removed });
            let action = decide(label, text, &path, body, Vec::new());
            buttons.push((label.to_string(), style, action));
        }
    }
    if let (true, Ok(id)) = (kind == "post", target.parse()) {
        let action = Action::Open(Page::Post(id));
        buttons.push(("Look at the post".to_string(), Style::Plain, action));
    }
    if let Some(id) = entry["owner"].as_str() {
        let action = Action::Open(Page::Admin(AdminPage::User(id.to_string())));
        buttons.push(("Look at the member".to_string(), Style::Plain, action));
    }
    if entry["status"] == "open" {
        let path = format!("/v1/admin/reports/{}", number(&entry["id"]));
        for (label, style, status) in [
            ("Done: something was wrong", Style::Blue, "resolved"),
            ("Done: nothing was wrong", Style::Plain, "dismissed"),
        ] {
            let body = json!({ "status": status });
            let action = decide(label, "", &path, body, Vec::new());
            buttons.push((label.to_string(), style, action));
        }
    }
    sheet(context, format!("{kind} of {owner}"), buttons)
}

fn appeals(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/admin/appeals")?);
    let mut items = Vec::new();
    for entry in rows {
        let kind = sanction_name(context, entry["kind"].as_str().unwrap_or_default());
        items.push(header(&format!("{} · {kind}", string(&entry["username"]))));
        items.push(Item::Text(String::new(), string(&entry["text"])));
        let row = cell("The decision", string(&entry["actor_name"]));
        items.push(Item::Cell(row.detail(string(&entry["reason"]))));
        let path = format!("/v1/admin/appeals/{}", number(&entry["id"]));
        for (label, text, granted) in [
            ("Grant", "The sanction ends.", true),
            ("Refuse", "The sanction stays.", false),
        ] {
            let body = json!({ "granted": granted });
            let action = decide(label, text, &path, body, Vec::new());
            items.push(cell(label, "").does(action));
        }
    }
    Ok(none_yet(items, "None"))
}

fn odd(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/admin/suspicious")?);
    let rows = rows.iter().map(|entry| {
        let who = string(&entry["username"]);
        let subject = string(&entry["subject"]);
        let why = match entry["suspicion"].as_str().unwrap_or_default() {
            "burst" => "Very many at once",
            "too_early" => "Too early for the play time",
            "impossible" => "Outside of what the game allows",
            "too_fast" => "Too many points for the play time",
            "abnormal" => "Far better than everybody else",
            other => other,
        };
        let provider = string(&entry["provider"]);
        let provider = Provider::from_key(&provider)
            .map_or(provider.clone(), |provider| provider.title().to_string());
        let judge = |label: &str, text: &str, verdict: &str| {
            let mut body = json!({ "verdict": verdict });
            for name in ["user_id", "game", "provider", "subject", "score"] {
                if !entry[name].is_null() {
                    body[name] = entry[name].clone();
                }
            }
            decide(label, text, "/v1/admin/judge", body, Vec::new())
        };
        let accept = judge("Accept", "It counts for rankings then.", "accept");
        let remove = judge("Remove", "The member gets a notification.", "remove");
        let member = Page::Admin(AdminPage::User(string(&entry["user_id"])));
        let buttons = vec![
            ("Accept it".to_string(), Style::Blue, accept),
            ("Remove it".to_string(), Style::Red, remove),
            (
                "Look at the member".to_string(),
                Style::Plain,
                Action::Open(member),
            ),
        ];
        let value = match &entry["value"] {
            Value::String(value) => value.clone(),
            value => value.to_string(),
        };
        cell(
            format!("{who}: {value}"),
            ago(context, number(&entry["at"])),
        )
        .detail(join([
            some(&entry["game_name"]),
            Some(provider),
            Some(subject.clone()),
            Some(why.to_string()),
        ]))
        .does(sheet(context, format!("{who}: {subject}"), buttons))
    });
    let mut items = none_yet(rows.collect(), "None");
    items.push(note(
        "They don't count for rankings until someone has looked at them.",
    ));
    Ok(items)
}

fn contributions(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/admin/contributions")?);
    let mut items = Vec::new();
    for entry in rows {
        let who = entry["username"].as_str().unwrap_or("deleted account");
        let name = string(&entry["data"]["name"]);
        items.push(header(&format!("{name} · {who}")));
        let row = cell(string(&entry["game"]), "").detail(string(&entry["comment"]));
        items.push(Item::Cell(row));
        let text = serde_json::to_string_pretty(&entry["data"]["services"]).unwrap_or_default();
        // All of it would be too large for one picture.
        for part in text.lines().collect::<Vec<_>>().chunks(40) {
            items.push(Item::Text(String::new(), part.join("\n")));
        }
        let path = format!("/v1/admin/contributions/{}", number(&entry["id"]));
        for (label, text, accept) in [
            ("Accept", "It replaces what is there for this game.", true),
            ("Refuse", "", false),
        ] {
            let body = json!({ "accept": accept });
            let action = decide(label, text, &path, body, Vec::new());
            items.push(cell(label, "").does(action));
        }
    }
    Ok(none_yet(items, "None"))
}

fn invitation_form() -> Form {
    let days = options(&[("7", "One week"), ("30", "30 days"), ("1", "One day")]);
    let request = Request::new("POST", "/v1/admin/invitations", json!({})).then(Then::ShowCode(
        "Send this code to them. It is shown only now.",
    ));
    let fields = vec![
        Field::new("note", "For whom", Kind::Text).most(100),
        Field::choice("days", "Valid for", days).sent(As::Number),
    ];
    form("New Invitation", "For one person.", request, fields)
}

fn invitations(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/admin/invitations")?);
    let rows = rows.iter().map(|entry| {
        let note = string(&entry["note"]);
        let expires = number(&entry["expires"]);
        let by = entry["created_by"].as_str().unwrap_or("deleted account");
        let state = match entry["used_by"].as_str() {
            Some(name) => name.to_string(),
            None if expires < now() => "Expired".to_string(),
            None => "Not used yet".to_string(),
        };
        let row = cell(note.clone(), state).detail(format!("by {by} · until {}", date(expires)));
        if entry["used_by"].is_string() {
            return Item::Cell(row);
        }
        let path = format!("/v1/admin/invitations/{}", number(&entry["id"]));
        withdraw(context, row, note, path)
    });
    Ok(none_yet(
        rows.collect(),
        "None yet. Tap + to invite someone.",
    ))
}
fn withdraw(context: &Context, row: super::items::Cell, text: String, path: String) -> Item {
    let request = Request::new("DELETE", path, Value::Null);
    row.does(confirm(
        context,
        "Withdraw?".to_string(),
        text,
        "Withdraw".to_string(),
        send(request),
    ))
}

fn badge_form(badge: Option<&Value>) -> Form {
    let old = |name: &str| badge.map_or(String::new(), |badge| string(&badge[name]));
    let colors = ["gold", "silver", "bronze", "blue", "green", "red", "purple"];
    let colors = colors.map(|color| (color, color));
    let mut color = Field::choice("color", "Color", options(&colors));
    if badge.is_some() {
        color = color.value(old("color"));
    }
    let mut fields = vec![
        Field::new("title", "Title", Kind::Text)
            .value(old("title"))
            .most(100),
        Field::new("text", "Text", Kind::Text)
            .value(old("text"))
            .most(200),
        color,
    ];
    let id = old("id");
    if badge.is_none() {
        let field = Field::new("id", "Identifier", Kind::Text).hint("beta-tester");
        fields.insert(0, field.most(40));
    }
    let title = if badge.is_some() {
        "Change Badge"
    } else {
        "New Badge"
    };
    let request = Request::new("PUT", format!("/v1/admin/badges/{id}"), json!({}));
    form(title, "", request, fields)
}

fn badges(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/admin/badges")?);
    let is_admin = rank(context) >= ADMINISTRATOR;
    let rows = rows.iter().map(|badge| {
        let row = cell(string(&badge["title"]), string(&badge["color"]))
            .icon(Icon::Star)
            .detail(string(&badge["text"]));
        if is_admin {
            row.does(fill(badge_form(Some(badge))))
        } else {
            Item::Cell(row)
        }
    });
    Ok(none_yet(rows.collect(), "None yet"))
}

fn announcements(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/announcements")?);
    let rows = rows.iter().map(|entry| {
        let title = string(&entry["title"]);
        let row = cell(title.clone(), date(number(&entry["at"]))).detail(string(&entry["text"]));
        let path = format!("/v1/admin/announcements/{}", number(&entry["id"]));
        withdraw(context, row, title, path)
    });
    Ok(none_yet(rows.collect(), "None yet. Tap + to write one."))
}

fn settings(context: &Context) -> Items {
    let values = context.get("/v1/admin/settings")?;
    let path = |key: &str| format!("/v1/admin/settings/{key}");
    let mut items = vec![header("New accounts")];
    let names = options(&[
        ("open", "Everybody"),
        ("invitation", "With an invitation"),
        ("closed", "Nobody"),
    ]);
    let current = string(&values["registration"]);
    let shown = names.iter().find(|(value, _)| *value == current);
    let row = cell(
        "Who can join",
        shown.map_or(String::new(), |(_, label)| label.clone()),
    );
    if rank(context) == OWNER {
        let fields = vec![
            Field::choice("value", "Who can join", names).value(current),
            reason(),
        ];
        let request = Request::new("PUT", path("registration"), json!({}));
        items.push(row.does(fill(form("New Accounts", "", request, fields))));
    } else {
        items.push(Item::Cell(row));
        items.push(note("Only the owner can change this."));
    }
    items.push(header("Features"));
    for (key, label) in [
        ("posts", "Posts and comments"),
        ("challenges", "Challenges"),
        ("maintenance", "Maintenance"),
    ] {
        let is_on = is_set(&values[key]);
        let mut row = cell(label, "");
        row.switch = Some(is_on);
        let request = Request::new("PUT", path(key), json!({ "value": !is_on }));
        let title = if is_on { "Turn Off" } else { "Turn On" };
        items.push(row.does(fill(form(title, label, request, vec![reason()]))));
    }
    items.push(note(
        "During maintenance, devices keep new results and send them later.",
    ));
    let fields = vec![
        Field::new("value", "Rules", Kind::Area)
            .value(string(&values["rules"]))
            .most(20_000),
        reason(),
    ];
    let request = Request::new("PUT", path("rules"), json!({}));
    let text = "Shown to everybody who wants to join.";
    let rules = cell("Rules", "").does(fill(form("Rules", text, request, fields)));
    items.push(rules);
    Ok(items)
}

fn games(context: &Context) -> Items {
    let (rows, more) = context.list("/v1/games")?;
    let mut items: Vec<Item> = rows
        .into_iter()
        .map(|game| {
            let id = string(&game["id"]);
            let fields = vec![
                Field::new("name", "Name", Kind::Text)
                    .value(string(&game["name"]))
                    .most(100),
                Field::new("hidden", "Hidden", Kind::Switch),
                reason(),
            ];
            let path = format!("/v1/admin/games/{}", super::pages::escape(&id));
            let request = Request::new("PATCH", path, json!({}));
            cell(string(&game["name"]), "")
                .icon(Icon::Games)
                .detail(id.clone())
                .does(fill(form("Change Game", &id, request, fields)))
        })
        .collect();
    items.extend(more);
    Ok(none_yet(items, "None yet"))
}

fn audit(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/admin/audit")?);
    let rows = rows.iter().map(|entry| {
        let title = format!(
            "{}: {}",
            string(&entry["actor_name"]),
            string(&entry["action"])
        );
        let row = cell(title, ago(context, number(&entry["at"])));
        Item::Cell(row.detail(join([
            some(&entry["target_name"]),
            some(&entry["reason"]),
            some(&entry["detail"]).filter(|detail| detail != "{}"),
        ])))
    });
    Ok(none_yet(rows.collect(), "None"))
}

fn security(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/admin/security")?);
    let rows = rows.iter().map(|entry| {
        let row = cell(string(&entry["kind"]), ago(context, number(&entry["at"])));
        Item::Cell(row.detail(join([
            some(&entry["username"]),
            some(&entry["address"]),
            some(&entry["detail"]).filter(|detail| detail != "{}"),
        ])))
    });
    Ok(none_yet(rows.collect(), "None"))
}

fn errors(context: &Context) -> Items {
    let rows = rows_of(context.get("/v1/admin/errors")?);
    let rows = rows.iter().map(|entry| {
        let at = date_time(number(&entry["at"]));
        let text = format!("{at}\n{}", string(&entry["trace"]));
        Item::Text(string(&entry["request"]), text)
    });
    Ok(none_yet(rows.collect(), "None"))
}
