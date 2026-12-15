-- Admin decoder history (ADR-0035): filtering the whole history by device (and walking it newest
-- or oldest first by time) must not scan every row. The other history filters (time, source,
-- kind) are served by the indexes of migrations 0006 and 0009.
CREATE INDEX IF NOT EXISTS decoder_events_device_ts_idx
    ON superhet.decoder_events (device, ts DESC, id DESC);

UPDATE superhet.schema_version SET version = 23, applied_at = now();
