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
use super::{metadata, with_store};
use serde_json::{json, Value};
use std::io::Read;
use std::sync::{Condvar, Mutex, Once};
use std::time::Duration;

const BATCH: u32 = 200;
const MAX_RESPONSE: u64 = 16 * 1024 * 1024;
const FIRST_RETRY: Duration = Duration::from_secs(15);
const LAST_RETRY: Duration = Duration::from_secs(15 * 60);

const SERVER: &str = "server";
const ACCESS_TOKEN: &str = "access_token";
const REFRESH_TOKEN: &str = "refresh_token";
const USER_NAME: &str = "user_name";
const DEVICE: &str = "device";
/// The last event from the server that this device has. Separate for each
/// profile, because each belongs to an account of its own.
const CURSOR: &str = "cursor";

static REQUESTED: Mutex<bool> = Mutex::new(false);
static WAKE: Condvar = Condvar::new();
static WORKER: Once = Once::new();
/// Only one request at a time may use the refresh token: a server takes a
/// second use as a sign that it was stolen.
static EXCHANGE: Mutex<()> = Mutex::new(());
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

#[derive(Debug, PartialEq)]
pub enum Error {
    /// There is no account, or its session has ended.
    SignedOut,
    /// The server wants the code of the second factor.
    NeedsCode,
    /// The server refused, with this reason.
    Refused(String),
    /// Try again later.
    Offline(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::SignedOut => write!(f, "Not signed in"),
            Error::NeedsCode => write!(f, "A code is needed"),
            Error::Refused(reason) | Error::Offline(reason) => write!(f, "{reason}"),
        }
    }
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

pub fn account() -> Option<Account> {
    Some(Account {
        server: get(SERVER)?,
        user_name: get(USER_NAME)?,
    })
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
    let mut retry: Option<Duration> = None;
    loop {
        let mut requested = REQUESTED.lock().unwrap();
        match retry {
            Some(delay) => {
                // New events don't make a server reachable.
                drop(requested);
                std::thread::sleep(delay);
                requested = REQUESTED.lock().unwrap();
            }
            None => {
                while !*requested {
                    requested = WAKE.wait(requested).unwrap();
                }
            }
        }
        *requested = false;
        drop(requested);
        // Achievements often come in groups.
        std::thread::sleep(Duration::from_secs(1));
        match exchange() {
            Ok(()) | Err(Error::SignedOut) => retry = None,
            Err(error) => {
                let delay = retry.map_or(FIRST_RETRY, |delay| (delay * 2).min(LAST_RETRY));
                log!("Achievements: synchronization failed, next try in {delay:?}: {error}");
                retry = Some(delay);
            }
        }
    }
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
    let account = account().ok_or(Error::SignedOut)?;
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
        let answer = authorized(&account, "POST", "/v1/sync", Some(&body))?;
        let malformed = || Error::Offline("The server's answer is malformed".to_string());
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
    update_metadata(&account);
    Ok(())
}

