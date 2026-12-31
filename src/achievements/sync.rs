/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Exchanges the player's data with an achievement server, if they signed in
//! to one. All requests are made on a thread of their own, and the database is
//! never locked during one, so a slow network can't slow down a game.
//!
//! See `achievement-server/docs/api.md` for the interface of the server.

use super::store::{self, Event, Score, Store};
use super::{metadata, password, with_store};
use serde_json::{json, Value};
use std::io::Read;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

const BATCH: u32 = 200;
const MAX_RESPONSE: u64 = 16 * 1024 * 1024;
const FIRST_RETRY: Duration = Duration::from_secs(15);
const LAST_RETRY: Duration = Duration::from_secs(15 * 60);
/// How often the server hears that the player is here, at most. Its free plan
/// has a limited number of requests.
const POLL: Duration = Duration::from_secs(60);
/// The server for those who have no other, chosen when HyperHLE is built.
const BUILT_IN_SERVER: Option<&str> = option_env!("HYPERHLE_ACHIEVEMENT_SERVER");

const SERVER: &str = "server";
const ACCESS_TOKEN: &str = "access_token";
const REFRESH_TOKEN: &str = "refresh_token";
const USER_NAME: &str = "user_name";
const DEVICE: &str = "device";
/// The last event from the server that this device has. Separate for each
/// profile, because each belongs to an account of its own.
const CURSOR: &str = "cursor";
/// The last notification that was shown.
const NOTIFICATION: &str = "notification";
/// The last code for GitHub, until its session has begun.
const GITHUB_CODE: &str = "github_code";

static REQUESTED: Mutex<bool> = Mutex::new(false);
static WAKE: Condvar = Condvar::new();
static WORKER: Once = Once::new();
/// Only one at a time sends events, or changes the account.
static EXCHANGE: Mutex<()> = Mutex::new(());
/// Only one request at a time may use the refresh token: a server takes a
/// second use as a sign that it was stolen.
static REFRESH: Mutex<()> = Mutex::new(());
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);
/// From `--achievement-server=`.
static SERVER_OPTION: Mutex<Option<String>> = Mutex::new(None);
static UNREAD: AtomicI64 = AtomicI64::new(0);
/// Changes with everything here that [super::dashboard] shows.
static REVISION: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// There is no account, or its session has ended.
    SignedOut,
    /// The server refused. It has a name for the reason, and a text.
    Refused { code: String, text: String },
    /// Try again later.
    Offline(String),
    /// Something has to be typed for this.
    Missing(String),
    /// The new password was typed in two ways.
    Mismatch,
    /// The new password isn't long enough.
    TooShort,
}

impl Error {
    pub fn refused(text: &str) -> Self {
        Error::Refused {
            code: String::new(),
            text: text.to_string(),
        }
    }
    pub fn missing(what: &str) -> Self {
        Error::Missing(what.to_string())
    }
    /// The server's name for the reason.
    pub fn code(&self) -> &str {
        match self {
            Error::Refused { code, .. } => code,
            _ => "",
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::SignedOut => write!(f, "Not signed in"),
            Error::Refused { text, .. } | Error::Offline(text) => write!(f, "{text}"),
            Error::Missing(what) => write!(f, "{what}?"),
            Error::Mismatch => write!(f, "The passwords aren't the same"),
            Error::TooShort => write!(f, "The password needs 10 characters"),
        }
    }
}

fn malformed() -> Error {
    Error::Offline("The server's answer is malformed".to_string())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub server: String,
    pub user_name: String,
}

/// Settings that belong to the active profile.
fn key(store: &Store, name: &str) -> store::Result<String> {
    Ok(format!("{name}:{}", store.profile()?.uuid))
}
fn get(name: &str) -> Option<String> {
    with_store(|store| store.meta(&key(store, name)?)).flatten()
}
fn set(name: &str, value: &str) {
    with_store(|store| store.set_meta(&key(store, name)?, value));
}

/// For when the database is in use already.
pub(super) fn account_in(store: &Store) -> store::Result<Option<Account>> {
    let server = store.meta(&key(store, SERVER)?)?;
    let user_name = store.meta(&key(store, USER_NAME)?)?;
    Ok(server
        .zip(user_name)
        .map(|(server, user_name)| Account { server, user_name }))
}
pub fn account() -> Option<Account> {
    with_store(|store| account_in(store)).flatten()
}

