-- The database of HyperHLE Achievement (Cloudflare D1, which is SQLite).
-- Migrations are only ever added, and never remove data: see docs/updating.md.
-- All times are seconds since 1970.

-- Accounts

CREATE TABLE users (
    -- Permanent, whatever happens to the name.
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE COLLATE NOCASE,
    -- Never a password: see src/auth.ts.
    password_salt TEXT,
    password_check TEXT,
    -- GitHub's immutable account number. The login can change its owner.
    github_id INTEGER UNIQUE,
    github_login TEXT,
    role TEXT NOT NULL DEFAULT 'user'
        CHECK (role IN ('user', 'contributor', 'moderator', 'administrator', 'owner')),
    verified INTEGER NOT NULL DEFAULT 0,
    bio TEXT NOT NULL DEFAULT '',
    avatar TEXT,
    -- {"section": "public" | "friends" | "private"}. "public" is all members.
    privacy TEXT NOT NULL DEFAULT '{}',
    invisible INTEGER NOT NULL DEFAULT 0,
    favorite_games TEXT NOT NULL DEFAULT '[]',
    -- Encrypted.
    totp_secret TEXT,
    totp_enabled INTEGER NOT NULL DEFAULT 0,
    -- The last used time step, so that a code works only once.
    totp_step INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    -- Sums, kept up to date by src/totals.ts.
    achievements INTEGER NOT NULL DEFAULT 0,
    points INTEGER NOT NULL DEFAULT 0,
    completed_games INTEGER NOT NULL DEFAULT 0,
    seconds INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX users_one_owner ON users (role) WHERE role = 'owner';

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    access_hash TEXT NOT NULL UNIQUE,
    access_expires INTEGER NOT NULL,
    refresh_hash TEXT NOT NULL UNIQUE,
    refresh_expires INTEGER NOT NULL,
    device_id TEXT NOT NULL,
    device_name TEXT NOT NULL,
    -- Whether the second factor was checked.
    mfa INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    last_used INTEGER NOT NULL,
    -- What the player does now.
    game TEXT,
    game_since INTEGER,
    seen_at INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX sessions_user ON sessions (user_id);
-- Refresh tokens that were replaced. A late use means that one was stolen.
CREATE TABLE used_refresh_tokens (
    hash TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions ON DELETE CASCADE,
    used_at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX used_refresh_tokens_session ON used_refresh_tokens (session_id);

CREATE TABLE recovery_codes (
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    hash TEXT NOT NULL,
    -- NULL for the player's own codes. Those from an administrator end.
    expires INTEGER,
    PRIMARY KEY (user_id, hash)
) WITHOUT ROWID;
CREATE TABLE invitations (
    hash TEXT PRIMARY KEY,
    created_by TEXT REFERENCES users ON DELETE SET NULL,
    note TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires INTEGER NOT NULL,
    used_by TEXT REFERENCES users ON DELETE SET NULL
) WITHOUT ROWID;
-- Device authorization, https://www.rfc-editor.org/rfc/rfc8628
CREATE TABLE device_codes (
    device_hash TEXT PRIMARY KEY,
    user_code TEXT NOT NULL UNIQUE,
    device_id TEXT NOT NULL,
    device_name TEXT NOT NULL,
    user_id TEXT REFERENCES users ON DELETE CASCADE,
    denied INTEGER NOT NULL DEFAULT 0,
    expires INTEGER NOT NULL
) WITHOUT ROWID;
-- The beginning of a sign-in with GitHub.
CREATE TABLE oauth_states (
    hash TEXT PRIMARY KEY,
    verifier TEXT NOT NULL,
    -- Set to connect GitHub to an account.
    user_id TEXT REFERENCES users ON DELETE CASCADE,
    invitation TEXT,
    expires INTEGER NOT NULL
) WITHOUT ROWID;
-- GitHub accounts whose configured role the owner took away.
CREATE TABLE revoked_admins (github_id INTEGER PRIMARY KEY);

CREATE TABLE rate_limits (
    key TEXT PRIMARY KEY,
    count INTEGER NOT NULL,
    expires INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE security_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    user_id TEXT REFERENCES users ON DELETE SET NULL,
    address TEXT,
    detail TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE errors (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    request TEXT NOT NULL,
    trace TEXT NOT NULL
);

-- Photos. The bytes are in R2 or in the second database: see src/images.ts.
CREATE TABLE images (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('avatar', 'photo')),
    bytes INTEGER NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    store TEXT NOT NULL CHECK (store IN ('d1', 'r2')),
    at INTEGER NOT NULL
);
CREATE INDEX images_user ON images (user_id);

-- Games

CREATE TABLE games (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    hidden INTEGER NOT NULL DEFAULT 0,
    -- From the achievement database, not only from a player.
    known INTEGER NOT NULL DEFAULT 0,
    -- The version of its file there.
    source TEXT NOT NULL DEFAULT '',
    -- How many play it. This and "unlocked" are kept by src/totals.ts.
    players INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE definitions (
    game TEXT NOT NULL REFERENCES games,
    provider TEXT NOT NULL,
    id TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    title TEXT NOT NULL DEFAULT '',
    locked_text TEXT NOT NULL DEFAULT '',
    unlocked_text TEXT NOT NULL DEFAULT '',
    points INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0,
    category TEXT NOT NULL DEFAULT '',
    -- The whole entry in the achievement database.
    data TEXT NOT NULL DEFAULT '{}',
    known INTEGER NOT NULL DEFAULT 0,
    min_seconds INTEGER,
    unlocked INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (game, provider, id)
) WITHOUT ROWID;
CREATE TABLE leaderboards (
    game TEXT NOT NULL REFERENCES games,
    provider TEXT NOT NULL,
    id TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    title TEXT NOT NULL DEFAULT '',
    lowest_first INTEGER NOT NULL DEFAULT 0,
    format TEXT NOT NULL DEFAULT 'number'
        CHECK (format IN ('number', 'seconds', 'centiseconds', 'milliseconds', 'distance', 'money')),
    min_value REAL,
    max_value REAL,
    known INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (game, provider, id)
) WITHOUT ROWID;
CREATE TABLE contributions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT REFERENCES users ON DELETE SET NULL,
    game TEXT NOT NULL,
    data TEXT NOT NULL,
    comment TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'accepted', 'refused')),
    answer TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    reviewed_by TEXT REFERENCES users ON DELETE SET NULL
);

