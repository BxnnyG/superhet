-- When a hop last had a complete long dwell. The first one is the baseline of that hop: channels
-- found before it are not announced as new, and "gone silent" needs one since the asked time.
ALTER TABLE superhet.survey_hops ADD COLUMN IF NOT EXISTS last_full_watch timestamptz;
UPDATE superhet.survey_hops SET last_full_watch = last_watched WHERE last_watched IS NOT NULL;

UPDATE superhet.schema_version SET version = 26, applied_at = now();