/// Whether the account can be used, or the player has to sign in again.
pub fn is_signed_in() -> bool {
    account().is_some() && get(REFRESH_TOKEN).is_some()
}

pub fn unread() -> i64 {
    UNREAD.load(Ordering::Relaxed)
}
/// After the player has read some.
pub(super) fn set_unread(count: i64) {
    UNREAD.store(count, Ordering::Relaxed);
}

pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}
pub(super) fn changed() {
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// Why the last exchange failed.
pub fn last_error() -> Option<String> {
    LAST_ERROR.lock().unwrap().clone()
}

/// Starts the thread, if there is an account.
pub fn start() {
    if cfg!(test) || account().is_none() {
        return;
    }
    WORKER.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("achievement-sync".to_string())
            .spawn(work);
        if let Err(error) = spawned {
            log!("Achievements: no thread for the synchronization: {error}");
        }
    });
    request();
}

/// Asks for an exchange soon. Doesn't wait for it.
pub fn request() {
    *REQUESTED.lock().unwrap() = true;
    WAKE.notify_one();
}

fn work() {
    // When to try again after a failure, and how long that wait is.
    let mut retry: Option<(Instant, Duration)> = None;
    let mut poll = Instant::now();
    let mut wanted = false;
    loop {
        let mut requested = REQUESTED.lock().unwrap();
        loop {
            wanted |= std::mem::take(&mut *requested);
            let until = match retry {
                // New events don't make a server reachable.
                Some((at, _)) => Some(at),
                None if wanted => break,
                None if is_signed_in() => Some(poll),
                None => None,
            };
            requested = match until {
                None => WAKE.wait(requested).unwrap(),
                Some(until) => {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    WAKE.wait_timeout(requested, left).unwrap().0
                }
            };
        }
        drop(requested);
        let mut result = Ok(());
        if wanted {
            // Achievements often come in groups.
            std::thread::sleep(Duration::from_secs(1));
            result = exchange();
            wanted = matches!(result, Err(Error::Offline(_)));
        }
        if result.is_ok() && poll <= Instant::now() {
            result = presence().map(|wait| poll = Instant::now() + wait);
        }
        retry = match result {
            Ok(()) | Err(Error::SignedOut) => None,
            Err(error) => {
                let delay = retry.map_or(FIRST_RETRY, |(_, delay)| (delay * 2).min(LAST_RETRY));
                log!("Achievements: synchronization failed, next try in {delay:?}: {error}");
                Some((Instant::now() + delay, delay))
            }
        };
        changed();
    }
}

/// Tells the server that the player is here, and in which game. Returns when
/// to do it again.
fn presence() -> Result<Duration, Error> {
    let _guard = EXCHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let mut body = json!({});
    let game = super::current_game();
    if !game.is_empty() {
        body["game"] = game.into();
    }
    if let Some(known) = get(NOTIFICATION).and_then(|id| id.parse::<i64>().ok()) {
        body["notification"] = known.into();
    }
    let answer = ask("POST", "/v1/presence", Some(body))?;
    if let Some(latest) = answer["notification"].as_i64() {
        set(NOTIFICATION, &latest.to_string());
    }
    UNREAD.store(
        answer["unread"]["notifications"].as_i64().unwrap_or(0),
        Ordering::Relaxed,
    );
    for notification in answer["notifications"].as_array().into_iter().flatten() {
        let data = &notification["data"];
        let kind = notification["kind"].as_str().unwrap_or_default();
        let who = data["player"]["username"].as_str().unwrap_or_default();
        let what = ["title", "text", "reason", "answer"]
            .iter()
            .find_map(|name| data[*name].as_str())
            .filter(|text| !text.is_empty());
        super::banner::show_notification(kind, who, what.unwrap_or_default());
    }
    let wait = answer["poll"].as_u64().unwrap_or(0).min(3600);
    Ok(POLL.max(Duration::from_secs(wait)))
}

