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
//! - [dashboard] shows everything, in place of the services' own screens.
//! - [players] are the others, whom games can show on their own screens.
//! - [sync] exchanges data with a server, if the player has an account.
//!
//! Achievements are only unlocked by what a game reports. Nothing here
//! decides that a player has earned something.

pub mod banner;
mod canvas;
pub mod dashboard;
pub mod gameloft;
pub mod kiloo;
pub mod metadata;
mod password;
pub mod players;
pub mod sdk;
pub mod store;
pub mod sync;

use crate::environment::app_picker::localization::Language;
use crate::frameworks::game_kit::gk_leaderboard_view_controller;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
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
    /// What the files of the running game say about identifiers.
    titles: HashMap<String, Definition>,
}

struct Session {
    uuid: String,
    started: Instant,
    saved: Instant,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| {
    Mutex::new(State {
        store: None,
        failed: false,
        context: Context {
            game: String::new(),
            version: String::new(),
            assisted: false,
        },
        session: None,
        last_score: None,
        titles: HashMap::new(),
    })
});

/// `Context::game` of the state. It has its own lock, so that it can also be
/// asked for while the database is in use.
static GAME: Mutex<String> = Mutex::new(String::new());

/// Whether a cheat was used since the game was started.
static ASSISTED: AtomicBool = AtomicBool::new(false);

/// Whether the cheat engine was on since the game was started, used or not.
/// Scores don't get on leaderboards then.
static CHEAT_ENGINE: AtomicBool = AtomicBool::new(false);

fn state() -> std::sync::MutexGuard<'static, State> {
    // A panic elsewhere mustn't take the player's progress with it.
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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

static LANGUAGE: Mutex<Language> = Mutex::new(Language::English);
const UI_LANGUAGE: &str = "ui_language";

/// The language of HyperHLE itself.
fn language() -> Language {
    *LANGUAGE.lock().unwrap()
}

/// Remembers the launcher's language, for games that are started without it.
pub(crate) fn set_language(language: Language) {
    *LANGUAGE.lock().unwrap() = language;
    with_store(|store| store.set_meta(UI_LANGUAGE, language.code()));
}

/// Whether the screen has to be redrawn although the app doesn't do it.
pub fn is_drawing() -> bool {
    banner::is_active() || dashboard::is_active()
}

/// Reads what is kept in the database again.
fn settings_changed() {
    let mut state = state();
    let saved = state.with_store(|store| store.meta(UI_LANGUAGE)).flatten();
    if let Some(code) = saved {
        *LANGUAGE.lock().unwrap() = Language::from_code(&code);
    }
    banner::configure(&mut state);
}

fn set_server_option(env: &crate::Environment) {
    if let Some(address) = &env.options.achievement_server {
        if let Err(error) = sync::set_server_option(address) {
            log!("Achievements: --achievement-server= can't be used: {error}");
        }
    }
}

/// Called when the launcher starts, where the dashboard can be opened too.
pub fn start_launcher(env: &mut crate::Environment) {
    dashboard::reset();
    set_server_option(env);
    state().context = Context::default();
    GAME.lock().unwrap().clear();
    settings_changed();
    sync::start();
}

/// Called when a game starts. Applied gameplay hacks taint the whole launch,
/// including reports from legacy SDKs such as Fruit Ninja's OpenFeint.
pub fn start(env: &mut crate::Environment, gameplay_hack_installed: bool) {
    let bundle = &env.bundle;
    let game = bundle.bundle_identifier().to_string();
    let version = bundle.short_version().to_string();
    let name = match metadata::game_name(&game) {
        Some(name) => name.to_string(),
        None => bundle.display_name().to_string(),
    };
    let is_changed = env.options.game_speed != Default::default();
    // This remains set until the next game starts. Turning a picker option
    // off cannot relabel a result from the currently modified game.
    ASSISTED.store(gameplay_hack_installed || is_changed, Ordering::Relaxed);
    CHEAT_ENGINE.store(!env.options.trainer_disabled, Ordering::Relaxed);
    dashboard::reset();
    set_server_option(env);

    let bundled = metadata::from_bundle(env);
    let titles = metadata::titles_in_files(env);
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
    GAME.lock().unwrap().clone_from(&game);
    state.last_score = None;
    let context = state.context.clone();
    let session = state.with_store(|store| {
        store.set_language(&language);
        if let Some((achievements, leaderboards)) = &bundled {
            store.define(&game, Provider::OpenFeint, achievements)?;
            store.define_leaderboards(&game, Provider::OpenFeint, leaderboards)?;
        }
        metadata::install(store, &game)?;
        // What was reported before the titles were known.
        for known in store.achievements(&game, None)? {
            if let ("", Some(definition)) = (
                known.definition.title.as_str(),
                titles.get(&known.definition.id),
            ) {
                store.define(&game, known.provider, std::slice::from_ref(definition))?;
            }
        }
        let day = store::now() / (24 * 60 * 60);
        if store.meta("backup_day")?.as_deref() != Some(&day.to_string()) {
            match store.backup() {
                Ok(_) => store.set_meta("backup_day", &day.to_string())?,
                Err(error) => log!("Achievements: no backup: {error}"),
            }
        }
        store.begin_session(&context, &name)
    });
    state.titles = titles;
    let now = Instant::now();
    state.session = session.map(|uuid| Session {
        uuid,
        started: now,
        saved: now,
    });
    drop(state);
    settings_changed();
    sync::start();
}

/// Called regularly while a game runs.
pub fn tick(env: &mut crate::Environment) {
    if banner::take_sound_request() {
        crate::frameworks::audio_toolbox::audio_services::play_achievement_sound(env);
    }
    dashboard::tick(env);
    crate::frameworks::game_kit::callbacks::tick(env);
    for owner in dashboard::take_finished() {
        match owner {
            dashboard::Owner::ViewController(controller) => {
                gk_leaderboard_view_controller::dashboard_closed(env, controller);
            }
            owner => sdk::dashboard_closed(env, owner),
        }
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

/// Called when the cheat engine is switched on in a running game.
pub fn note_cheat_engine() {
    CHEAT_ENGINE.store(true, Ordering::Relaxed);
}

fn current_context(state: &State) -> Context {
    Context {
        assisted: ASSISTED.load(Ordering::Relaxed),
        ..state.context.clone()
    }
}

/// The bundle identifier of the running game.
pub fn current_game() -> String {
    GAME.lock().unwrap().clone()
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
    let found = state.titles.get(id).cloned();
    let reported = match reported {
        Some(reported) if !reported.title.is_empty() => Some(reported),
        reported => found.as_ref().or(reported),
    };
    let outcome = state
        .with_store(|store| store.report_progress(&context, provider, id, percent, reported))?;
    drop(state);
    if let Outcome::Unlocked(achievement) = &outcome {
        log!("Achievements: {:?} unlocked with {}.", id, provider.title());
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
    let mut context = current_context(&state);
    context.assisted |= CHEAT_ENGINE.load(Ordering::Relaxed);
    let stored = state.with_store(|store| {
        store.report_score(
            &context,
            provider,
            leaderboard,
            value,
            display,
            score_context,
        )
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
