-- GitHub's token, encrypted, from the moment the player confirms the code until
-- GitHub has said who it is. Without it, a refusal in between would waste the
-- confirmation. It gives access to nothing but the public profile.
ALTER TABLE github_codes ADD COLUMN token TEXT;