/// Asks the server something for the account of the active profile. It takes
/// a while, so this isn't for the thread of the game.
pub(super) fn ask(method: &str, path: &str, body: Option<Value>) -> Result<Value, Error> {
    let body = body.map_or(Body::Nothing, Body::Json);
    parse(authorized(method, path, &body)?)
}
/// Sends a photo.
pub(super) fn upload(method: &str, path: &str, bytes: Vec<u8>) -> Result<Value, Error> {
    parse(authorized(method, path, &Body::Photo(bytes))?)
}
/// Gets a photo.
pub(super) fn download(path: &str) -> Result<Vec<u8>, Error> {
    authorized("GET", path, &Body::Nothing)
}

/// Asks something that is possible without an account. If the server begins a
/// session with this, the active profile gets the account.
pub(super) fn ask_openly(method: &str, path: &str, mut body: Value) -> Result<Value, Error> {
    let server = server().ok_or_else(|| Error::refused("There is no server"))?;
    let profile = active_profile();
    if ["/v1/auth/login", "/v1/auth/register"].contains(&path) {
        body["device"] = device();
    }
    let body = match method {
        "GET" => Body::Nothing,
        _ => Body::Json(body),
    };
    let answer = send(&server, method, path, None, &body)?;
    if answer["access_token"].is_string() {
        begin_session(&server, &answer, profile.as_deref(), None)?;
    }
    Ok(answer)
}

/// Sends what the server doesn't have and gets what it has from other devices.
pub fn exchange() -> Result<(), Error> {
    let result = exchange_all();
    *LAST_ERROR.lock().unwrap() = result
        .as_ref()
        .err()
        .filter(|error| **error != Error::SignedOut)
        .map(ToString::to_string);
    result
}

fn exchange_all() -> Result<(), Error> {
    let _guard = EXCHANGE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let (pending, cursor, profile) = with_store(|store| {
            let cursor = store.meta(&key(store, CURSOR)?)?;
            Ok((store.pending_events(BATCH)?, cursor, store.profile()?.uuid))
        })
        .ok_or_else(|| Error::Offline("The database failed".to_string()))?;
        let cursor: i64 = cursor.and_then(|cursor| cursor.parse().ok()).unwrap_or(0);
        let sent = pending.len();
        let body = json!({
            "profile": profile,
            "cursor": cursor,
            "events": pending.iter().map(event_to_json).collect::<Vec<_>>(),
        });
        let answer = ask("POST", "/v1/sync", Some(body))?;
        let new_cursor = answer["cursor"].as_i64().ok_or_else(malformed)?;
        // Events that the server refuses can't become valid by sending them
        // again. They stay in the local database.
        let mut done: Vec<String> = Vec::new();
        for uuid in answer["accepted"].as_array().ok_or_else(malformed)? {
            done.extend(uuid.as_str().map(ToString::to_string));
        }
        for refused in answer["rejected"].as_array().ok_or_else(malformed)? {
            log!("Achievements: the server refused an event: {refused}");
            done.extend(refused["uuid"].as_str().map(ToString::to_string));
        }
        let remote: Vec<Event> = answer["events"]
            .as_array()
            .ok_or_else(malformed)?
            .iter()
            .filter_map(event_from_json)
            .collect();
        with_store(|store| {
            // The player may have changed the profile during the request.
            if store.profile()?.uuid != profile {
                return Ok(());
            }
            store.confirm_events(&done)?;
            for event in &remote {
                store.merge_event(event)?;
            }
            store.set_meta(&key(store, CURSOR)?, &new_cursor.to_string())
        })
        .ok_or_else(|| Error::Offline("The database failed".to_string()))?;
        let more = answer["more"].as_bool().unwrap_or(false);
        if !more && (sent < BATCH as usize || done.is_empty()) {
            break;
        }
    }
    update_metadata();
    Ok(())
}

/// Gets the titles for games whose achievements only have identifiers.
fn update_metadata() {
    let games = with_store(|store| {
        let mut games = Vec::new();
        for summary in store.games()? {
            let achievements = store.achievements(&summary.game, None)?;
            let lacks_titles = achievements.iter().any(|a| a.definition.title.is_empty());
            let checked = store.meta(&format!("metadata_checked:{}", summary.game))?;
            let checked: i64 = checked.and_then(|at| at.parse().ok()).unwrap_or(0);
            if lacks_titles && store::now() - checked > 24 * 60 * 60 {
                games.push(summary.game);
            }
        }
        Ok(games)
    });
    for game in games.unwrap_or_default() {
        let result = ask("GET", &format!("/v1/metadata/{game}"), None);
        let checked = match result {
            Ok(data) => {
                metadata::save(&game, &data.to_string()).map_err(|text| Error::refused(&text))
            }
            Err(error) => Err(error),
        };
        if matches!(checked, Err(Error::Offline(_) | Error::SignedOut)) {
            return;
        }
        with_store(|store| {
            store.set_meta(
                &format!("metadata_checked:{game}"),
                &store::now().to_string(),
            )?;
            metadata::install(store, &game)
        });
    }
}

