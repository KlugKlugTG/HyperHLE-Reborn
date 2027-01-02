/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The local database of the achievement platform (SQLite).
//!
//! Everything a player earns is stored here first, so all of it works without
//! a network connection. `sync` later sends the rows of `events` that no
//! server has confirmed yet.

use rusqlite::types::{ToSql, ToSqlOutput, Value, ValueRef};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Result<T> = rusqlite::Result<T>;

/// The version of the tables, stored in SQLite's `user_version`. To change the
/// tables, append to this; entries that were released never change.
const MIGRATIONS: &[&str] = &["
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE profiles (
        id INTEGER PRIMARY KEY,
        uuid TEXT NOT NULL UNIQUE,
        name TEXT NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE games (
        game TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        version TEXT NOT NULL,
        first_played INTEGER NOT NULL,
        last_played INTEGER NOT NULL
    );
    CREATE TABLE sessions (
        uuid TEXT PRIMARY KEY,
        profile INTEGER NOT NULL REFERENCES profiles(id),
        game TEXT NOT NULL,
        version TEXT NOT NULL,
        started_at INTEGER NOT NULL,
        seconds INTEGER NOT NULL DEFAULT 0,
        closed INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX sessions_game ON sessions(profile, game);
    CREATE TABLE definitions (
        game TEXT NOT NULL,
        provider TEXT NOT NULL,
        achievement TEXT NOT NULL,
        title TEXT NOT NULL,
        locked_text TEXT NOT NULL DEFAULT '',
        unlocked_text TEXT NOT NULL DEFAULT '',
        points INTEGER NOT NULL DEFAULT 0,
        hidden INTEGER NOT NULL DEFAULT 0,
        category TEXT NOT NULL DEFAULT '',
        stages INTEGER NOT NULL DEFAULT 1,
        position INTEGER NOT NULL DEFAULT 0,
        first_version TEXT NOT NULL DEFAULT '',
        last_version TEXT NOT NULL DEFAULT '',
        localized TEXT NOT NULL DEFAULT '{}',
        source TEXT NOT NULL,
        PRIMARY KEY (game, provider, achievement)
    );
    CREATE TABLE leaderboards (
        game TEXT NOT NULL,
        provider TEXT NOT NULL,
        leaderboard TEXT NOT NULL,
        title TEXT NOT NULL,
        lowest_first INTEGER NOT NULL DEFAULT 0,
        position INTEGER NOT NULL DEFAULT 0,
        source TEXT NOT NULL,
        PRIMARY KEY (game, provider, leaderboard)
    );
    CREATE TABLE progress (
        profile INTEGER NOT NULL REFERENCES profiles(id),
        game TEXT NOT NULL,
        provider TEXT NOT NULL,
        achievement TEXT NOT NULL,
        percent REAL NOT NULL,
        unlocked_at INTEGER,
        updated_at INTEGER NOT NULL,
        version TEXT NOT NULL,
        assisted INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (profile, game, provider, achievement)
    );
    CREATE TABLE resets (
        profile INTEGER NOT NULL REFERENCES profiles(id),
        game TEXT NOT NULL,
        provider TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (profile, game, provider)
    );
    CREATE TABLE scores (
        uuid TEXT PRIMARY KEY,
        profile INTEGER NOT NULL REFERENCES profiles(id),
        game TEXT NOT NULL,
        provider TEXT NOT NULL,
        leaderboard TEXT NOT NULL,
        value NOT NULL,
        display TEXT NOT NULL DEFAULT '',
        context INTEGER NOT NULL DEFAULT 0,
        at INTEGER NOT NULL,
        assisted INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX scores_board
        ON scores(profile, game, provider, leaderboard, value);
    CREATE TABLE custom_events (
        profile INTEGER NOT NULL REFERENCES profiles(id),
        game TEXT NOT NULL,
        name TEXT NOT NULL,
        count INTEGER NOT NULL,
        last_at INTEGER NOT NULL,
        PRIMARY KEY (profile, game, name)
    );
    CREATE TABLE events (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        uuid TEXT NOT NULL UNIQUE,
        profile INTEGER NOT NULL REFERENCES profiles(id),
        kind TEXT NOT NULL,
        game TEXT NOT NULL,
        version TEXT NOT NULL,
        provider TEXT NOT NULL,
        subject TEXT NOT NULL,
        value,
        at INTEGER NOT NULL,
        assisted INTEGER NOT NULL,
        synced INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX events_pending ON events(synced, seq);
    CREATE INDEX events_game ON events(profile, game, seq);
"];

/// The service a game talks to. The names are stored and sent to servers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    GameCenter,
    OpenFeint,
    Crystal,
    Gree,
    Heyzap,
    GameloftLive,
}

impl Provider {
    pub const ALL: &'static [Provider] = &[
        Provider::GameCenter,
        Provider::OpenFeint,
        Provider::Crystal,
        Provider::Gree,
        Provider::Heyzap,
        Provider::GameloftLive,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Provider::GameCenter => "game_center",
            Provider::OpenFeint => "openfeint",
            Provider::Crystal => "crystal",
            Provider::Gree => "gree",
            Provider::Heyzap => "heyzap",
            Provider::GameloftLive => "gameloft_live",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Provider::GameCenter => "Game Center",
            Provider::OpenFeint => "OpenFeint",
            Provider::Crystal => "Crystal",
            Provider::Gree => "GREE",
            Provider::Heyzap => "Heyzap",
            Provider::GameloftLive => "Gameloft LIVE",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|p| p.key() == key)
    }
}

/// A score. Game Center and OpenFeint use 64-bit integers, which `f64` can't
/// always represent; Crystal uses `double`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Score {
    Int(i64),
    Real(f64),
}

impl ToSql for Score {
    fn to_sql(&self) -> Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::Owned(match *self {
            Score::Int(value) => Value::Integer(value),
            Score::Real(value) => Value::Real(value),
        }))
    }
}

impl Score {
    fn from_sql(value: ValueRef) -> Self {
        match value {
            ValueRef::Integer(value) => Score::Int(value),
            ValueRef::Real(value) => Score::Real(value),
            _ => Score::Int(0),
        }
    }

    pub fn as_i64(self) -> i64 {
        match self {
            Score::Int(value) => value,
            Score::Real(value) => value as i64,
        }
    }

    pub fn to_json(self) -> serde_json::Value {
        match self {
            Score::Int(value) => value.into(),
            Score::Real(value) => value.into(),
        }
    }
}

