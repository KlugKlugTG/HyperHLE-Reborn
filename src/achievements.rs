/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The achievement platform: what games report to Game Center, OpenFeint and
//! similar services, most of which are gone, ends up here.
//!
//! - [store] is the local database. Everything works with only this.
//! - [sdk] listens to the services' libraries inside the games.
//! - `crate::frameworks::game_kit` is Game Center.
//! - [banner] shows what was unlocked, on top of the game.
//! - [sync] exchanges data with a server, if the player has an account.
//!
//! Achievements are only unlocked by what a game reports. Nothing here
//! decides that a player has earned something.

pub mod banner;
pub mod metadata;
pub mod sdk;
pub mod store;
pub mod sync;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub use store::{Achievement, Definition, LeaderboardDefinition, Provider, Score, Source, Store};
use store::{Context, Outcome};

/// How often the play time is saved.
const SAVE_INTERVAL: Duration = Duration::from_secs(15);
/// A library that reports a score often passes through several of the methods
/// that [sdk] listens to. The same score so shortly after is the same report.
const SAME_REPORT: Duration = Duration::from_secs(2);

struct State {
    store: Option<Store>,
    /// The database couldn't be opened, don't try again.
    failed: bool,
    context: Context,
    session: Option<Session>,
    last_score: Option<(Provider, String, Score, Instant)>,
}

struct Session {
    uuid: String,
    started: Instant,
    saved: Instant,
}

static STATE: Mutex<State> = Mutex::new(State {
    store: None,
    failed: false,
    context: Context {
        game: String::new(),
        version: String::new(),
        assisted: false,
    },
    session: None,
    last_score: None,
});

/// Whether a cheat was used since the game was started.
static ASSISTED: AtomicBool = AtomicBool::new(false);

fn state() -> std::sync::MutexGuard<'static, State> {
    // A panic elsewhere mustn't take the player's progress with it.
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn database_path() -> PathBuf {
    match std::env::var_os("HYPERHLE_ACHIEVEMENTS_FILE") {
        Some(path) => path.into(),
        None => crate::paths::user_data_base_path().join(crate::paths::ACHIEVEMENTS_FILE),
    }
}

impl State {
    /// A game must start and run also when the database can't be used, so all
    /// errors end here.
    fn with_store<R>(&mut self, f: impl FnOnce(&mut Store) -> store::Result<R>) -> Option<R> {
        if self.store.is_none() && !self.failed {
            #[cfg(test)]
            let opened = Store::in_memory().map_err(|error| error.to_string());
            #[cfg(not(test))]
            let opened = Store::open(&database_path());
            match opened {
                Ok(store) => self.store = Some(store),
                Err(error) => {
                    self.failed = true;
                    log!("Achievements: the database can't be used: {error}");
                }
            }
        }
        match f(self.store.as_mut()?) {
            Ok(result) => Some(result),
            Err(error) => {
                log!("Achievements: {error}");
                None
            }
        }
    }
}

/// Accesses the database. `None` means that it failed.
pub fn with_store<R>(f: impl FnOnce(&mut Store) -> store::Result<R>) -> Option<R> {
    state().with_store(f)
}

/// Called when a game starts.
pub fn start(env: &mut crate::Environment) {
    let bundle = &env.bundle;
    let game = bundle.bundle_identifier().to_string();
    let version = bundle.short_version().to_string();
    let name = bundle.display_name().to_string();
    ASSISTED.store(env.options.a8_money, Ordering::Relaxed);

    let bundled = metadata::from_bundle(env);
    let language = env
        .options
        .preferred_languages
        .as_ref()
        .and_then(|languages| languages.first().cloned())
        .unwrap_or_else(|| "en".to_string());
    let mut state = state();
    state.context = Context {
        game: game.clone(),
        version,
        assisted: false,
    };
    state.last_score = None;
    let context = state.context.clone();
    let session = state.with_store(|store| {
        store.set_language(&language);
        if let Some((achievements, leaderboards)) = &bundled {
            store.define(&game, Provider::OpenFeint, achievements)?;
            store.define_leaderboards(&game, Provider::OpenFeint, leaderboards)?;
        }
        metadata::install(store, &game)?;
        let day = store::now() / (24 * 60 * 60);
        if store.meta("backup_day")?.as_deref() != Some(&day.to_string()) {
            match store.backup() {
                Ok(_) => store.set_meta("backup_day", &day.to_string())?,
                Err(error) => log!("Achievements: no backup: {error}"),
            }
        }
        store.begin_session(&context, &name)
    });
    let now = Instant::now();
    state.session = session.map(|uuid| Session {
        uuid,
        started: now,
        saved: now,
    });
    banner::configure(&mut state);
    drop(state);
    sync::start();
}