fn event_to_json(event: &Event) -> Value {
    json!({
        "uuid": event.uuid,
        "kind": event.kind,
        "game": event.game,
        "version": event.version,
        "provider": event.provider,
        "subject": event.subject,
        "value": event.value.map(Score::to_json),
        "at": event.at,
        "assisted": event.assisted,
    })
}

fn event_from_json(json: &Value) -> Option<Event> {
    let string = |name: &str| json[name].as_str().map(ToString::to_string);
    Some(Event {
        uuid: string("uuid")?,
        kind: string("kind")?,
        game: string("game")?,
        version: string("version")?,
        provider: string("provider")?,
        subject: string("subject")?,
        value: match json["value"].as_i64() {
            Some(value) => Some(Score::Int(value)),
            None => json["value"].as_f64().map(Score::Real),
        },
        at: json["at"].as_i64()?,
        assisted: json["assisted"].as_bool()?,
    })
}

// Accounts

/// Checks the address of a server and removes what doesn't belong there.
/// Passwords must not be sent without encryption, except inside of the
/// player's own network, for people who test a server.
pub fn normalize_server(address: &str) -> Result<String, Error> {
    let address = address.trim();
    let (scheme, rest) = address.split_once("://").unwrap_or(("https", address));
    let rest = rest.trim_end_matches('/');
    let refuse = |reason: &str| Err(Error::refused(reason));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if host.is_empty() || host.contains(['@', ' ']) {
        return refuse("This isn't the address of a server");
    }
    let name = match host.strip_prefix('[') {
        Some(host) => host.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    let is_local = name == "localhost"
        || match name.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private(),
            Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback(),
            Err(_) => false,
        };
    match scheme {
        "https" => Ok(format!("https://{rest}")),
        "http" if is_local => Ok(format!("http://{rest}")),
        _ => refuse("The address must begin with https://"),
    }
}

/// Which server to sign in to, if any is known. Players are never asked for
/// it: it comes with HyperHLE.
pub fn server() -> Option<String> {
    let option = SERVER_OPTION.lock().unwrap().clone();
    option.or_else(|| BUILT_IN_SERVER.and_then(|server| normalize_server(server).ok()))
}

pub fn set_server_option(address: &str) -> Result<(), Error> {
    *SERVER_OPTION.lock().unwrap() = Some(normalize_server(address)?);
    Ok(())
}

/// Where a code is entered, and nowhere else: a server can't send the player
/// to a page that only looks like it.
const GITHUB_PAGE: &str = "https://github.com/login/device";

/// Asks whether the code was entered.
const GITHUB_TOKEN: &str = "/v1/auth/github/token";

const GITHUB_BUSY: &str = "github_failed";

/// How far signing in with GitHub is. HyperHLE never sees a password or a
/// token of GitHub: the player confirms a code there.
/// <https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps#device-flow>
#[derive(Clone, Debug, PartialEq)]
pub enum SignIn {
    Idle,
    Starting,
    Code { code: String, url: &'static str },
    Failed(Error),
}
static SIGN_IN: Mutex<(u64, SignIn)> = Mutex::new((0, SignIn::Idle));

pub fn sign_in_state() -> SignIn {
    SIGN_IN.lock().unwrap().1.clone()
}

/// Begins something new and returns its number. What runs for the previous one
/// notices this and ends.
fn next_sign_in(state: SignIn) -> u64 {
    let mut current = SIGN_IN.lock().unwrap();
    *current = (current.0 + 1, state);
    changed();
    current.0
}
fn update_sign_in(number: u64, state: SignIn) -> bool {
    let mut current = SIGN_IN.lock().unwrap();
    if current.0 != number {
        return false;
    }
    current.1 = state;
    changed();
    true
}
fn is_current_sign_in(number: u64) -> bool {
    SIGN_IN.lock().unwrap().0 == number
}

pub fn cancel_sign_in() {
    next_sign_in(SignIn::Idle);
}

/// What the player signs in to GitHub for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Purpose {
    /// A new session. A server may want an invitation for new accounts.
    SignIn(Option<String>),
    /// To connect it to the account that the profile has, which has a
    /// password.
    Connect(Option<String>),
}