-- What players did. Everything else about progress is computed from it.

CREATE TABLE events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    uuid TEXT NOT NULL,
    kind TEXT NOT NULL,
    game TEXT NOT NULL,
    version TEXT NOT NULL,
    provider TEXT NOT NULL,
    subject TEXT NOT NULL,
    -- An integer or a fraction: they stay different from each other.
    value,
    at INTEGER NOT NULL,
    assisted INTEGER NOT NULL,
    -- See src/validation.ts.
    status TEXT NOT NULL,
    suspicion TEXT NOT NULL,
    received_at INTEGER NOT NULL,
    UNIQUE (user_id, uuid)
);
CREATE INDEX events_subject ON events (user_id, game, provider, subject);

CREATE TABLE progress (
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    game TEXT NOT NULL,
    provider TEXT NOT NULL,
    achievement TEXT NOT NULL,
    percent REAL NOT NULL,
    unlocked_at INTEGER,
    updated_at INTEGER NOT NULL,
    assisted INTEGER NOT NULL,
    status TEXT NOT NULL,
    suspicion TEXT NOT NULL DEFAULT '',
    removed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, game, provider, achievement)
) WITHOUT ROWID;
CREATE INDEX progress_achievement ON progress (game, provider, achievement);
CREATE TABLE resets (
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    game TEXT NOT NULL,
    provider TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (user_id, game, provider)
) WITHOUT ROWID;
CREATE TABLE scores (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    uuid TEXT NOT NULL,
    game TEXT NOT NULL,
    provider TEXT NOT NULL,
    leaderboard TEXT NOT NULL,
    value NOT NULL,
    at INTEGER NOT NULL,
    assisted INTEGER NOT NULL,
    status TEXT NOT NULL,
    suspicion TEXT NOT NULL DEFAULT '',
    removed INTEGER NOT NULL DEFAULT 0,
    UNIQUE (user_id, uuid)
);
CREATE INDEX scores_board ON scores (game, provider, leaderboard, user_id);
CREATE TABLE plays (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    uuid TEXT NOT NULL,
    game TEXT NOT NULL,
    version TEXT NOT NULL,
    at INTEGER NOT NULL,
    seconds INTEGER NOT NULL,
    UNIQUE (user_id, uuid)
);
CREATE INDEX plays_user ON plays (user_id, game);
CREATE INDEX plays_game ON plays (game);