/// Called regularly while a game runs.
pub fn tick(env: &mut crate::Environment) {
    if banner::take_sound_request() {
        crate::frameworks::audio_toolbox::audio_services::play_achievement_sound(env);
    }
    save_play_time(SAVE_INTERVAL);
}

fn save_play_time(interval: Duration) {
    let mut state = state();
    let Some(session) = &mut state.session else {
        return;
    };
    if session.saved.elapsed() < interval {
        return;
    }
    session.saved = Instant::now();
    let (uuid, seconds) = (session.uuid.clone(), session.started.elapsed().as_secs());
    state.with_store(|store| store.update_session(&uuid, seconds));
}

/// Called when a game ends in an orderly way. After a crash, the next start
/// closes the session.
pub fn stop() {
    save_play_time(Duration::ZERO);
    let mut state = state();
    if state.session.take().is_some() {
        state.with_store(Store::close_sessions);
    }
    drop(state);
    sync::request();
}

/// Called when the player changes the game with a cheat. What is reported from
/// then on is marked, and can't be verified by a server.
pub fn note_cheat() {
    ASSISTED.store(true, Ordering::Relaxed);
}

fn current_context(state: &State) -> Context {
    Context {
        assisted: ASSISTED.load(Ordering::Relaxed),
        ..state.context.clone()
    }
}

/// The bundle identifier of the running game.
pub fn current_game() -> String {
    state().context.game.clone()
}

/// A game reported progress on an achievement.
pub fn report_progress(
    provider: Provider,
    id: &str,
    percent: f64,
    reported: Option<&Definition>,
) -> Option<Outcome> {
    let mut state = state();
    let context = current_context(&state);
    let outcome = state
        .with_store(|store| store.report_progress(&context, provider, id, percent, reported))?;
    drop(state);
    if let Outcome::Unlocked(achievement) = &outcome {
        log!(
            "Achievements: {:?} unlocked with {}.",
            id,
            provider.title()
        );
        banner::show_achievement(achievement);
    }
    if outcome != Outcome::Unchanged {
        sync::request();
    }
    Some(outcome)
}

/// A game submitted a score.
pub fn report_score(
    provider: Provider,
    leaderboard: &LeaderboardDefinition,
    value: Score,
    display: &str,
    score_context: i64,
) -> bool {
    let mut state = state();
    if let Some((last_provider, last_id, last_value, at)) = &state.last_score {
        if *last_provider == provider
            && *last_id == leaderboard.id
            && *last_value == value
            && at.elapsed() < SAME_REPORT
        {
            return true;
        }
    }
    state.last_score = Some((provider, leaderboard.id.clone(), value, Instant::now()));
    let context = current_context(&state);
    let stored = state.with_store(|store| {
        store.report_score(&context, provider, leaderboard, value, display, score_context)
    });
    drop(state);
    log!(
        "Achievements: score {value} for {:?} with {}.",
        leaderboard.id,
        provider.title()
    );
    sync::request();
    stored.is_some()
}

/// A game reset the player's achievements.
pub fn reset(provider: Provider) -> bool {
    let mut state = state();
    let context = current_context(&state);
    let done = state.with_store(|store| store.reset(&context, provider));
    drop(state);
    sync::request();
    done.is_some()
}

/// A game sent an event to an analytics service.
pub fn count_custom_event(name: &str) {
    let mut state = state();
    let game = state.context.game.clone();
    state.with_store(|store| store.count_custom_event(&game, name));
}
