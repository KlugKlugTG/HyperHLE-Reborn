-- Whom GitHub has confirmed for a code, so that the answer can be repeated if
-- it got lost: GitHub says it only once.
ALTER TABLE github_codes ADD COLUMN github_id INTEGER;
ALTER TABLE github_codes ADD COLUMN github_login TEXT;
-- The session that began with it. Repeating the answer replaces it.
ALTER TABLE github_codes ADD COLUMN session_id TEXT;
