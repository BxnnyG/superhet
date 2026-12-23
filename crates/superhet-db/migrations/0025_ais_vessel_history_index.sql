-- "Seen before" in the AIS vessel panel (ADR-0039): first and last time a vessel was heard, how
-- often and under which names, read from the decoder history. The plugin's events carry the MMSI
-- inside `meta.data`; this partial expression index keeps that lookup instant however large the
-- history is (without it every lookup scans all AIS events).
CREATE INDEX IF NOT EXISTS decoder_events_ais_mmsi_idx
    ON superhet.decoder_events ((meta->'data'->>'mmsi'), ts DESC)
    WHERE source = 'org.superhet.decoder.ais' AND kind = 'ais.vessel';

UPDATE superhet.schema_version SET version = 25, applied_at = now();