/// Signs the active profile in to [server] with GitHub, on a thread of its
/// own.
pub(super) fn begin_sign_in(purpose: Purpose) {
    let number = next_sign_in(SignIn::Starting);
    std::thread::spawn(move || {
        let state = match sign_in(purpose, number) {
            Ok(()) => SignIn::Idle,
            Err(error) => {
                log!("Achievements: signing in failed: {error}");
                SignIn::Failed(error)
            }
        };
        update_sign_in(number, state);
    });
}

fn active_profile() -> Option<String> {
    with_store(|store| store.profile()).map(|profile| profile.uuid)
}
fn device() -> Value {
    json!({
        "id": device_id(),
        "name": format!("HyperHLE ({})", std::env::consts::OS),
    })
}

fn sign_in(purpose: Purpose, number: u64) -> Result<(), Error> {
    let profile = active_profile();
    let mut body = json!({ "device": device() });
    let is_connecting = matches!(purpose, Purpose::Connect(_));
    let (server, answer) = match purpose {
        Purpose::SignIn(invitation) => {
            if finish_confirmed(profile.as_deref(), number)? {
                return Ok(());
            }
            if let Some(invitation) = invitation {
                body["invitation"] = invitation.into();
            }
            let server = server().ok_or_else(|| Error::refused("There is no server"))?;
            let body = Body::Json(body);
            let begin = || send(&server, "POST", "/v1/auth/github", None, &body);
            let Some(answer) = while_github_is_busy(number, begin)? else {
                return Ok(());
            };
            (server, answer)
        }
        Purpose::Connect(password) => {
            let account = account().ok_or(Error::SignedOut)?;
            if let Some(password) = password {
                body["key"] = password::key_for(&account.user_name, &password)?.into();
            }
            let begin = || ask("POST", "/v1/account/github", Some(body.clone()));
            let Some(answer) = while_github_is_busy(number, begin)? else {
                return Ok(());
            };
            (account.server, answer)
        }
    };
    let text = |name: &str| answer[name].as_str().map(ToString::to_string);
    let device_code = text("device_code").ok_or_else(malformed)?;
    let code = text("user_code").ok_or_else(malformed)?;
    if text("verification_uri").as_deref() != Some(GITHUB_PAGE) {
        return Err(malformed());
    }
    let mut interval = Duration::from_secs(answer["interval"].as_u64().unwrap_or(5).clamp(1, 60));
    let lifetime = Duration::from_secs(answer["expires_in"].as_u64().unwrap_or(900));
    let end = Instant::now() + lifetime;
    let url = GITHUB_PAGE;
    if !update_sign_in(number, SignIn::Code { code, url }) {
        return Ok(());
    }
    if !is_connecting {
        let expires = store::now() + lifetime.as_secs() as i64;
        let confirmed = json!({ "server": server, "code": device_code, "expires": expires });
        set(GITHUB_CODE, &confirmed.to_string());
    }
    loop {
        wait_for_player(interval);
        let asking = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        if !is_current_sign_in(number) {
            return Ok(());
        }
        let error = match ask_for_session(&server, &device_code) {
            Ok(answer) => {
                return begin_session(&server, &answer, profile.as_deref(), Some(number));
            }
            Err(error) => error,
        };
        drop(asking);
        match error.code() {
            "slow_down" => interval += Duration::from_secs(5),
            // GitHub's troubles pass, and the code stays good.
            "authorization_pending" | GITHUB_BUSY => (),
            // The network may come back.
            _ if matches!(error, Error::Offline(_)) => (),
            _ => return Err(error),
        }
        if Instant::now() > end {
            return Err(Error::refused("The code has expired"));
        }
    }
}

