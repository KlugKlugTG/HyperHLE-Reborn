-- Accounts whose configured role the owner took away, like revoked_admins for
-- those that the configuration names by their GitHub account.
CREATE TABLE revoked_accounts (user_id TEXT PRIMARY KEY REFERENCES users ON DELETE CASCADE)
    WITHOUT ROWID;
