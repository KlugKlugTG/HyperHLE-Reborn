-- Answers that are the same for everybody, so that the work for them doesn't
-- grow with the number of visitors.
CREATE TABLE cache (
    key TEXT PRIMARY KEY,
    until INTEGER NOT NULL,
    answer TEXT NOT NULL
) WITHOUT ROWID;