/// GitHub refuses the server now and then, for some seconds. It mustn't be the
/// player who has to try again. Returns nothing if the player gave up.
fn while_github_is_busy(
    number: u64,
    request: impl Fn() -> Result<Value, Error>,
) -> Result<Option<Value>, Error> {
    let end = Instant::now() + Duration::from_secs(45);
    loop {
        match request() {
            Err(error) if error.code() == GITHUB_BUSY && Instant::now() < end => (),
            result => return result.map(Some),
        }
        std::thread::sleep(Duration::from_secs(3));
        if !is_current_sign_in(number) {
            return Ok(None);
        }
    }
}

/// Held while a code is asked about and its session begins. The server
/// replaces the session if it's asked again, so only one may do it.
static ASKING: Mutex<()> = Mutex::new(());

fn ask_for_session(server: &str, device_code: &str) -> Result<Value, Error> {
    let body = Body::Json(json!({ "device_code": device_code }));
    send(server, "POST", GITHUB_TOKEN, None, &body)
}

/// Whether the player has confirmed the last code after all, and is signed in
/// now. Android may have ended HyperHLE while the browser was in front, or the
/// player came back and began again before the server was asked.
fn finish_confirmed(profile: Option<&str>, number: u64) -> Result<bool, Error> {
    let _asking = ASKING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(old) = get(GITHUB_CODE) else {
        return Ok(false);
    };
    let old: Value = serde_json::from_str(&old).unwrap_or_default();
    let (Some(server), Some(code)) = (old["server"].as_str(), old["code"].as_str()) else {
        return Ok(false);
    };
    let is_expired = old["expires"].as_i64().unwrap_or(0) < store::now();
    if is_expired || self::server().as_deref() != Some(server) {
        return Ok(false);
    }
    let Ok(answer) = ask_for_session(server, code) else {
        return Ok(false);
    };
    begin_session(server, &answer, profile, Some(number))?;
    Ok(true)
}

/// Raised whenever the player comes back to HyperHLE.
static RETURNS: Mutex<u64> = Mutex::new(0);
static RETURNED: Condvar = Condvar::new();

/// The player is back, most likely from the browser with the code.
pub fn player_returned() {
    *RETURNS.lock().unwrap() += 1;
    RETURNED.notify_all();
}

