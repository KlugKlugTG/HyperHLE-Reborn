-- Administration looks for the few odd results among all.
CREATE INDEX progress_odd ON progress (user_id) WHERE suspicion <> '';
CREATE INDEX scores_odd ON scores (user_id) WHERE suspicion <> '';
