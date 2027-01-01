-- The photos, when they aren't in R2. They have a database of their own, so
-- that they can't take the place of everything else.
CREATE TABLE image_data (
    id TEXT PRIMARY KEY,
    -- In base64: D1 sends blobs as lists of numbers, which costs more.
    data TEXT NOT NULL
);