/// Gets the titles for games whose achievements only have identifiers.
fn update_metadata(account: &Account) {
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
        let result = authorized(account, "GET", &format!("/v1/metadata/{game}"), None);
        let checked = match result {
            Ok(data) => metadata::save(&game, &data.to_string()).map_err(Error::Refused),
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
    let refuse = |reason: &str| Err(Error::Refused(reason.to_string()));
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

/// Signs the active profile in, or makes a new account for it. What the
/// profile has earned so far is added to the account.
pub fn sign_in(
    server: &str,
    user_name: &str,
    password: &str,
    code: Option<&str>,
    new_account: bool,
) -> Result<(), Error> {
    let _guard = EXCHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let server = normalize_server(server)?;
    let device = device_id();
    let mut body = json!({
        "username": user_name,
        "password": password,
        "device": {"id": device, "name": std::env::consts::OS},
    });
    if let Some(code) = code {
        body["code"] = code.into();
    }
    let path = if new_account {
        "/v1/auth/register"
    } else {
        "/v1/auth/login"
    };
    let answer = send(&server, "POST", path, None, Some(&body))?;
    let is_other = account().is_some_and(|old| old.server != server || old.user_name != user_name);
    save_tokens(&answer)?;
    set(SERVER, &server);
    set(
        USER_NAME,
        answer["user"]["username"].as_str().unwrap_or(user_name),
    );
    if is_other || get(CURSOR).is_none() {
        set(CURSOR, "0");
        with_store(|store| store.forget_confirmations());
    }
    *LAST_ERROR.lock().unwrap() = None;
    drop(_guard);
    start();
    Ok(())
}

/// Signs out. The data of the profile stays on this device.
pub fn sign_out() {
    let _guard = EXCHANGE.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some(account), Some(token)) = (account(), get(REFRESH_TOKEN)) {
        // Without a connection, the session ends when it expires.
        let body = json!({"refresh_token": token});
        let _ = send(&account.server, "POST", "/v1/auth/logout", None, Some(&body));
    }
    forget_account();
}

fn forget_account() {
    for name in [SERVER, USER_NAME, ACCESS_TOKEN, REFRESH_TOKEN, CURSOR] {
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

fn save_tokens(answer: &Value) -> Result<(), Error> {
    let (Some(access), Some(refresh)) = (
        answer["access_token"].as_str(),
        answer["refresh_token"].as_str(),
    ) else {
        return Err(Error::Offline("The server's answer is malformed".to_string()));
    };
    set(ACCESS_TOKEN, access);
    set(REFRESH_TOKEN, refresh);
    Ok(())
}

/// Sends a request for an account, and gets a new access token when the old
/// one has expired. The caller holds [EXCHANGE].
fn authorized(
    account: &Account,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, Error> {
    let token = get(ACCESS_TOKEN).ok_or(Error::SignedOut)?;
    match send(&account.server, method, path, Some(&token), body) {
        Err(Error::SignedOut) => (),
        result => return result,
    }
    let refresh = get(REFRESH_TOKEN).ok_or(Error::SignedOut)?;
    let request = json!({"refresh_token": refresh});
    match send(&account.server, "POST", "/v1/auth/refresh", None, Some(&request)) {
        Ok(answer) => save_tokens(&answer)?,
        Err(Error::SignedOut) => {
            log!("Achievements: the session has ended, please sign in again.");
            with_store(|store| {
                store.remove_meta(&key(store, ACCESS_TOKEN)?)?;
                store.remove_meta(&key(store, REFRESH_TOKEN)?)
            });
            return Err(Error::SignedOut);
        }
        Err(error) => return Err(error),
    }
    let token = get(ACCESS_TOKEN).ok_or(Error::SignedOut)?;
    send(&account.server, method, path, Some(&token), body)
}

fn send(
    server: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> Result<Value, Error> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(40))
        // A redirect could send the token elsewhere.
        .redirects(0)
        .user_agent(concat!("HyperHLE/", env!("CARGO_PKG_VERSION")))
        .build();
    let mut request = agent.request(method, &format!("{server}{path}"));
    if let Some(token) = token {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    let result = match body {
        Some(body) => request
            .set("Content-Type", "application/json")
            .send_string(&body.to_string()),
        None => request.call(),
    };
    let read = |response: ureq::Response| -> Result<Value, Error> {
        let mut text = String::new();
        response
            .into_reader()
            .take(MAX_RESPONSE)
            .read_to_string(&mut text)
            .map_err(|error| Error::Offline(error.to_string()))?;
        if text.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text)
            .map_err(|_| Error::Offline("This isn't an achievement server".to_string()))
    };
    match result {
        Ok(response) if response.status() < 300 => read(response),
        Ok(response) => Err(Error::Offline(format!("Status {}", response.status()))),
        Err(ureq::Error::Status(status, response)) => {
            let answer = read(response).unwrap_or(Value::Null);
            let reason = answer["error"].as_str().unwrap_or_default();
            let text = match answer["message"].as_str() {
                Some(message) => message.to_string(),
                None => format!("Status {status}"),
            };
            Err(match (status, reason) {
                (_, "code_required") => Error::NeedsCode,
                (_, "bad_credentials") => Error::Refused(text),
                (401, _) => Error::SignedOut,
                (408 | 429 | 500..=599, _) => Error::Offline(text),
                _ => Error::Refused(text),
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
}
