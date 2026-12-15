-- Band survey (ADR-0036): per-device settings, the hops of the sweep with how long each was
-- watched, the long-term activity map (one row per channel) and the short-lived heat map and
-- coverage rows behind the frequency x time view. Aggregates only: no IQ and no message content.

CREATE TABLE IF NOT EXISTS superhet.survey_settings (
    device      text PRIMARY KEY,
    settings    jsonb       NOT NULL,
    updated_at  timestamptz NOT NULL DEFAULT now(),
    updated_by  text        NOT NULL DEFAULT ''
);

-- One row per hop (device tuning). `discovery_s` / `watched_s` are the seconds spent in each
-- phase; `last_watched` is the end of the last long dwell.
CREATE TABLE IF NOT EXISTS superhet.survey_hops (
    device        text             NOT NULL,
    center_hz     bigint           NOT NULL,
    lo_hz         bigint           NOT NULL,
    hi_hz         bigint           NOT NULL,
    discovery_s   double precision NOT NULL DEFAULT 0,
    watched_s     double precision NOT NULL DEFAULT 0,
    passes        integer          NOT NULL DEFAULT 0,
    detections    bigint           NOT NULL DEFAULT 0,
    last_observed timestamptz,
    last_watched  timestamptz,
    PRIMARY KEY (device, center_hz)
);

-- The long-term activity map. `hit_s` is the time the channel was seen (detection occupancy x
-- observed seconds), `hod_hit_s` / `dow_hit_s` split it by hour of day (UTC) and weekday
-- (0 = Monday). Occupancy is hit time over the observed time of the channel's 1 MHz block
-- (`survey_blocks`). `level_hist` counts 2 dB level buckets from -120 dBFS (median level).
CREATE TABLE IF NOT EXISTS superhet.survey_channels (
    id            bigserial PRIMARY KEY,
    device        text             NOT NULL,
    freq_hz       bigint           NOT NULL,
    bandwidth_hz  integer          NOT NULL,
    first_seen    timestamptz      NOT NULL,
    last_seen     timestamptz      NOT NULL,
    obs_count     bigint           NOT NULL DEFAULT 0,
    hit_s         double precision NOT NULL DEFAULT 0,
    hod_hit_s     double precision[] NOT NULL DEFAULT array_fill(0::double precision, ARRAY[24]),
    dow_hit_s     double precision[] NOT NULL DEFAULT array_fill(0::double precision, ARRAY[7]),
    peak_db       real             NOT NULL,
    level_hist    integer[]        NOT NULL DEFAULT array_fill(0, ARRAY[40]),
    flatness_db   real             NOT NULL DEFAULT 0,
    peakiness_db  real             NOT NULL DEFAULT 0,
    burst_db      real             NOT NULL DEFAULT 0,
    class         text             NOT NULL,
    label         text             NOT NULL,
    confidence    real             NOT NULL,
    evidence      jsonb            NOT NULL DEFAULT '[]',
    alternatives  jsonb            NOT NULL DEFAULT '[]',
    suggest       jsonb            NOT NULL DEFAULT '{}',
    probe         jsonb
);
CREATE INDEX IF NOT EXISTS survey_channels_freq_idx ON superhet.survey_channels (device, freq_hz);
CREATE INDEX IF NOT EXISTS survey_channels_seen_idx ON superhet.survey_channels (device, last_seen DESC);

-- Observed seconds per 1 MHz block: the denominator of every occupancy figure.
CREATE TABLE IF NOT EXISTS superhet.survey_blocks (
    device     text             NOT NULL,
    block      integer          NOT NULL,
    obs_s      double precision NOT NULL DEFAULT 0,
    obs_hod    double precision[] NOT NULL DEFAULT array_fill(0::double precision, ARRAY[24]),
    obs_dow    double precision[] NOT NULL DEFAULT array_fill(0::double precision, ARRAY[7]),
    PRIMARY KEY (device, block)
);

-- Frequency x time: seconds of activity per 25 kHz cell and hour, and the observed seconds per
-- 1 MHz block and hour. Both are pruned after SUPERHET_SURVEY_RETENTION_DAYS.
CREATE TABLE IF NOT EXISTS superhet.survey_heat (
    device  text             NOT NULL,
    hour    timestamptz      NOT NULL,
    cell    integer          NOT NULL,
    hit_s   double precision NOT NULL DEFAULT 0,
    max_db  real             NOT NULL,
    PRIMARY KEY (device, hour, cell)
);
CREATE INDEX IF NOT EXISTS survey_heat_hour_idx ON superhet.survey_heat (hour);

CREATE TABLE IF NOT EXISTS superhet.survey_coverage (
    device  text             NOT NULL,
    hour    timestamptz      NOT NULL,
    block   integer          NOT NULL,
    obs_s   double precision NOT NULL DEFAULT 0,
    PRIMARY KEY (device, hour, block)
);
CREATE INDEX IF NOT EXISTS survey_coverage_hour_idx ON superhet.survey_coverage (hour);

UPDATE superhet.schema_version SET version = 24, applied_at = now();
