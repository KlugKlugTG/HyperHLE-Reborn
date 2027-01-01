-- Devices ask for what is new since the last time. Without this, every one of
-- these requests reads all events of the player.
CREATE INDEX events_user ON events (user_id, seq);