impl std::fmt::Display for Score {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Score::Int(value) => write!(f, "{value}"),
            Score::Real(value) => write!(f, "{value}"),
        }
    }
}

/// Where a definition is from. A better source is never overwritten by a worse
/// one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// Only what the game told the service when it reported progress.
    Reported,
    /// The metadata database of the community.
    Database,
    /// A file inside the game itself.
    Bundle,
}

impl Source {
    fn key(self) -> &'static str {
        match self {
            Source::Reported => "reported",
            Source::Database => "database",
            Source::Bundle => "bundle",
        }
    }
    fn from_key(key: &str) -> Self {
        match key {
            "bundle" => Source::Bundle,
            "database" => Source::Database,
            _ => Source::Reported,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub id: String,
    pub title: String,
    pub locked_text: String,
    pub unlocked_text: String,
    pub points: i64,
    pub hidden: bool,
    pub category: String,
    pub stages: i64,
    pub position: i64,
    pub first_version: String,
    pub last_version: String,
    /// A JSON object from language code to `title`, `locked_text` and
    /// `unlocked_text`.
    pub localized: String,
    pub source: Source,
}

impl Definition {
    pub fn new(id: &str, title: &str, source: Source) -> Self {
        Definition {
            id: id.to_string(),
            title: title.to_string(),
            locked_text: String::new(),
            unlocked_text: String::new(),
            points: 0,
            hidden: false,
            category: String::new(),
            stages: 1,
            position: 0,
            first_version: String::new(),
            last_version: String::new(),
            localized: "{}".to_string(),
            source,
        }
    }

    /// Replaces the texts by those for `language`, where there are any.
    pub fn localize(&mut self, language: &str) {
        let Ok(all) = serde_json::from_str::<serde_json::Value>(&self.localized) else {
            return;
        };
        let short = language.split(['-', '_']).next().unwrap_or(language);
        let Some(texts) = all.get(language).or_else(|| all.get(short)) else {
            return;
        };
        for (key, field) in [
            ("title", &mut self.title),
            ("locked_text", &mut self.locked_text),
            ("unlocked_text", &mut self.unlocked_text),
        ] {
            if let Some(text) = texts.get(key).and_then(|text| text.as_str()) {
                *field = text.to_string();
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LeaderboardDefinition {
    pub id: String,
    pub title: String,
    pub lowest_first: bool,
    pub position: i64,
    pub source: Source,
}

/// An achievement as it is shown: its definition and the progress on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Achievement {
    pub provider: Provider,
    pub definition: Definition,
    pub percent: f64,
    pub unlocked_at: Option<i64>,
    /// When progress was last made, if there was any.
    pub updated_at: Option<i64>,
    pub assisted: bool,
}

impl Achievement {
    pub fn is_unlocked(&self) -> bool {
        self.unlocked_at.is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScoreEntry {
    pub value: Score,
    pub display: String,
    pub context: i64,
    pub at: i64,
    pub assisted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: i64,
    /// Never changes, also not when the profile is linked to an account.
    pub uuid: String,
    pub name: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameSummary {
    pub game: String,
    pub name: String,
    pub version: String,
    pub first_played: i64,
    pub last_played: i64,
    pub launches: i64,
    pub seconds: i64,
    pub unlocked: i64,
    pub achievements: i64,
    pub points: i64,
    pub total_points: i64,
    pub leaderboards: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub uuid: String,
    pub kind: String,
    pub game: String,
    pub version: String,
    pub provider: String,
    pub subject: String,
    pub value: Option<Score>,
    pub at: i64,
    pub assisted: bool,
}

/// What became of a progress report.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Nothing new: the same or a lower percentage was known already.
    Unchanged,
    Progressed(Achievement),
    /// The report unlocked the achievement. This happens once.
    Unlocked(Achievement),
}

/// The circumstances of a report, the same for all reports of a session.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub game: String,
    pub version: String,
    /// A cheat was used in this session.
    pub assisted: bool,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

/// A random (version 4) UUID.
pub fn new_uuid() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("no random numbers");
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

pub struct Store {
    db: Connection,
    path: Option<PathBuf>,
    profile: i64,
    language: String,
}

impl Store {
    /// Opens the database at `path`, and creates it if there is none. A
    /// damaged file is set aside, and the last backup is used instead of it.
    pub fn open(path: &Path) -> std::result::Result<Self, String> {
        match Self::open_file(path) {
            Ok(store) => Ok(store),
            Err(error) if is_damage(&error) => {
                let aside = path.with_extension(format!("damaged-{}", now()));
                std::fs::rename(path, &aside).map_err(|e| e.to_string())?;
                for suffix in ["-wal", "-shm"] {
                    let _ = std::fs::remove_file(with_suffix(path, suffix));
                }
                log!(
                    "Achievements: {} is damaged ({error}), it's now {}.",
                    path.display(),
                    aside.display()
                );
                let backup = backup_path(path);
                if backup.exists() && Self::open_file(&backup).is_ok() {
                    std::fs::copy(&backup, path).map_err(|e| e.to_string())?;
                    log!("Achievements: restored from {}.", backup.display());
                }
                Self::open_file(path).map_err(|e| e.to_string())
            }
            Err(error) => Err(error.to_string()),
        }
    }

    #[cfg(test)]
    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?, None)
    }

    fn open_file(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_millis(500))?;
        // Doesn't wait for the disk with every write, and can't be damaged by
        // a crash of the emulator. https://www.sqlite.org/wal.html
        db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        db.execute_batch("PRAGMA synchronous = NORMAL")?;
        let check: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        if check != "ok" {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                Some(check),
            ));
        }
        Self::prepare(db, Some(path.to_path_buf()))
    }

    fn prepare(mut db: Connection, path: Option<PathBuf>) -> Result<Self> {
        db.execute_batch("PRAGMA foreign_keys = ON")?;
        let version: usize = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > MIGRATIONS.len() {
            // Written by a newer HyperHLE. Don't touch it.
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_READONLY),
                Some("the database is from a newer version".to_string()),
            ));
        }
        for (index, migration) in MIGRATIONS.iter().enumerate().skip(version) {
            let transaction = db.transaction()?;
            transaction.execute_batch(migration)?;
            transaction.pragma_update(None, "user_version", index + 1)?;
            transaction.commit()?;
        }
        let mut store = Store {
            db,
            path,
            profile: 0,
            language: "en".to_string(),
        };
        let active = store
            .meta("active_profile")?
            .and_then(|id| id.parse::<i64>().ok());
        let known = |store: &Store, id: i64| {
            store
                .db
                .query_row("SELECT id FROM profiles WHERE id = ?1", [id], |row| {
                    row.get::<_, i64>(0)
                })
                .optional()
        };
        store.profile = match active.map(|id| known(&store, id)).transpose()?.flatten() {
            Some(id) => id,
            None => {
                let first = store
                    .db
                    .query_row("SELECT min(id) FROM profiles", [], |row| {
                        row.get::<_, Option<i64>>(0)
                    })?;
                let id = match first {
                    Some(id) => id,
                    None => store.create_profile("Player")?,
                };
                store.set_meta("active_profile", &id.to_string())?;
                id
            }
        };
        Ok(store)
    }

    pub fn set_language(&mut self, language: &str) {
        self.language = language.to_string();
    }

    // Settings

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        self.db
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO meta VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn remove_meta(&self, key: &str) -> Result<()> {
        self.db.execute("DELETE FROM meta WHERE key = ?1", [key])?;
        Ok(())
    }

    // Profiles

    pub fn create_profile(&self, name: &str) -> Result<i64> {
        self.db.execute(
            "INSERT INTO profiles (uuid, name, created_at) VALUES (?1, ?2, ?3)",
            params![new_uuid(), name, now()],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn profiles(&self) -> Result<Vec<Profile>> {
        let mut statement = self
            .db
            .prepare("SELECT id, uuid, name, created_at FROM profiles ORDER BY id")?;
        let rows = statement.query_map([], |row| {
            Ok(Profile {
                id: row.get(0)?,
                uuid: row.get(1)?,
                name: row.get(2)?,
                created_at: row.get(3)?,
            })
        })?;
        rows.collect()
    }

    pub fn profile(&self) -> Result<Profile> {
        self.profiles()?
            .into_iter()
            .find(|profile| profile.id == self.profile)
            .ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    pub fn select_profile(&mut self, id: i64) -> Result<()> {
        self.db
            .query_row("SELECT id FROM profiles WHERE id = ?1", [id], |_| Ok(()))?;
        self.set_meta("active_profile", &id.to_string())?;
        self.profile = id;
        Ok(())
    }

    pub fn rename_profile(&self, name: &str) -> Result<()> {
        self.db.execute(
            "UPDATE profiles SET name = ?1 WHERE id = ?2",
            params![name, self.profile],
        )?;
        Ok(())
    }

    // Definitions

    /// Adds definitions, or replaces those from a source that isn't better.
    pub fn define(
        &mut self,
        game: &str,
        provider: Provider,
        definitions: &[Definition],
    ) -> Result<()> {
        let transaction = self.db.transaction()?;
        for definition in definitions {
            define_one(&transaction, game, provider, definition)?;
        }
        transaction.commit()
    }

    pub fn define_leaderboards(
        &mut self,
        game: &str,
        provider: Provider,
        definitions: &[LeaderboardDefinition],
    ) -> Result<()> {
        let transaction = self.db.transaction()?;
        for definition in definitions {
            define_leaderboard(&transaction, game, provider, definition)?;
        }
        transaction.commit()
    }

    // Reports

    /// Records what a game reported about an achievement. Only the game calls
    /// this, by using its achievement service.
    ///
    /// Progress never goes down. "If the [percentage] is lower than a
    /// previously reported value, the reported value is ignored."
    /// <https://developer.apple.com/library/archive/documentation/NetworkingInternet/Conceptual/GameKit_Guide/Achievements/Achievements.html>
    pub fn report_progress(
        &mut self,
        context: &Context,
        provider: Provider,
        id: &str,
        percent: f64,
        reported: Option<&Definition>,
    ) -> Result<Outcome> {
        if id.is_empty() || !percent.is_finite() {
            return Ok(Outcome::Unchanged);
        }
        let percent = percent.clamp(0.0, 100.0);
        let at = now();
        let key = params![self.profile, context.game, provider.key(), id];
        let known: Option<(f64, Option<i64>)> = self
            .db
            .query_row(
                "SELECT percent, unlocked_at FROM progress
                 WHERE profile = ?1 AND game = ?2 AND provider = ?3 AND achievement = ?4",
                key,
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let transaction = self.db.transaction()?;
        let definition = match reported {
            Some(reported) => reported.clone(),
            None => Definition::new(id, "", Source::Reported),
        };
        define_one(&transaction, &context.game, provider, &definition)?;
        let old_percent = known.map_or(0.0, |(percent, _)| percent);
        if percent <= old_percent {
            transaction.commit()?;
            return Ok(Outcome::Unchanged);
        }
        let unlocks = percent >= 100.0 && known.and_then(|(_, at)| at).is_none();
        let unlocked_at = unlocks.then_some(at);
        transaction.execute(
            "INSERT INTO progress VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT DO UPDATE SET
                percent = excluded.percent,
                unlocked_at = coalesce(unlocked_at, excluded.unlocked_at),
                updated_at = excluded.updated_at,
                version = excluded.version,
                assisted = max(assisted, excluded.assisted)",
            params![
                self.profile,
                context.game,
                provider.key(),
                id,
                percent,
                unlocked_at,
                at,
                context.version,
                context.assisted
            ],
        )?;
        add_event(
            &transaction,
            self.profile,
            context,
            &new_uuid(),
            "progress",
            provider.key(),
            id,
            Some(Score::Real(percent)),
            at,
        )?;
        transaction.commit()?;
        let achievement = self
            .achievements(&context.game, Some(provider))?
            .into_iter()
            .find(|achievement| achievement.definition.id == id)
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        Ok(if unlocks {
            Outcome::Unlocked(achievement)
        } else {
            Outcome::Progressed(achievement)
        })
    }

    /// Forgets the progress on all achievements of a game with one service,
    /// because the game or the player asked for it.
    pub fn reset(&mut self, context: &Context, provider: Provider) -> Result<()> {
        let at = now();
        let transaction = self.db.transaction()?;
        let key = params![self.profile, context.game, provider.key()];
        transaction.execute(
            "DELETE FROM progress WHERE profile = ?1 AND game = ?2 AND provider = ?3",
            key,
        )?;
        note_reset(
            &transaction,
            self.profile,
            &context.game,
            provider.key(),
            at,
        )?;
        add_event(
            &transaction,
            self.profile,
            context,
            &new_uuid(),
            "reset",
            provider.key(),
            "",
            None,
            at,
        )?;
        transaction.commit()
    }

    pub fn report_score(
        &mut self,
        context: &Context,
        provider: Provider,
        leaderboard: &LeaderboardDefinition,
        value: Score,
        display: &str,
        score_context: i64,
    ) -> Result<()> {
        if leaderboard.id.is_empty() || matches!(value, Score::Real(value) if !value.is_finite()) {
            return Ok(());
        }
        // Games report a saved record again. It doesn't become an honest one
        // because the cheats are off by then.
        let best = self.scores(&context.game, provider, &leaderboard.id, 0, 1)?;
        let is_old_cheat = best
            .first()
            .is_some_and(|best| best.assisted && best.value == value);
        let context = &Context {
            assisted: context.assisted || is_old_cheat,
            ..context.clone()
        };
        let at = now();
        let uuid = new_uuid();
        let transaction = self.db.transaction()?;
        define_leaderboard(&transaction, &context.game, provider, leaderboard)?;
        transaction.execute(
            "INSERT INTO scores VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                uuid,
                self.profile,
                context.game,
                provider.key(),
                leaderboard.id,
                value,
                display,
                score_context,
                at,
                context.assisted
            ],
        )?;
        add_event(
            &transaction,
            self.profile,
            context,
            &uuid,
            "score",
            provider.key(),
            &leaderboard.id,
            Some(value),
            at,
        )?;
        transaction.commit()
    }

    /// Counts an event that a game sent to an analytics service. This is for
    /// the player's own statistics and is never sent anywhere.
    pub fn count_custom_event(&self, game: &str, name: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO custom_events VALUES (?1, ?2, ?3, 1, ?4)
             ON CONFLICT DO UPDATE SET count = count + 1, last_at = excluded.last_at",
            params![self.profile, game, name, now()],
        )?;
        Ok(())
    }

    // Sessions and play time

    /// Begins a session, after closing those that a crash left open.
    pub fn begin_session(&mut self, context: &Context, name: &str) -> Result<String> {
        self.close_sessions()?;
        let (uuid, at) = (new_uuid(), now());
        let transaction = self.db.transaction()?;
        transaction.execute(
            "INSERT INTO games VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(game) DO UPDATE SET name = excluded.name,
                version = excluded.version, last_played = excluded.last_played",
            params![context.game, name, context.version, at],
        )?;
        transaction.execute(
            "INSERT INTO sessions (uuid, profile, game, version, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![uuid, self.profile, context.game, context.version, at],
        )?;
        transaction.commit()?;
        Ok(uuid)
    }

    pub fn update_session(&self, uuid: &str, seconds: u64) -> Result<()> {
        self.db.execute(
            "UPDATE sessions SET seconds = ?2 WHERE uuid = ?1",
            params![uuid, seconds as i64],
        )?;
        self.db.execute(
            "UPDATE games SET last_played = ?2
             WHERE game = (SELECT game FROM sessions WHERE uuid = ?1)",
            params![uuid, now()],
        )?;
        Ok(())
    }

    /// Closes all sessions. Their play time can be sent from now on.
    pub fn close_sessions(&mut self) -> Result<()> {
        let transaction = self.db.transaction()?;
        transaction.execute(
            "INSERT INTO events (uuid, profile, kind, game, version, provider,
                                 subject, value, at, assisted)
             SELECT uuid, profile, 'session', game, version, '', '', seconds, started_at, 0
             FROM sessions WHERE closed = 0",
            [],
        )?;
        transaction.execute("UPDATE sessions SET closed = 1 WHERE closed = 0", [])?;
        transaction.commit()
    }

    // Queries

    /// The achievements of a game, for the active profile: the ones that are
    /// defined, in the order of their definitions.
    pub fn achievements(&self, game: &str, provider: Option<Provider>) -> Result<Vec<Achievement>> {
        let mut statement = self.db.prepare_cached(
            "SELECT d.provider, d.achievement, d.title, d.locked_text, d.unlocked_text,
                    d.points, d.hidden, d.category, d.stages, d.position,
                    d.first_version, d.last_version, d.localized, d.source,
                    p.percent, p.unlocked_at, p.updated_at, p.assisted
             FROM definitions d LEFT JOIN progress p
               ON p.profile = ?1 AND p.game = d.game AND p.provider = d.provider
              AND p.achievement = d.achievement
             WHERE d.game = ?2 AND (?3 IS NULL OR d.provider = ?3)
             ORDER BY d.provider, d.position, d.rowid",
        )?;
        let rows = statement.query_map(
            params![self.profile, game, provider.map(Provider::key)],
            |row| {
                let source: String = row.get(13)?;
                let mut definition = Definition {
                    id: row.get(1)?,
                    title: row.get(2)?,
                    locked_text: row.get(3)?,
                    unlocked_text: row.get(4)?,
                    points: row.get(5)?,
                    hidden: row.get(6)?,
                    category: row.get(7)?,
                    stages: row.get(8)?,
                    position: row.get(9)?,
                    first_version: row.get(10)?,
                    last_version: row.get(11)?,
                    localized: row.get(12)?,
                    source: Source::from_key(&source),
                };
                definition.localize(&self.language);
                let provider: String = row.get(0)?;
                Ok(Provider::from_key(&provider).map(|provider| Achievement {
                    provider,
                    definition,
                    percent: row.get(14).unwrap_or(0.0),
                    unlocked_at: row.get(15).unwrap_or(None),
                    updated_at: row.get(16).unwrap_or(None),
                    assisted: row.get(17).unwrap_or(false),
                }))
            },
        )?;
        rows.filter_map(Result::transpose).collect()
    }

    pub fn leaderboards(
        &self,
        game: &str,
        provider: Option<Provider>,
    ) -> Result<Vec<(Provider, LeaderboardDefinition)>> {
        let mut statement = self.db.prepare_cached(
            "SELECT provider, leaderboard, title, lowest_first, position, source
             FROM leaderboards WHERE game = ?1 AND (?2 IS NULL OR provider = ?2)
             ORDER BY provider, position, rowid",
        )?;
        let rows = statement.query_map(params![game, provider.map(Provider::key)], |row| {
            let (provider, source): (String, String) = (row.get(0)?, row.get(5)?);
            let definition = LeaderboardDefinition {
                id: row.get(1)?,
                title: row.get(2)?,
                lowest_first: row.get(3)?,
                position: row.get(4)?,
                source: Source::from_key(&source),
            };
            Ok(Provider::from_key(&provider).map(|provider| (provider, definition)))
        })?;
        rows.filter_map(Result::transpose).collect()
    }

    /// The player's scores on a leaderboard since a time, best first.
    pub fn scores(
        &self,
        game: &str,
        provider: Provider,
        leaderboard: &str,
        since: i64,
        limit: u32,
    ) -> Result<Vec<ScoreEntry>> {
        let lowest_first: bool = self
            .db
            .query_row(
                "SELECT lowest_first FROM leaderboards
                 WHERE game = ?1 AND provider = ?2 AND leaderboard = ?3",
                params![game, provider.key(), leaderboard],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false);
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT value, display, context, at, assisted FROM scores
             WHERE profile = ?1 AND game = ?2 AND provider = ?3 AND leaderboard = ?4
               AND at >= ?5
             ORDER BY value {}, at LIMIT ?6",
            if lowest_first { "ASC" } else { "DESC" }
        ))?;
        let rows = statement.query_map(
            params![
                self.profile,
                game,
                provider.key(),
                leaderboard,
                since,
                limit
            ],
            |row| {
                Ok(ScoreEntry {
                    value: Score::from_sql(row.get_ref(0)?),
                    display: row.get(1)?,
                    context: row.get(2)?,
                    at: row.get(3)?,
                    assisted: row.get(4)?,
                })
            },
        )?;
        rows.collect()
    }

    /// All games that were played, the latest first.
    pub fn games(&self) -> Result<Vec<GameSummary>> {
        let mut statement = self.db.prepare_cached(
            "SELECT g.game, g.name, g.version, g.first_played, g.last_played,
                (SELECT count(*) FROM sessions s WHERE s.profile = ?1 AND s.game = g.game),
                (SELECT coalesce(sum(seconds), 0) FROM sessions s
                  WHERE s.profile = ?1 AND s.game = g.game),
                (SELECT count(*) FROM progress p WHERE p.profile = ?1 AND p.game = g.game
                  AND p.unlocked_at IS NOT NULL),
                (SELECT count(*) FROM definitions d WHERE d.game = g.game),
                (SELECT coalesce(sum(d.points), 0) FROM definitions d JOIN progress p
                   ON p.profile = ?1 AND p.game = d.game AND p.provider = d.provider
                  AND p.achievement = d.achievement
                  WHERE d.game = g.game AND p.unlocked_at IS NOT NULL),
                (SELECT coalesce(sum(points), 0) FROM definitions d WHERE d.game = g.game),
                (SELECT count(*) FROM leaderboards l WHERE l.game = g.game)
             FROM games g ORDER BY g.last_played DESC, g.rowid DESC",
        )?;
        let rows = statement.query_map([self.profile], |row| {
            let game: String = row.get(0)?;
            // Other devices only tell the identifier.
            let name = match super::metadata::game_name(&game) {
                Some(name) => name.to_string(),
                None => row.get(1)?,
            };
            Ok(GameSummary {
                game,
                name,
                version: row.get(2)?,
                first_played: row.get(3)?,
                last_played: row.get(4)?,
                launches: row.get(5)?,
                seconds: row.get(6)?,
                unlocked: row.get(7)?,
                achievements: row.get(8)?,
                points: row.get(9)?,
                total_points: row.get(10)?,
                leaderboards: row.get(11)?,
            })
        })?;
        rows.collect()
    }

    /// What happened, the latest first.
    pub fn history(&self, game: Option<&str>, limit: u32) -> Result<Vec<Event>> {
        self.query_events(
            "WHERE profile = ?1 AND (?2 IS NULL OR game = ?2) ORDER BY seq DESC LIMIT ?3",
            params![self.profile, game, limit],
        )
    }

    fn query_events(&self, filter: &str, params: &[&dyn ToSql]) -> Result<Vec<Event>> {
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT uuid, kind, game, version, provider, subject, value, at, assisted
             FROM events {filter}"
        ))?;
        let rows = statement.query_map(params, |row| {
            Ok(Event {
                uuid: row.get(0)?,
                kind: row.get(1)?,
                game: row.get(2)?,
                version: row.get(3)?,
                provider: row.get(4)?,
                subject: row.get(5)?,
                value: match row.get_ref(6)? {
                    ValueRef::Null => None,
                    value => Some(Score::from_sql(value)),
                },
                at: row.get(7)?,
                assisted: row.get(8)?,
            })
        })?;
        rows.collect()
    }

    // Synchronization

    /// The oldest events that no server has confirmed.
    pub fn pending_events(&self, limit: u32) -> Result<Vec<Event>> {
        self.query_events(
            "WHERE profile = ?1 AND synced = 0 ORDER BY seq LIMIT ?2",
            params![self.profile, limit],
        )
    }

    pub fn pending_count(&self) -> Result<i64> {
        self.db.query_row(
            "SELECT count(*) FROM events WHERE profile = ?1 AND synced = 0",
            [self.profile],
            |row| row.get(0),
        )
    }

    pub fn confirm_events(&mut self, uuids: &[String]) -> Result<()> {
        let transaction = self.db.transaction()?;
        for uuid in uuids {
            transaction.execute("UPDATE events SET synced = 1 WHERE uuid = ?1", [uuid])?;
        }
        transaction.commit()
    }

    /// Sends everything again, e.g. to another server. Servers know events by
    /// their UUID, so nothing counts twice.
    pub fn forget_confirmations(&self) -> Result<()> {
        self.db.execute(
            "UPDATE events SET synced = 0 WHERE profile = ?1",
            [self.profile],
        )?;
        Ok(())
    }

    /// Merges an event of the same player from another device. The highest
    /// percentage and the earliest unlock win, except over a later reset. The
    /// result doesn't depend on the order of the events.
    pub fn merge_event(&mut self, event: &Event) -> Result<()> {
        let transaction = self.db.transaction()?;
        let context = Context {
            game: event.game.clone(),
            version: event.version.clone(),
            assisted: event.assisted,
        };
        let known: Option<i64> = transaction
            .query_row(
                "SELECT seq FROM events WHERE uuid = ?1",
                [&event.uuid],
                |row| row.get(0),
            )
            .optional()?;
        if known.is_some() {
            transaction.execute(
                "UPDATE events SET synced = 1 WHERE uuid = ?1",
                [&event.uuid],
            )?;
            return transaction.commit();
        }
        match (event.kind.as_str(), event.value) {
            ("progress", Some(value)) => {
                let percent = match value {
                    Score::Int(value) => value as f64,
                    Score::Real(value) => value,
                };
                if percent.is_nan() {
                    return Ok(());
                }
                let percent = percent.clamp(0.0, 100.0);
                let reset_at: Option<i64> = transaction
                    .query_row(
                        "SELECT at FROM resets
                         WHERE profile = ?1 AND game = ?2 AND provider = ?3",
                        params![self.profile, event.game, event.provider],
                        |row| row.get(0),
                    )
                    .optional()?;
                if reset_at.is_none_or(|reset_at| event.at > reset_at) {
                    if let Some(provider) = Provider::from_key(&event.provider) {
                        let unknown = Definition::new(&event.subject, "", Source::Reported);
                        define_one(&transaction, &event.game, provider, &unknown)?;
                    }
                    transaction.execute(
                        "INSERT INTO progress VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                         ON CONFLICT DO UPDATE SET
                            percent = max(percent, excluded.percent),
                            unlocked_at = CASE
                                WHEN unlocked_at IS NULL THEN excluded.unlocked_at
                                WHEN excluded.unlocked_at IS NULL THEN unlocked_at
                                ELSE min(unlocked_at, excluded.unlocked_at) END,
                            updated_at = max(updated_at, excluded.updated_at),
                            assisted = max(assisted, excluded.assisted)",
                        params![
                            self.profile,
                            event.game,
                            event.provider,
                            event.subject,
                            percent,
                            (percent >= 100.0).then_some(event.at),
                            event.at,
                            event.version,
                            event.assisted
                        ],
                    )?;
                }
            }
            ("reset", _) => {
                note_reset(
                    &transaction,
                    self.profile,
                    &event.game,
                    &event.provider,
                    event.at,
                )?;
                // What was earned later may have arrived earlier, and is mixed
                // with what the reset removes. The history has both.
                transaction.execute(
                    "DELETE FROM progress WHERE profile = ?1 AND game = ?2
                     AND provider = ?3",
                    params![self.profile, event.game, event.provider],
                )?;
                transaction.execute(
                    "INSERT INTO progress
                     SELECT profile, game, provider, subject,
                            max(min(max(value, 0.0), 100.0)),
                            min(CASE WHEN value >= 100 THEN at END),
                            max(at), version, max(assisted)
                     FROM events
                     WHERE kind = 'progress' AND value IS NOT NULL
                       AND profile = ?1 AND game = ?2 AND provider = ?3
                       AND at > (SELECT at FROM resets WHERE profile = ?1
                                 AND game = ?2 AND provider = ?3)
                     GROUP BY subject",
                    params![self.profile, event.game, event.provider],
                )?;
            }
            ("score", Some(value)) => {
                if let Some(provider) = Provider::from_key(&event.provider) {
                    let board = LeaderboardDefinition {
                        id: event.subject.clone(),
                        title: String::new(),
                        lowest_first: false,
                        position: 0,
                        source: Source::Reported,
                    };
                    define_leaderboard(&transaction, &event.game, provider, &board)?;
                }
                transaction.execute(
                    "INSERT OR IGNORE INTO scores VALUES
                        (?1, ?2, ?3, ?4, ?5, ?6, '', 0, ?7, ?8)",
                    params![
                        event.uuid,
                        self.profile,
                        event.game,
                        event.provider,
                        event.subject,
                        value,
                        event.at,
                        event.assisted
                    ],
                )?;
            }
            ("session", Some(value)) => {
                transaction.execute(
                    "INSERT INTO games VALUES (?1, ?1, ?2, ?3, ?3)
                     ON CONFLICT(game) DO UPDATE SET
                        first_played = min(first_played, excluded.first_played),
                        last_played = max(last_played, excluded.last_played)",
                    params![event.game, event.version, event.at],
                )?;
                transaction.execute(
                    "INSERT OR IGNORE INTO sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)",
                    params![
                        event.uuid,
                        self.profile,
                        event.game,
                        event.version,
                        event.at,
                        value
                    ],
                )?;
            }
            _ => {
                // From a newer version. It stays on the server.
                return Ok(());
            }
        }
        add_event(
            &transaction,
            self.profile,
            &context,
            &event.uuid,
            &event.kind,
            &event.provider,
            &event.subject,
            event.value,
            event.at,
        )?;
        transaction.execute(
            "UPDATE events SET synced = 1 WHERE uuid = ?1",
            [&event.uuid],
        )?;
        transaction.commit()
    }

    // Backups

    /// Writes a consistent copy of the database, also while it's in use.
    pub fn backup_to(&self, target: &Path) -> std::result::Result<(), String> {
        let temporary = with_suffix(target, ".new");
        let _ = std::fs::remove_file(&temporary);
        self.db
            .execute("VACUUM INTO ?1", [temporary.to_string_lossy()])
            .map_err(|e| e.to_string())?;
        std::fs::rename(&temporary, target).map_err(|e| e.to_string())
    }

    /// The automatic backup, for [Self::open] to fall back to.
    pub fn backup(&self) -> std::result::Result<Option<PathBuf>, String> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        let target = backup_path(path);
        self.backup_to(&target)?;
        Ok(Some(target))
    }

    /// Replaces everything by the content of a backup.
    pub fn restore(&mut self, backup: &Path) -> std::result::Result<(), String> {
        // Checks that it's a sound database before anything is replaced.
        let copy = with_suffix(backup, ".restoring");
        std::fs::copy(backup, &copy).map_err(|e| e.to_string())?;
        let checked = Self::open_file(&copy)
            .and_then(|store| {
                // Move everything into the file itself.
                store
                    .db
                    .query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))
            })
            .map_err(|e| e.to_string());
        let result = checked.and_then(|()| {
            self.db
                .restore(
                    rusqlite::DatabaseName::Main,
                    &copy,
                    None::<fn(rusqlite::backup::Progress)>,
                )
                .map_err(|e| e.to_string())
        });
        let _ = std::fs::remove_file(&copy);
        result?;
        let active = self.meta("active_profile").map_err(|e| e.to_string())?;
        if let Some(id) = active.and_then(|id| id.parse().ok()) {
            self.profile = id;
        }
        Ok(())
    }
}

fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

/// Where the player's data from the server is saved.
pub fn export_path(path: &Path) -> PathBuf {
    with_suffix(path, ".export.json")
}
pub fn backup_path(path: &Path) -> PathBuf {
    with_suffix(path, ".backup")
}

fn note_reset(db: &Connection, profile: i64, game: &str, provider: &str, at: i64) -> Result<()> {
    db.execute(
        "INSERT INTO resets VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT DO UPDATE SET at = max(at, excluded.at)",
        params![profile, game, provider, at],
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn add_event(
    db: &Connection,
    profile: i64,
    context: &Context,
    uuid: &str,
    kind: &str,
    provider: &str,
    subject: &str,
    value: Option<Score>,
    at: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO events (uuid, profile, kind, game, version, provider,
                             subject, value, at, assisted)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            uuid,
            profile,
            kind,
            context.game,
            context.version,
            provider,
            subject,
            value,
            at,
            context.assisted
        ],
    )?;
    Ok(())
}

fn define_one(
    db: &Connection,
    game: &str,
    provider: Provider,
    definition: &Definition,
) -> Result<()> {
    let known: Option<(String, String)> = db
        .query_row(
            "SELECT source, title FROM definitions
             WHERE game = ?1 AND provider = ?2 AND achievement = ?3",
            params![game, provider.key(), definition.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((source, title)) = known {
        let source = Source::from_key(&source);
        if source > definition.source || (definition.title.is_empty() && !title.is_empty()) {
            return Ok(());
        }
    }
    db.execute(
        "INSERT INTO definitions VALUES
            (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT DO UPDATE SET title = excluded.title,
            locked_text = excluded.locked_text, unlocked_text = excluded.unlocked_text,
            points = excluded.points, hidden = excluded.hidden,
            category = excluded.category, stages = excluded.stages,
            position = excluded.position, first_version = excluded.first_version,
            last_version = excluded.last_version, localized = excluded.localized,
            source = excluded.source",
        params![
            game,
            provider.key(),
            definition.id,
            definition.title,
            definition.locked_text,
            definition.unlocked_text,
            definition.points,
            definition.hidden,
            definition.category,
            definition.stages,
            definition.position,
            definition.first_version,
            definition.last_version,
            definition.localized,
            definition.source.key()
        ],
    )?;
    Ok(())
}

fn define_leaderboard(
    db: &Connection,
    game: &str,
    provider: Provider,
    definition: &LeaderboardDefinition,
) -> Result<()> {
    db.execute(
        "INSERT INTO leaderboards VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT DO UPDATE SET title = excluded.title,
            lowest_first = excluded.lowest_first, position = excluded.position,
            source = excluded.source
         WHERE CASE source WHEN 'bundle' THEN 2 WHEN 'database' THEN 1 ELSE 0 END <= ?8
           AND (excluded.title != '' OR title = '')",
        params![
            game,
            provider.key(),
            definition.id,
            definition.title,
            definition.lowest_first,
            definition.position,
            definition.source.key(),
            definition.source as i64
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> Context {
        Context {
            game: "com.example.game".to_string(),
            version: "1.0".to_string(),
            assisted: false,
        }
    }

    fn board(id: &str, lowest_first: bool) -> LeaderboardDefinition {
        LeaderboardDefinition {
            id: id.to_string(),
            title: String::new(),
            lowest_first,
            position: 0,
            source: Source::Reported,
        }
    }

    fn progress_event(percent: f64, at: i64) -> Event {
        Event {
            uuid: new_uuid(),
            kind: "progress".to_string(),
            game: context().game,
            version: "1.0".to_string(),
            provider: "openfeint".to_string(),
            subject: "7".to_string(),
            value: Some(Score::Real(percent)),
            at,
            assisted: false,
        }
    }

    #[test]
    fn progress_only_goes_up_and_unlocks_once() {
        let mut store = Store::in_memory().unwrap();
        let mut report = |percent| {
            store
                .report_progress(&context(), Provider::GameCenter, "a", percent, None)
                .unwrap()
        };
        assert!(matches!(report(40.0), Outcome::Progressed(a) if a.percent == 40.0));
        assert_eq!(report(40.0), Outcome::Unchanged);
        assert_eq!(report(10.0), Outcome::Unchanged);
        assert_eq!(report(f64::NAN), Outcome::Unchanged);
        assert!(matches!(report(250.0), Outcome::Unlocked(a)
            if a.percent == 100.0 && a.is_unlocked()));
        assert_eq!(report(100.0), Outcome::Unchanged);
        assert_eq!(store.history(None, 10).unwrap().len(), 2);
    }

    #[test]
    fn a_reset_allows_to_earn_an_achievement_again() {
        let mut store = Store::in_memory().unwrap();
        let provider = Provider::GameCenter;
        store
            .report_progress(&context(), provider, "a", 100.0, None)
            .unwrap();
        store
            .report_progress(&context(), Provider::Crystal, "a", 100.0, None)
            .unwrap();
        store.reset(&context(), provider).unwrap();
        let all = store.achievements(&context().game, None).unwrap();
        // Services don't affect each other.
        let unlocked: Vec<_> = all.iter().filter(|a| a.is_unlocked()).collect();
        assert_eq!(unlocked.len(), 1);
        assert_eq!(unlocked[0].provider, Provider::Crystal);
        let again = store.report_progress(&context(), provider, "a", 100.0, None);
        assert!(matches!(again.unwrap(), Outcome::Unlocked(_)));
    }

    #[test]
    fn a_better_source_of_a_definition_wins() {
        let mut store = Store::in_memory().unwrap();
        let game = context().game;
        let provider = Provider::OpenFeint;
        let mut original = Definition::new("7", "Original", Source::Bundle);
        original.points = 25;
        original.hidden = true;
        original.localized = r#"{"de": {"title": "Deutsch"}}"#.to_string();
        store.define(&game, provider, &[original]).unwrap();
        let other = Definition::new("7", "Guess", Source::Database);
        store.define(&game, provider, &[other]).unwrap();
        store
            .report_progress(&context(), provider, "7", 50.0, None)
            .unwrap();
        let all = store.achievements(&game, Some(provider)).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].definition.title, "Original");
        assert_eq!(all[0].definition.points, 25);
        assert!(all[0].definition.hidden);
        store.set_language("de_AT");
        let all = store.achievements(&game, Some(provider)).unwrap();
        assert_eq!(all[0].definition.title, "Deutsch");
    }

    #[test]
    fn scores_keep_their_precision_and_order() {
        let mut store = Store::in_memory().unwrap();
        let provider = Provider::GameCenter;
        let big = (1 << 53) + 1;
        for value in [5, big, 7] {
            store
                .report_score(
                    &context(),
                    provider,
                    &board("high", false),
                    Score::Int(value),
                    "",
                    0,
                )
                .unwrap();
        }
        for value in [61.5, 59.25] {
            let time = board("time", true);
            store
                .report_score(&context(), provider, &time, Score::Real(value), "", 0)
                .unwrap();
        }
        let game = context().game;
        let high = store.scores(&game, provider, "high", 0, 2).unwrap();
        let high: Vec<_> = high.iter().map(|entry| entry.value).collect();
        assert_eq!(high, [Score::Int(big), Score::Int(7)]);
        let time = store.scores(&game, provider, "time", 0, 1).unwrap();
        assert_eq!(time[0].value, Score::Real(59.25));
        assert!(store
            .scores(&game, provider, "high", now() + 60, 5)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_cheated_record_stays_one() {
        let mut store = Store::in_memory().unwrap();
        let provider = Provider::GameCenter;
        for (value, assisted) in [(50, false), (900, true), (900, false), (60, false)] {
            let context = Context {
                assisted,
                ..context()
            };
            let high = board("high", false);
            store
                .report_score(&context, provider, &high, Score::Int(value), "", 0)
                .unwrap();
        }
        let scores = store.scores(&context().game, provider, "high", 0, 9);
        let scores = scores.unwrap().into_iter();
        let scores: Vec<_> = scores.map(|one| (one.value, one.assisted)).collect();
        assert_eq!(
            scores,
            [
                (Score::Int(900), true),
                (Score::Int(900), true),
                (Score::Int(60), false),
                (Score::Int(50), false),
            ]
        );
    }

    #[test]
    fn fruit_ninja_openfeint_keeps_assistance_in_the_upload_queue() {
        let mut store = Store::in_memory().unwrap();
        let cheated = Context {
            game: "com.Halfbrick.Fruit".to_string(),
            version: "1.0".to_string(),
            assisted: true,
        };
        let clean = Context { assisted: false, ..cheated.clone() };
        let high = board("classic", false);
        // A later clean launch can resubmit the game's saved high score.
        // Its old assisted flag must survive into the server upload queue.
        for context in [&cheated, &clean] {
            store.report_score(context, Provider::OpenFeint, &high, Score::Int(900), "", 0)
                .unwrap();
        }
        store.report_score(&clean, Provider::OpenFeint, &high, Score::Int(60), "", 0)
            .unwrap();
        let events = store.pending_events(10).unwrap();
        assert_eq!(events.len(), 3);
        assert!(events.iter().all(|event| event.provider == "openfeint"));
        assert_eq!(
            events.iter().map(|event| (event.value, event.assisted)).collect::<Vec<_>>(),
            [(Some(Score::Int(900)), true), (Some(Score::Int(900)), true),
             (Some(Score::Int(60)), false)],
        );
    }

    #[test]
    fn merging_does_not_depend_on_the_order() {
        let mut reset = progress_event(0.0, 200);
        reset.kind = "reset".to_string();
        reset.subject = String::new();
        reset.value = None;
        let events = [
            progress_event(100.0, 100),
            reset,
            progress_event(30.0, 300),
            progress_event(100.0, 500),
            progress_event(100.0, 400),
        ];
        for order in [[0, 1, 2, 3, 4], [4, 3, 2, 1, 0], [3, 0, 4, 1, 2]] {
            let mut store = Store::in_memory().unwrap();
            for index in order {
                store.merge_event(&events[index]).unwrap();
                // A server may send an event more than once.
                store.merge_event(&events[index]).unwrap();
            }
            let all = store.achievements(&context().game, None).unwrap();
            assert_eq!(all[0].percent, 100.0, "{order:?}");
            assert_eq!(all[0].unlocked_at, Some(400), "{order:?}");
            assert_eq!(store.pending_count().unwrap(), 0);
            assert_eq!(store.history(None, 99).unwrap().len(), 5);
        }
    }

    #[test]
    fn games_from_other_devices_have_names() {
        let mut store = Store::in_memory().unwrap();
        let mut event = progress_event(60.0, 100);
        event.kind = "session".to_string();
        event.provider = String::new();
        event.subject = String::new();
        event.game = "com.kiloo.subwaysurfers".to_string();
        store.merge_event(&event).unwrap();
        assert_eq!(store.games().unwrap()[0].name, "Subway Surfers");
    }

    #[test]
    fn sessions_are_counted_also_after_a_crash() {
        let mut store = Store::in_memory().unwrap();
        let first = store.begin_session(&context(), "Game").unwrap();
        store.update_session(&first, 90).unwrap();
        assert_eq!(store.pending_count().unwrap(), 0);
        // Not closed before the next one: the emulator crashed.
        let second = store.begin_session(&context(), "Game").unwrap();
        store.update_session(&second, 30).unwrap();
        store.close_sessions().unwrap();
        let games = store.games().unwrap();
        assert_eq!((games[0].launches, games[0].seconds), (2, 120));
        let pending = store.pending_events(10).unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].value, Some(Score::Int(90)));
        store.confirm_events(&[first, second]).unwrap();
        assert_eq!(store.pending_count().unwrap(), 0);
    }

    #[test]
    fn profiles_are_separate() {
        let mut store = Store::in_memory().unwrap();
        store
            .report_progress(&context(), Provider::Gree, "a", 100.0, None)
            .unwrap();
        let first = store.profile().unwrap();
        let second = store.create_profile("Second").unwrap();
        store.select_profile(second).unwrap();
        assert!(!store.achievements(&context().game, None).unwrap()[0].is_unlocked());
        assert!(store.select_profile(99).is_err());
        store.select_profile(first.id).unwrap();
        assert!(store.achievements(&context().game, None).unwrap()[0].is_unlocked());
    }

    #[test]
    fn a_damaged_file_is_replaced_by_the_backup() {
        let dir = std::env::temp_dir().join(format!("hyperhle-{}", new_uuid()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("test.sqlite3");
        let mut store = Store::open(&path).unwrap();
        store
            .report_progress(&context(), Provider::GameCenter, "a", 100.0, None)
            .unwrap();
        let backup = store.backup().unwrap().unwrap();
        let uuid = store.profile().unwrap().uuid;
        drop(store);

        std::fs::write(
            &path,
            b"this is not a database, but it is long enough".repeat(99),
        )
        .unwrap();
        let mut store = Store::open(&path).unwrap();
        assert_eq!(store.profile().unwrap().uuid, uuid);
        assert!(store.achievements(&context().game, None).unwrap()[0].is_unlocked());

        // Restoring by hand, over newer data.
        store.reset(&context(), Provider::GameCenter).unwrap();
        store.restore(&backup).unwrap();
        assert!(store.achievements(&context().game, None).unwrap()[0].is_unlocked());
        assert!(store.restore(&dir.join("missing")).is_err());
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