-- The social network

CREATE TABLE friendships (
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    friend_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    since INTEGER NOT NULL,
    PRIMARY KEY (user_id, friend_id)
) WITHOUT ROWID;
CREATE TABLE friend_requests (
    sender TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    receiver TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    at INTEGER NOT NULL,
    PRIMARY KEY (sender, receiver)
) WITHOUT ROWID;
CREATE TABLE follows (
    follower TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    followed TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    at INTEGER NOT NULL,
    PRIMARY KEY (follower, followed)
) WITHOUT ROWID;
CREATE TABLE blocks (
    blocker TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    blocked TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    PRIMARY KEY (blocker, blocked)
) WITHOUT ROWID;

CREATE TABLE posts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('unlock', 'completed', 'friend', 'text')),
    game TEXT,
    image TEXT REFERENCES images ON DELETE SET NULL,
    data TEXT NOT NULL DEFAULT '{}',
    at INTEGER NOT NULL,
    removed INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX posts_user ON posts (user_id, id);
CREATE TABLE comments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    author TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    -- One of them: a profile or a post.
    profile TEXT REFERENCES users ON DELETE CASCADE,
    post INTEGER REFERENCES posts ON DELETE CASCADE,
    text TEXT NOT NULL,
    at INTEGER NOT NULL,
    removed INTEGER NOT NULL DEFAULT 0,
    CHECK ((profile IS NULL) <> (post IS NULL))
);
CREATE INDEX comments_profile ON comments (profile, id);
CREATE INDEX comments_post ON comments (post, id);
CREATE TABLE reactions (
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    post INTEGER NOT NULL REFERENCES posts ON DELETE CASCADE,
    kind TEXT NOT NULL,
    PRIMARY KEY (post, user_id)
) WITHOUT ROWID;

CREATE TABLE conversations (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT '',
    -- For a conversation of two: both, sorted. It exists only once.
    pair TEXT UNIQUE,
    updated_at INTEGER NOT NULL
);
CREATE TABLE members (
    conversation TEXT NOT NULL REFERENCES conversations ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    -- The last message that this member has seen.
    seen INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (conversation, user_id)
) WITHOUT ROWID;
CREATE INDEX members_user ON members (user_id);
CREATE TABLE messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation TEXT NOT NULL REFERENCES conversations ON DELETE CASCADE,
    author TEXT REFERENCES users ON DELETE SET NULL,
    text TEXT NOT NULL,
    -- An invitation to play this game.
    game TEXT,
    at INTEGER NOT NULL,
    removed INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX messages_conversation ON messages (conversation, id);

CREATE TABLE challenges (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    author TEXT REFERENCES users ON DELETE SET NULL,
    title TEXT NOT NULL,
    text TEXT NOT NULL DEFAULT '',
    game TEXT NOT NULL REFERENCES games,
    provider TEXT NOT NULL,
    -- One of them: who gets the best score, or who unlocks it first.
    leaderboard TEXT,
    achievement TEXT,
    starts INTEGER NOT NULL,
    ends INTEGER NOT NULL,
    removed INTEGER NOT NULL DEFAULT 0,
    CHECK ((leaderboard IS NULL) <> (achievement IS NULL)),
    CHECK (starts < ends)
);
CREATE TABLE challenge_members (
    challenge INTEGER NOT NULL REFERENCES challenges ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    PRIMARY KEY (challenge, user_id)
) WITHOUT ROWID;