/// Waits between two questions for the server, but only shortly if the player
/// comes back meanwhile. A phone can stop HyperHLE behind the browser.
fn wait_for_player(interval: Duration) {
    let returns = RETURNS.lock().unwrap();
    let before = *returns;
    let result = RETURNED.wait_timeout_while(returns, interval, |now| *now == before);
    let is_back = result.is_ok_and(|(_, timeout)| !timeout.timed_out());
    if is_back {
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Uses the tokens from the server.
fn begin_session(
    server: &str,
    answer: &Value,
    profile: Option<&str>,
    number: Option<u64>,
) -> Result<(), Error> {
    let user_name = answer["user"]["username"].as_str().ok_or_else(malformed)?;
    let _guard = EXCHANGE.lock().unwrap_or_else(|e| e.into_inner());
    // It's for the profile that was active then, and for nobody else.
    let is_same = active_profile().as_deref() == profile;
    if !is_same || number.is_some_and(|number| !is_current_sign_in(number)) {
        end_session(server, answer["refresh_token"].as_str());
        return Ok(());
    }
    // The device has one session for a profile.
    if let Some(account) = account() {
        end_session(&account.server, get(REFRESH_TOKEN).as_deref());
    }
    accept(server, user_name, answer)
}

/// Without a connection, the session ends when it expires.
fn end_session(server: &str, token: Option<&str>) {
    if let Some(token) = token {
        let body = Body::Json(json!({ "refresh_token": token }));
        let _ = send(server, "POST", "/v1/auth/logout", None, &body);
    }
}

/// Adds the account to the active profile. What the profile has earned so far
/// is added to the account.
fn accept(server: &str, user_name: &str, answer: &Value) -> Result<(), Error> {
    let profile = active_profile().unwrap_or_default();
    save_tokens(&profile, answer)?;
    let old = account();
    let is_other = !old.is_some_and(|old| old.server == server && old.user_name == user_name);
    set(SERVER, server);
    set(USER_NAME, user_name);
    if is_other {
        set(CURSOR, "0");
        with_store(|store| {
            store.remove_meta(&key(store, NOTIFICATION)?)?;
            store.rename_profile(user_name)?;
            store.forget_confirmations()
        });
    }
    // It has done its work.
    with_store(|store| store.remove_meta(&key(store, GITHUB_CODE)?));
    *LAST_ERROR.lock().unwrap() = None;
    start();
    Ok(())
}

/// For an account whose name was changed.
pub(super) fn rename_account(user_name: &str) {
    set(USER_NAME, user_name);
    with_store(|store| store.rename_profile(user_name));
}

/// Signs out. The data of the profile stays on this device.
pub fn sign_out() {
    let _guard = EXCHANGE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(account) = account() {
        end_session(&account.server, get(REFRESH_TOKEN).as_deref());
    }
    forget_account();
    UNREAD.store(0, Ordering::Relaxed);
    changed();
}

fn forget_account() {
    for name in [
        SERVER,
        USER_NAME,
        ACCESS_TOKEN,
        REFRESH_TOKEN,
        CURSOR,
        NOTIFICATION,
    ] {
        with_store(|store| store.remove_meta(&key(store, name)?));
    }
}

fn device_id() -> String {
    let known = with_store(|store| store.meta(DEVICE)).flatten();
    known.unwrap_or_else(|| {
        let id = store::new_uuid();
        with_store(|store| store.set_meta(DEVICE, &id));
        id
    })
}

fn save_tokens(profile: &str, answer: &Value) -> Result<(), Error> {
    let (Some(access), Some(refresh)) = (
        answer["access_token"].as_str(),
        answer["refresh_token"].as_str(),
    ) else {
        return Err(malformed());
    };
    with_store(|store| {
        store.set_meta(&format!("{ACCESS_TOKEN}:{profile}"), access)?;
        store.set_meta(&format!("{REFRESH_TOKEN}:{profile}"), refresh)
    });
    Ok(())
}

/// The session of the active profile. All of it is read at once, so that no
/// server gets the token of another profile.
struct Session {
    profile: String,
    server: String,
    access: String,
    refresh: String,
}
fn session() -> Option<Session> {
    with_store(|store| {
        let profile = store.profile()?.uuid;
        let read = |name: &str| store.meta(&format!("{name}:{profile}"));
        let (server, access, refresh) = (read(SERVER)?, read(ACCESS_TOKEN)?, read(REFRESH_TOKEN)?);
        Ok(server
            .zip(access)
            .zip(refresh)
            .map(|((server, access), refresh)| Session {
                profile,
                server,
                access,
                refresh,
            }))
    })
    .flatten()
}

enum Body {
    Nothing,
    Json(Value),
    /// WebP
    Photo(Vec<u8>),
}

/// Sends a request for an account, and gets a new access token when the old
/// one has expired.
fn authorized(method: &str, path: &str, body: &Body) -> Result<Vec<u8>, Error> {
    let session = session().ok_or(Error::SignedOut)?;
    match transfer(&session.server, method, path, Some(&session.access), body) {
        Err(Error::SignedOut) => (),
        result => return result,
    }
    let access = refresh(&session)?;
    transfer(&session.server, method, path, Some(&access), body)
}

fn refresh(old: &Session) -> Result<String, Error> {
    let _guard = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
    let current = session().ok_or(Error::SignedOut)?;
    if current.profile != old.profile {
        return Err(Error::SignedOut);
    }
    // Another request has done it already.
    if current.access != old.access {
        return Ok(current.access);
    }
    let body = Body::Json(json!({ "refresh_token": current.refresh }));
    match send(&current.server, "POST", "/v1/auth/refresh", None, &body) {
        Ok(answer) => {
            save_tokens(&current.profile, &answer)?;
            let access = answer["access_token"].as_str().unwrap_or_default();
            Ok(access.to_string())
        }
        Err(Error::SignedOut) => {
            log!("Achievements: the session has ended, please sign in again.");
            with_store(|store| {
                store.remove_meta(&format!("{ACCESS_TOKEN}:{}", current.profile))?;
                store.remove_meta(&format!("{REFRESH_TOKEN}:{}", current.profile))
            });
            Err(Error::SignedOut)
        }
        Err(error) => Err(error),
    }
}

fn send(
    server: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &Body,
) -> Result<Value, Error> {
    parse(transfer(server, method, path, token, body)?)
}
fn parse(bytes: Vec<u8>) -> Result<Value, Error> {
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| Error::Offline("This isn't an achievement server".to_string()))
}

fn transfer(
    server: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &Body,
) -> Result<Vec<u8>, Error> {
    /// It keeps connections open, which makes the next request faster.
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    let agent = AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(40))
            // A redirect could send the token elsewhere.
            .redirects(0)
            .user_agent(concat!("HyperHLE/", env!("CARGO_PKG_VERSION")))
            .build()
    });
    let mut request = agent.request(method, &format!("{server}{path}"));
    // The connection may be dead since the browser was in front. The player
    // waits for this, and the server repeats an answer that was lost.
    if path == GITHUB_TOKEN {
        request = request.timeout(Duration::from_secs(10));
    }
    if let Some(token) = token {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    let result = match body {
        Body::Json(body) => request
            .set("Content-Type", "application/json")
            .send_string(&body.to_string()),
        Body::Photo(bytes) => request.set("Content-Type", "image/webp").send_bytes(bytes),
        Body::Nothing => request.call(),
    };
    let read = |response: ureq::Response| -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(MAX_RESPONSE)
            .read_to_end(&mut bytes)
            .map_err(|error| Error::Offline(error.to_string()))?;
        Ok(bytes)
    };
    match result {
        Ok(response) if response.status() < 300 => read(response),
        Ok(response) => Err(Error::Offline(format!("Status {}", response.status()))),
        Err(ureq::Error::Status(status, response)) => {
            let answer = read(response).and_then(parse).unwrap_or(Value::Null);
            let code = answer["error"].as_str().unwrap_or_default().to_string();
            let text = match answer["message"].as_str() {
                Some(message) => message.to_string(),
                None => format!("Status {status}"),
            };
            Err(match (status, code.as_str()) {
                // Something that was typed is wrong, not the session.
                (401, "bad_credentials" | "bad_code" | "code_required") => {
                    Error::Refused { code, text }
                }
                (401, _) => Error::SignedOut,
                (_, GITHUB_BUSY) => Error::Refused { code, text },
                (408 | 429 | 500..=599, _) => Error::Offline(text),
                _ => Error::Refused { code, text },
            })
        }
        Err(ureq::Error::Transport(error)) => Err(Error::Offline(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_need_encryption() {
        let ok = |address: &str| normalize_server(address).unwrap();
        assert_eq!(ok(" example.org/ "), "https://example.org");
        assert_eq!(ok("https://example.org/hle"), "https://example.org/hle");
        assert_eq!(ok("http://localhost:8000"), "http://localhost:8000");
        assert_eq!(ok("http://192.168.0.7:8000/"), "http://192.168.0.7:8000");
        assert_eq!(ok("http://[::1]:8000"), "http://[::1]:8000");
        for address in [
            "http://example.org",
            "http://localhost.example.org",
            "http://127.0.0.1@example.org",
            "ftp://localhost",
            "https://",
            "",
        ] {
            assert!(normalize_server(address).is_err(), "{address}");
        }
    }

    #[test]
    fn events_survive_the_way_through_json() {
        for value in [
            None,
            Some(Score::Int((1 << 53) + 1)),
            Some(Score::Real(59.25)),
        ] {
            let event = Event {
                uuid: store::new_uuid(),
                kind: "score".to_string(),
                game: "com.example".to_string(),
                version: "1.0".to_string(),
                provider: "crystal".to_string(),
                subject: "9".to_string(),
                value,
                at: 5,
                assisted: true,
            };
            let text = event_to_json(&event).to_string();
            let json = serde_json::from_str(&text).unwrap();
            assert_eq!(event_from_json(&json), Some(event));
        }
    }

    /// Who comes back from the browser doesn't wait for the next question.
    #[test]
    fn coming_back_ends_the_wait() {
        let start = Instant::now();
        let waiting = std::thread::spawn(|| wait_for_player(Duration::from_secs(60)));
        while !waiting.is_finished() && start.elapsed() < Duration::from_secs(20) {
            player_returned();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(waiting.is_finished());
        let start = Instant::now();
        wait_for_player(Duration::from_millis(20));
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