CREATE TABLE notifications (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    kind TEXT NOT NULL,
    data TEXT NOT NULL DEFAULT '{}',
    at INTEGER NOT NULL,
    read INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX notifications_user ON notifications (user_id, id);

-- Moderation and administration

CREATE TABLE reports (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    reporter TEXT REFERENCES users ON DELETE SET NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('user', 'post', 'comment', 'message')),
    target TEXT NOT NULL,
    owner TEXT,
    reason TEXT NOT NULL,
    text TEXT NOT NULL DEFAULT '',
    -- What was reported, in case it is changed later.
    snapshot TEXT NOT NULL,
    at INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved', 'dismissed')),
    answer TEXT NOT NULL DEFAULT '',
    handled_by TEXT REFERENCES users ON DELETE SET NULL
);
CREATE TABLE sanctions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    kind TEXT NOT NULL
        CHECK (kind IN ('warning', 'mute', 'social', 'leaderboards', 'suspension', 'ban')),
    reason TEXT NOT NULL,
    actor TEXT REFERENCES users ON DELETE SET NULL,
    at INTEGER NOT NULL,
    until INTEGER,
    lifted_at INTEGER
);
CREATE INDEX sanctions_user ON sanctions (user_id);
CREATE TABLE appeals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sanction INTEGER NOT NULL UNIQUE REFERENCES sanctions ON DELETE CASCADE,
    text TEXT NOT NULL,
    at INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'granted', 'refused')),
    answer TEXT NOT NULL DEFAULT ''
);
CREATE TABLE badges (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    text TEXT NOT NULL DEFAULT '',
    color TEXT NOT NULL DEFAULT 'gold'
);
CREATE TABLE user_badges (
    user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
    badge TEXT NOT NULL REFERENCES badges ON DELETE CASCADE,
    at INTEGER NOT NULL,
    PRIMARY KEY (user_id, badge)
) WITHOUT ROWID;
CREATE TABLE announcements (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    text TEXT NOT NULL,
    at INTEGER NOT NULL,
    removed INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Who did what. Names are copied: the entry stays true after a deletion.
CREATE TABLE audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    actor TEXT,
    actor_name TEXT NOT NULL,
    action TEXT NOT NULL,
    target TEXT NOT NULL,
    target_name TEXT NOT NULL,
    reason TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT '{}'
);
CREATE TRIGGER audit_log_no_update BEFORE UPDATE ON audit_log
BEGIN
    SELECT RAISE(ABORT, 'The audit log can only grow');
END;
CREATE TRIGGER audit_log_no_delete BEFORE DELETE ON audit_log
BEGIN
    SELECT RAISE(ABORT, 'The audit log can only grow');
END;

-- Whatever a program or an administrator tries: the owner stays, except when
-- the configuration of the server names another one. This table only has a row
-- during that change.
CREATE TABLE owner_change (allowed INTEGER PRIMARY KEY);
CREATE TRIGGER users_keep_owner BEFORE UPDATE OF role ON users
WHEN OLD.role = 'owner' AND NEW.role <> 'owner' AND NOT EXISTS (SELECT 1 FROM owner_change)
BEGIN
    SELECT RAISE(ABORT, 'The owner can''t be demoted');
END;
CREATE TRIGGER users_no_owner_deletion BEFORE DELETE ON users
WHEN OLD.role = 'owner'
BEGIN
    SELECT RAISE(ABORT, 'The owner can''t be deleted');
END;

-- Operation

-- How much of the free plan was used on each day (UTC).
CREATE TABLE usage (
    day TEXT PRIMARY KEY,
    requests INTEGER NOT NULL DEFAULT 0,
    rows_read INTEGER NOT NULL DEFAULT 0,
    rows_written INTEGER NOT NULL DEFAULT 0,
    -- Of R2.
    writes INTEGER NOT NULL DEFAULT 0,
    reads INTEGER NOT NULL DEFAULT 0,
    warned INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE backups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    -- Where it is: the number of the table, and the last row.
    step INTEGER NOT NULL DEFAULT 0,
    after TEXT NOT NULL DEFAULT '',
    error TEXT NOT NULL DEFAULT '',
    failures INTEGER NOT NULL DEFAULT 0,
    result TEXT NOT NULL DEFAULT ''
);
CREATE TABLE backup_files (
    backup INTEGER NOT NULL REFERENCES backups ON DELETE CASCADE,
    path TEXT NOT NULL,
    sha TEXT NOT NULL,
    PRIMARY KEY (backup, path)
) WITHOUT ROWID;
-- Photos never change, so each is sent only once.
CREATE TABLE backup_images (
    image TEXT PRIMARY KEY,
    sha TEXT NOT NULL
) WITHOUT ROWID;
