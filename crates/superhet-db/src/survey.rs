//! Band survey storage (`docs/band-survey.md`, ADR-0036): settings, hops, the long-term channel
//! map, the observed-seconds denominators and the short-lived heat map.
//!
//! Everything here is an aggregate. A report from the daemon is folded into the tables in one
//! transaction ([`ingest`]); nothing keeps IQ, audio or message content.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Postgres, QueryBuilder, Row, Transaction};
use superhet_survey::classify::{Classification, Features, apply_probe, classify};
use superhet_survey::report::{Phase, Report};

use crate::Error;

/// Width of a block (the occupancy denominator), Hz.
pub const BLOCK_HZ: i64 = 1_000_000;
/// A probe belongs to the channel within this distance of its frequency, Hz.
const PROBE_MATCH_HZ: i64 = 12_500;
/// Width of a heat map cell, Hz.
pub const CELL_HZ: i64 = 25_000;
/// Most heat cells a single detection spreads over.
const MAX_CELLS: i64 = 80;
/// Level histogram: bucket width, dB, and first level, dBFS.
const HIST_STEP_DB: f32 = 2.0;
const HIST_FLOOR_DB: f32 = -120.0;
const HIST_BUCKETS: usize = 40;
/// Weight cap of the running means (older observations fade).
const MEAN_WINDOW: f64 = 50.0;

/// The saved settings of a device (`None` = never saved).
///
/// # Errors
/// Fails if the query fails.
pub async fn get_settings(pool: &PgPool, device: &str) -> Result<Option<Value>, Error> {
    let text: Option<String> =
        sqlx::query_scalar("SELECT settings::text FROM superhet.survey_settings WHERE device = $1")
            .bind(device)
            .fetch_optional(pool)
            .await?;
    Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
}

/// Every device that has saved settings.
///
/// # Errors
/// Fails if the query fails.
pub async fn list_settings(pool: &PgPool) -> Result<Vec<(String, Value)>, Error> {
    let rows = sqlx::query(
        "SELECT device, settings::text AS settings FROM superhet.survey_settings ORDER BY device",
    )
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let device: String = row.try_get("device")?;
        let text: String = row.try_get("settings")?;
        if let Ok(value) = serde_json::from_str(&text) {
            out.push((device, value));
        }
    }
    Ok(out)
}

/// Save the settings of a device.
///
/// # Errors
/// Fails if the query fails.
pub async fn put_settings(
    pool: &PgPool,
    device: &str,
    settings: &Value,
    updated_by: &str,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO superhet.survey_settings (device, settings, updated_by) \
         VALUES ($1, $2::text::jsonb, $3) \
         ON CONFLICT (device) DO UPDATE SET settings = EXCLUDED.settings, \
            updated_at = now(), updated_by = EXCLUDED.updated_by",
    )
    .bind(device)
    .bind(settings.to_string())
    .bind(updated_by)
    .execute(pool)
    .await?;
    Ok(())
}

fn weekday_monday0(ts_ms: i64) -> i32 {
    // 1970-01-01 was a Thursday (3 with Monday = 0).
    i32::try_from((ts_ms.div_euclid(86_400_000) + 3).rem_euclid(7)).unwrap_or(0)
}

fn hour_of_day(ts_ms: i64) -> i32 {
    i32::try_from(ts_ms.div_euclid(3_600_000).rem_euclid(24)).unwrap_or(0)
}

fn blocks_of(lo_hz: i64, hi_hz: i64) -> Vec<i32> {
    let first = lo_hz.div_euclid(BLOCK_HZ);
    let last = hi_hz.div_euclid(BLOCK_HZ);
    (first..=last)
        .filter(|b| {
            let mid = b * BLOCK_HZ + BLOCK_HZ / 2;
            (lo_hz..=hi_hz).contains(&mid)
        })
        .filter_map(|b| i32::try_from(b).ok())
        .collect()
}

fn mean_step(old: f64, new: f64, n: i64) -> f64 {
    let w = ((n + 1) as f64).min(MEAN_WINDOW);
    old + (new - old) / w
}

/// A channel that a report created (the first time this frequency and bandwidth were seen).
/// Only the classification, never anything from inside a transmission.
#[derive(Debug, Clone, PartialEq)]
pub struct NewChannel {
    /// Row id.
    pub id: i64,
    /// Centre frequency, Hz.
    pub freq_hz: i64,
    /// Occupied bandwidth, Hz.
    pub bandwidth_hz: i64,
    /// Service id (`pocsag`, `tetra`, `unknown`, ...).
    pub class: String,
    /// Display name of the service.
    pub label: String,
    /// 0..=1.
    pub confidence: f32,
    /// Level of the first observation, dBFS.
    pub peak_db: f32,
    /// Report time, unix milliseconds.
    pub ts_ms: i64,
    /// News worth a notification: found by a long watch of a hop that already had a complete
    /// one, and not overlapping a channel the map already knew.
    pub announce: bool,
}

/// Fold one report of the daemon into the tables. Returns the channels the report created.
///
/// # Errors
/// Fails if a query fails (the transaction is rolled back).
pub async fn ingest(
    pool: &PgPool,
    device: &str,
    report: &Report,
) -> Result<Vec<NewChannel>, Error> {
    let mut tx = pool.begin().await?;
    let ts_ms = i64::try_from(report.ts_ms).unwrap_or(i64::MAX);
    let hour_ms = ts_ms - ts_ms.rem_euclid(3_600_000);
    let observed = f64::from(report.observed_s);
    let (hod, dow) = (hour_of_day(ts_ms), weekday_monday0(ts_ms));
    let lo = i64::try_from(report.hop.lo_hz).unwrap_or(i64::MAX);
    let hi = i64::try_from(report.hop.hi_hz).unwrap_or(i64::MAX);
    let watch = report.phase == Phase::Watch;

    let center = i64::try_from(report.hop.center_hz).unwrap_or(i64::MAX);
    let baselined: bool = sqlx::query_scalar::<_, bool>(
        "SELECT last_full_watch IS NOT NULL FROM superhet.survey_hops \
         WHERE device = $1 AND center_hz = $2",
    )
    .bind(device)
    .bind(center)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or(false);

    sqlx::query(
        "INSERT INTO superhet.survey_hops (device, center_hz, lo_hz, hi_hz, discovery_s, watched_s, \
            passes, detections, last_observed, last_watched) \
         VALUES ($1, $2, $3, $4, $5, $6, 1, $7, to_timestamp($8::double precision / 1000.0), \
            CASE WHEN $9::boolean THEN to_timestamp($8::double precision / 1000.0) END) \
         ON CONFLICT (device, center_hz) DO UPDATE SET lo_hz = EXCLUDED.lo_hz, hi_hz = EXCLUDED.hi_hz, \
            discovery_s = survey_hops.discovery_s + EXCLUDED.discovery_s, \
            watched_s = survey_hops.watched_s + EXCLUDED.watched_s, \
            passes = survey_hops.passes + 1, \
            detections = survey_hops.detections + EXCLUDED.detections, \
            last_observed = EXCLUDED.last_observed, \
            last_watched = COALESCE(EXCLUDED.last_watched, survey_hops.last_watched)",
    )
    .bind(device)
    .bind(i64::try_from(report.hop.center_hz).unwrap_or(i64::MAX))
    .bind(lo)
    .bind(hi)
    .bind(if watch { 0.0 } else { observed })
    .bind(if watch { observed } else { 0.0 })
    .bind(i64::try_from(report.detections.len()).unwrap_or(0))
    .bind(ts_ms as f64)
    .bind(watch)
    .execute(&mut *tx)
    .await?;

    if watch && report.full {
        sqlx::query(
            "UPDATE superhet.survey_hops \
             SET last_full_watch = to_timestamp($3::double precision / 1000.0) \
             WHERE device = $1 AND center_hz = $2",
        )
        .bind(device)
        .bind(center)
        .bind(ts_ms as f64)
        .execute(&mut *tx)
        .await?;
    }

    for block in blocks_of(lo, hi) {
        sqlx::query(
            "INSERT INTO superhet.survey_blocks (device, block) VALUES ($1, $2) \
             ON CONFLICT DO NOTHING",
        )
        .bind(device)
        .bind(block)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE superhet.survey_blocks SET obs_s = obs_s + $3, \
                obs_hod[$4::int + 1] = obs_hod[$4::int + 1] + $3, \
                obs_dow[$5::int + 1] = obs_dow[$5::int + 1] + $3 \
             WHERE device = $1 AND block = $2",
        )
        .bind(device)
        .bind(block)
        .bind(observed)
        .bind(hod)
        .bind(dow)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO superhet.survey_coverage (device, hour, block, obs_s) \
             VALUES ($1, to_timestamp($2::double precision / 1000.0), $3, $4) \
             ON CONFLICT (device, hour, block) DO UPDATE SET \
                obs_s = survey_coverage.obs_s + EXCLUDED.obs_s",
        )
        .bind(device)
        .bind(hour_ms as f64)
        .bind(block)
        .bind(observed)
        .execute(&mut *tx)
        .await?;
    }

    // Heat map: spread each detection over the cells it covers.
    let mut cells: BTreeMap<i32, (f64, f32)> = BTreeMap::new();
    for d in &report.detections {
        let (dl, dh) = (
            i64::try_from(d.lo_hz).unwrap_or(0),
            i64::try_from(d.hi_hz).unwrap_or(0),
        );
        let first = dl.div_euclid(CELL_HZ);
        let last = dh.div_euclid(CELL_HZ).min(first + MAX_CELLS - 1);
        let weight = f64::from(d.occupancy) * observed;
        for c in first..=last {
            if let Ok(cell) = i32::try_from(c) {
                let e = cells.entry(cell).or_insert((0.0, f32::NEG_INFINITY));
                e.0 += weight;
                e.1 = e.1.max(d.peak_db);
            }
        }
    }
    if !cells.is_empty() {
        let ids: Vec<i32> = cells.keys().copied().collect();
        let hits: Vec<f64> = cells.values().map(|c| c.0).collect();
        let peaks: Vec<f32> = cells.values().map(|c| c.1).collect();
        sqlx::query(
            "INSERT INTO superhet.survey_heat (device, hour, cell, hit_s, max_db) \
             SELECT $1, to_timestamp($2::double precision / 1000.0), c, h, m \
             FROM unnest($3::int[], $4::double precision[], $5::real[]) AS t(c, h, m) \
             ON CONFLICT (device, hour, cell) DO UPDATE SET \
                hit_s = survey_heat.hit_s + EXCLUDED.hit_s, \
                max_db = GREATEST(survey_heat.max_db, EXCLUDED.max_db)",
        )
        .bind(device)
        .bind(hour_ms as f64)
        .bind(&ids)
        .bind(&hits)
        .bind(&peaks)
        .execute(&mut *tx)
        .await?;
    }

    let mut created = Vec::new();
    for d in &report.detections {
        if let Some(mut new) = fold_channel(&mut tx, device, ts_ms, observed, hod, dow, d).await? {
            new.announce &= watch && baselined;
            created.push(new);
        }
    }
    for p in &report.probes {
        fold_probe(&mut tx, device, p).await?;
    }
    tx.commit().await?;
    Ok(created)
}

/// Attach a decoder probe outcome to the channel nearest to its frequency (within one channel
/// raster step); a probe of a frequency the map does not know is dropped.
async fn fold_probe(
    tx: &mut Transaction<'_, Postgres>,
    device: &str,
    p: &superhet_survey::probe::Outcome,
) -> Result<(), Error> {
    let freq = i64::try_from(p.freq_hz).unwrap_or(0);
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM superhet.survey_channels \
         WHERE device = $1 AND freq_hz BETWEEN $2 AND $3 \
         ORDER BY abs(freq_hz - $4) LIMIT 1",
    )
    .bind(device)
    .bind(freq - PROBE_MATCH_HZ)
    .bind(freq + PROBE_MATCH_HZ)
    .bind(freq)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(id) = id {
        record_probe_tx(
            tx,
            device,
            id,
            &p.class,
            &p.label,
            p.synced,
            &format!("{} (probe, no content kept)", p.detail),
        )
        .await?;
    }
    Ok(())
}

async fn fold_channel(
    tx: &mut Transaction<'_, Postgres>,
    device: &str,
    ts_ms: i64,
    observed: f64,
    hod: i32,
    dow: i32,
    d: &superhet_survey::Detection,
) -> Result<Option<NewChannel>, Error> {
    let freq = i64::try_from(d.freq_hz).unwrap_or(0);
    let tol = (i64::from(d.bw_hz) / 4).clamp(6_250, 500_000);
    let rows = sqlx::query(
        "SELECT id, freq_hz, bandwidth_hz, obs_count, hit_s, flatness_db, peakiness_db, \
                burst_db, peak_db, probe::text AS probe \
         FROM superhet.survey_channels \
         WHERE device = $1 AND freq_hz BETWEEN $2 AND $3 \
         ORDER BY abs(freq_hz - $4) LIMIT 5 FOR UPDATE",
    )
    .bind(device)
    .bind(freq - tol - i64::from(d.bw_hz) / 4)
    .bind(freq + tol + i64::from(d.bw_hz) / 4)
    .bind(freq)
    .fetch_all(&mut **tx)
    .await?;
    let found = rows.iter().find(|r| {
        let bw: i32 = r.try_get("bandwidth_hz").unwrap_or(0);
        let f: i64 = r.try_get("freq_hz").unwrap_or(0);
        let (a, b) = (f64::from(bw.max(1)), f64::from(d.bw_hz.max(1)));
        let within = (f - freq).abs() <= tol.max(i64::from(bw) / 4);
        within && a.max(b) / a.min(b) <= 3.0
    });
    let hit_s = f64::from(d.occupancy) * observed;
    let bucket = (((d.level_db - HIST_FLOOR_DB) / HIST_STEP_DB)
        .floor()
        .max(0.0) as usize)
        .min(HIST_BUCKETS - 1);
    let bucket = i32::try_from(bucket + 1).unwrap_or(1);
    let ts = ts_ms as f64;

    // A signal cut by a hop edge never creates a channel (its other half is in the next hop),
    // it only refreshes one that is already known.
    let Some(row) = found else {
        if d.clipped {
            return Ok(None);
        }
        let features = Features {
            freq_hz: d.freq_hz,
            bw_hz: d.bw_hz,
            flatness_db: d.flatness_db,
            peakiness_db: d.peakiness_db,
            burst_db: d.burst_db,
            occupancy: d.occupancy,
            clipped: false,
        };
        let c = classify(&features);
        // The same transmitter measured a bit off or wider must not be announced again: it
        // makes its own row, but overlaps one that is known.
        let bw = i64::from(d.bw_hz);
        let overlaps: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM superhet.survey_channels \
             WHERE device = $1 AND freq_hz BETWEEN $2 - 5000000 AND $2 + 5000000 \
               AND abs(freq_hz - $2) * 2 < bandwidth_hz + $3)",
        )
        .bind(device)
        .bind(freq)
        .bind(bw)
        .fetch_one(&mut **tx)
        .await?;
        let id = insert_channel(tx, device, ts, hit_s, hod, dow, bucket, d, &c).await?;
        return Ok(Some(NewChannel {
            id,
            freq_hz: freq,
            bandwidth_hz: i64::from(d.bw_hz),
            class: c.class,
            label: c.label,
            confidence: c.confidence,
            peak_db: d.peak_db,
            ts_ms,
            announce: !overlaps,
        }));
    };

    let id: i64 = row.try_get("id")?;
    let n: i64 = row.try_get("obs_count")?;
    let old_freq: i64 = row.try_get("freq_hz")?;
    let old_bw: i32 = row.try_get("bandwidth_hz")?;
    let old_hit: f64 = row.try_get("hit_s")?;
    let old_flat: f32 = row.try_get("flatness_db")?;
    let old_peaky: f32 = row.try_get("peakiness_db")?;
    let old_burst: f32 = row.try_get("burst_db")?;
    let old_peak: f32 = row.try_get("peak_db")?;
    let probe: Option<String> = row.try_get("probe")?;
    // Clipped detections have a lower-bound bandwidth and a skewed centre: keep the old ones.
    let (new_freq, new_bw) = if d.clipped {
        (old_freq, old_bw)
    } else {
        (
            mean_step(old_freq as f64, d.freq_hz as f64, n).round() as i64,
            mean_step(f64::from(old_bw), f64::from(d.bw_hz), n).round() as i32,
        )
    };
    let flat = mean_step(f64::from(old_flat), f64::from(d.flatness_db), n) as f32;
    let peaky = mean_step(f64::from(old_peaky), f64::from(d.peakiness_db), n) as f32;
    let burst = mean_step(f64::from(old_burst), f64::from(d.burst_db), n) as f32;
    let block = i32::try_from(new_freq.div_euclid(BLOCK_HZ)).unwrap_or(0);
    let block_obs: f64 = sqlx::query_scalar(
        "SELECT obs_s FROM superhet.survey_blocks WHERE device = $1 AND block = $2",
    )
    .bind(device)
    .bind(block)
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or(0.0);
    let duty = if block_obs > 0.0 {
        ((old_hit + hit_s) / block_obs).min(1.0) as f32
    } else {
        d.occupancy
    };
    let mut c = classify(&Features {
        freq_hz: u64::try_from(new_freq).unwrap_or(0),
        bw_hz: u32::try_from(new_bw).unwrap_or(0),
        flatness_db: flat,
        peakiness_db: peaky,
        burst_db: burst,
        occupancy: duty,
        clipped: false,
    });
    if let Some(p) = probe.and_then(|t| serde_json::from_str::<Value>(&t).ok())
        && p["synced"] == true
    {
        apply_probe(
            &mut c,
            p["class"].as_str().unwrap_or(""),
            p["label"].as_str().unwrap_or(""),
            true,
            p["detail"].as_str().unwrap_or("decoder sync"),
        );
    }
    sqlx::query(
        "UPDATE superhet.survey_channels SET freq_hz = $2, bandwidth_hz = $3, \
            last_seen = to_timestamp($4::double precision / 1000.0), obs_count = obs_count + 1, \
            hit_s = hit_s + $5, hod_hit_s[$6::int + 1] = hod_hit_s[$6::int + 1] + $5, \
            dow_hit_s[$7::int + 1] = dow_hit_s[$7::int + 1] + $5, \
            peak_db = GREATEST(peak_db, $8::real), \
            level_hist[$9::int] = level_hist[$9::int] + 1, flatness_db = $10, peakiness_db = $11, \
            burst_db = $12, class = $13, label = $14, confidence = $15, \
            evidence = $16::text::jsonb, alternatives = $17::text::jsonb, \
            suggest = $18::text::jsonb \
         WHERE id = $1",
    )
    .bind(id)
    .bind(new_freq)
    .bind(new_bw)
    .bind(ts)
    .bind(hit_s)
    .bind(hod)
    .bind(dow)
    .bind(old_peak.max(d.peak_db))
    .bind(bucket)
    .bind(flat)
    .bind(peaky)
    .bind(burst)
    .bind(&c.class)
    .bind(&c.label)
    .bind(c.confidence)
    .bind(serde_json::to_string(&c.evidence).unwrap_or_else(|_| "[]".into()))
    .bind(serde_json::to_string(&c.alternatives).unwrap_or_else(|_| "[]".into()))
    .bind(serde_json::to_string(&c.suggest).unwrap_or_else(|_| "{}".into()))
    .execute(&mut **tx)
    .await?;
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
async fn insert_channel(
    tx: &mut Transaction<'_, Postgres>,
    device: &str,
    ts_ms: f64,
    hit_s: f64,
    hod: i32,
    dow: i32,
    bucket: i32,
    d: &superhet_survey::Detection,
    c: &Classification,
) -> Result<i64, Error> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO superhet.survey_channels (device, freq_hz, bandwidth_hz, first_seen, last_seen, \
            obs_count, hit_s, peak_db, flatness_db, peakiness_db, burst_db, class, label, \
            confidence, evidence, alternatives, suggest) \
         VALUES ($1, $2, $3, to_timestamp($4::double precision / 1000.0), \
            to_timestamp($4::double precision / 1000.0), 1, $5, $6, $7, $8, $9, $10, $11, $12, \
            $13::text::jsonb, $14::text::jsonb, $15::text::jsonb) RETURNING id",
    )
    .bind(device)
    .bind(i64::try_from(d.freq_hz).unwrap_or(0))
    .bind(i32::try_from(d.bw_hz).unwrap_or(i32::MAX))
    .bind(ts_ms)
    .bind(hit_s)
    .bind(d.peak_db)
    .bind(d.flatness_db)
    .bind(d.peakiness_db)
    .bind(d.burst_db)
    .bind(&c.class)
    .bind(&c.label)
    .bind(c.confidence)
    .bind(serde_json::to_string(&c.evidence).unwrap_or_else(|_| "[]".into()))
    .bind(serde_json::to_string(&c.alternatives).unwrap_or_else(|_| "[]".into()))
    .bind(serde_json::to_string(&c.suggest).unwrap_or_else(|_| "{}".into()))
    .fetch_one(&mut **tx)
    .await?;
    // The per-hour split and the level bucket of the first observation.
    sqlx::query(
        "UPDATE superhet.survey_channels SET hod_hit_s[$2::int + 1] = $4::double precision, \
            dow_hit_s[$3::int + 1] = $4::double precision, level_hist[$5::int] = 1 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(hod)
    .bind(dow)
    .bind(hit_s)
    .bind(bucket)
    .execute(&mut **tx)
    .await?;
    Ok(id)
}

/// Filter and paging of the channel list.
#[derive(Debug, Clone, Default)]
pub struct ChannelFilter {
    /// Lowest frequency, Hz.
    pub min_hz: Option<i64>,
    /// Highest frequency, Hz.
    pub max_hz: Option<i64>,
    /// Class ids.
    pub classes: Vec<String>,
    /// Lowest confidence, 0..=1.
    pub min_confidence: Option<f32>,
    /// Lowest occupancy, 0..=1.
    pub min_occupancy: Option<f32>,
    /// Last seen within this many seconds.
    pub seen_within_s: Option<i64>,
    /// Text in the label or class.
    pub query: Option<String>,
    /// Only channels a decoder probe confirmed (`Some(true)`) or not (`Some(false)`).
    pub confirmed: Option<bool>,
    /// `freq` (default), `last_seen`, `occupancy`, `level`, `confidence`.
    pub sort: String,
    /// Descending order.
    pub desc: bool,
    /// Page size.
    pub limit: i64,
    /// Rows to skip.
    pub offset: i64,
}

const CHANNEL_SELECT: &str = "SELECT c.id, c.freq_hz, c.bandwidth_hz, \
    (extract(epoch FROM c.first_seen) * 1000)::bigint AS first_seen_ms, \
    (extract(epoch FROM c.last_seen) * 1000)::bigint AS last_seen_ms, \
    c.obs_count, c.hit_s, c.hod_hit_s, c.dow_hit_s, c.peak_db, c.level_hist, \
    c.flatness_db, c.peakiness_db, c.burst_db, c.class, c.label, c.confidence, \
    c.evidence::text AS evidence, c.alternatives::text AS alternatives, \
    c.suggest::text AS suggest, c.probe::text AS probe, \
    COALESCE(c.probe->>'synced' = 'true', false) AS confirmed, \
    COALESCE(b.obs_s, 0) AS block_obs_s, b.obs_hod AS block_obs_hod, b.obs_dow AS block_obs_dow, \
    CASE WHEN COALESCE(b.obs_s, 0) > 0 THEN LEAST(1.0, c.hit_s / b.obs_s) ELSE 0 END AS occupancy \
    FROM superhet.survey_channels c \
    LEFT JOIN superhet.survey_blocks b \
      ON b.device = c.device AND b.block = (c.freq_hz / 1000000)::int";

fn median_db(hist: &[i32]) -> Option<f32> {
    let total: i64 = hist.iter().map(|&v| i64::from(v)).sum();
    if total == 0 {
        return None;
    }
    let mut acc = 0;
    for (i, &v) in hist.iter().enumerate() {
        acc += i64::from(v);
        if acc * 2 >= total {
            return Some(HIST_FLOOR_DB + (i as f32 + 0.5) * HIST_STEP_DB);
        }
    }
    None
}

fn ratio_hours(hit: &[f64], obs: &[f64]) -> Vec<Value> {
    hit.iter()
        .zip(obs.iter().chain(std::iter::repeat(&0.0)))
        .map(|(h, o)| {
            if *o > 0.0 {
                json!((h / o).min(1.0))
            } else {
                Value::Null
            }
        })
        .collect()
}

fn channel_json(row: &PgRow, detail: bool) -> Result<Value, sqlx::Error> {
    let text = |name: &str| -> Result<Value, sqlx::Error> {
        let t: String = row.try_get(name)?;
        Ok(serde_json::from_str(&t).unwrap_or(Value::Null))
    };
    let hist: Vec<i32> = row.try_get("level_hist")?;
    let mut v = json!({
        "id": row.try_get::<i64, _>("id")?,
        "freq_hz": row.try_get::<i64, _>("freq_hz")?,
        "bandwidth_hz": row.try_get::<i32, _>("bandwidth_hz")?,
        "first_seen_ms": row.try_get::<i64, _>("first_seen_ms")?,
        "last_seen_ms": row.try_get::<i64, _>("last_seen_ms")?,
        "observations": row.try_get::<i64, _>("obs_count")?,
        "occupancy": row.try_get::<f64, _>("occupancy")?,
        "observed_s": row.try_get::<f64, _>("block_obs_s")?,
        "active_s": row.try_get::<f64, _>("hit_s")?,
        "peak_db": row.try_get::<f32, _>("peak_db")?,
        "median_db": median_db(&hist),
        "class": row.try_get::<String, _>("class")?,
        "label": row.try_get::<String, _>("label")?,
        "confidence": row.try_get::<f32, _>("confidence")?,
        "suggest": text("suggest")?,
        "confirmed": row.try_get::<bool, _>("confirmed")?,
    });
    if detail {
        let hod: Vec<f64> = row.try_get("hod_hit_s")?;
        let dow: Vec<f64> = row.try_get("dow_hit_s")?;
        let obs_hod: Option<Vec<f64>> = row.try_get("block_obs_hod")?;
        let obs_dow: Option<Vec<f64>> = row.try_get("block_obs_dow")?;
        v["evidence"] = text("evidence")?;
        v["alternatives"] = text("alternatives")?;
        v["probe"] = row
            .try_get::<Option<String>, _>("probe")?
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        v["occupancy_by_hour"] = json!(ratio_hours(&hod, &obs_hod.unwrap_or_default()));
        v["occupancy_by_weekday"] = json!(ratio_hours(&dow, &obs_dow.unwrap_or_default()));
        v["shape"] = json!({
            "flatness_db": row.try_get::<f32, _>("flatness_db")?,
            "peakiness_db": row.try_get::<f32, _>("peakiness_db")?,
            "burst_db": row.try_get::<f32, _>("burst_db")?,
        });
    }
    Ok(v)
}

/// Channels matching `filter`, and how many match in total.
///
/// # Errors
/// Fails if the query fails.
pub async fn channels(
    pool: &PgPool,
    device: &str,
    filter: &ChannelFilter,
) -> Result<(Vec<Value>, i64), Error> {
    fn conditions(q: &mut QueryBuilder<Postgres>, device: &str, f: &ChannelFilter) {
        q.push(" WHERE c.device = ").push_bind(device.to_owned());
        if let Some(v) = f.min_hz {
            q.push(" AND c.freq_hz >= ").push_bind(v);
        }
        if let Some(v) = f.max_hz {
            q.push(" AND c.freq_hz <= ").push_bind(v);
        }
        if !f.classes.is_empty() {
            q.push(" AND c.class = ANY(")
                .push_bind(f.classes.clone())
                .push(")");
        }
        if let Some(v) = f.min_confidence {
            q.push(" AND c.confidence >= ").push_bind(v);
        }
        if let Some(v) = f.min_occupancy {
            q.push(" AND COALESCE(b.obs_s, 0) > 0 AND c.hit_s / b.obs_s >= ")
                .push_bind(f64::from(v));
        }
        if let Some(s) = f.seen_within_s {
            q.push(" AND c.last_seen >= now() - make_interval(secs => ")
                .push_bind(s as f64)
                .push(")");
        }
        if let Some(confirmed) = f.confirmed {
            q.push(" AND COALESCE(c.probe->>'synced' = 'true', false) = ")
                .push_bind(confirmed);
        }
        if let Some(text) = f.query.as_ref().filter(|t| !t.is_empty()) {
            let like = format!(
                "%{}%",
                text.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            q.push(" AND (c.label ILIKE ")
                .push_bind(like.clone())
                .push(" OR c.class ILIKE ")
                .push_bind(like)
                .push(")");
        }
    }
    let mut count = QueryBuilder::<Postgres>::new(
        "SELECT count(*) FROM superhet.survey_channels c \
         LEFT JOIN superhet.survey_blocks b \
           ON b.device = c.device AND b.block = (c.freq_hz / 1000000)::int",
    );
    conditions(&mut count, device, filter);
    let total: i64 = count.build_query_scalar().fetch_one(pool).await?;

    let mut q = QueryBuilder::<Postgres>::new(CHANNEL_SELECT);
    conditions(&mut q, device, filter);
    let column = match filter.sort.as_str() {
        "last_seen" => "c.last_seen",
        "occupancy" => "occupancy",
        "level" => "c.peak_db",
        "confidence" => "c.confidence",
        _ => "c.freq_hz",
    };
    q.push(" ORDER BY ").push(column);
    q.push(if filter.desc { " DESC" } else { " ASC" });
    q.push(", c.freq_hz ASC, c.id ASC LIMIT ")
        .push_bind(filter.limit.clamp(1, 5000))
        .push(" OFFSET ")
        .push_bind(filter.offset.max(0));
    let rows = q.build().fetch_all(pool).await?;
    let list = rows
        .iter()
        .map(|r| channel_json(r, false))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((list, total))
}

/// Oldest "last seen" that still counts as "went silent".
fn silent_after(since_ms: i64, now_ms: i64) -> i64 {
    let period = now_ms.saturating_sub(since_ms).max(0);
    since_ms.saturating_sub(period.saturating_mul(3).max(86_400_000))
}

/// Channels that appeared and channels that went quiet since `since_ms`, for the "what changed"
/// view.
///
/// New: first seen at or after `since_ms`. Gone silent: last seen before `since_ms`, but recently
/// (within three times the asked period, at least a day, so long-dead channels do not pile up),
/// although a hop covering it had a complete long dwell since then, so the silence was observed
/// and is not just a gap in the survey. At most `limit` rows each,
/// newest change first.
///
/// # Errors
/// Fails if a query fails.
pub async fn changes(
    pool: &PgPool,
    device: &str,
    since_ms: i64,
    now_ms: i64,
    limit: i64,
) -> Result<(Vec<Value>, Vec<Value>), Error> {
    let limit = limit.clamp(1, 1000);
    let sql = format!(
        "{CHANNEL_SELECT} WHERE c.device = $1 \
           AND c.first_seen >= to_timestamp($2::double precision / 1000.0) \
         ORDER BY c.first_seen DESC, c.id DESC LIMIT $3"
    );
    let new = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(device)
        .bind(since_ms as f64)
        .bind(limit)
        .fetch_all(pool)
        .await?;
    let sql = format!(
        "{CHANNEL_SELECT} WHERE c.device = $1 \
           AND c.first_seen < to_timestamp($2::double precision / 1000.0) \
           AND c.last_seen < to_timestamp($2::double precision / 1000.0) \
           AND c.last_seen >= to_timestamp($4::double precision / 1000.0) \
           AND EXISTS (SELECT 1 FROM superhet.survey_hops h \
                       WHERE h.device = c.device AND c.freq_hz BETWEEN h.lo_hz AND h.hi_hz \
                         AND h.last_full_watch >= to_timestamp($2::double precision / 1000.0)) \
         ORDER BY c.last_seen DESC, c.id DESC LIMIT $3"
    );
    let silent = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(device)
        .bind(since_ms as f64)
        .bind(limit)
        .bind(silent_after(since_ms, now_ms) as f64)
        .fetch_all(pool)
        .await?;
    let json = |rows: &[PgRow]| {
        rows.iter()
            .map(|r| channel_json(r, false))
            .collect::<Result<Vec<_>, _>>()
    };
    Ok((json(&new)?, json(&silent)?))
}

/// One channel with its per-hour and per-weekday occupancy and its evidence.
///
/// # Errors
/// Fails if the query fails.
pub async fn channel(pool: &PgPool, device: &str, id: i64) -> Result<Option<Value>, Error> {
    let sql = format!("{CHANNEL_SELECT} WHERE c.device = $1 AND c.id = $2");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(device)
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| channel_json(&r, true)).transpose()?)
}

/// Record the outcome of a decoder sync probe for a channel (never message content). A synced
/// probe lifts the classification; the outcome is kept so later reclassifications honour it.
///
/// # Errors
/// Fails if the query fails.
pub async fn record_probe(
    pool: &PgPool,
    device: &str,
    id: i64,
    class: &str,
    label: &str,
    synced: bool,
    detail: &str,
) -> Result<bool, Error> {
    let mut tx = pool.begin().await?;
    let found = record_probe_tx(&mut tx, device, id, class, label, synced, detail).await?;
    tx.commit().await?;
    Ok(found)
}

/// [`record_probe`] inside a transaction. A failed probe never replaces a confirmation: silence
/// in 20 s is no proof against an earlier sync.
async fn record_probe_tx(
    tx: &mut Transaction<'_, Postgres>,
    device: &str,
    id: i64,
    class: &str,
    label: &str,
    synced: bool,
    detail: &str,
) -> Result<bool, Error> {
    let row = sqlx::query(
        "SELECT class, label, confidence, evidence::text AS evidence, \
                alternatives::text AS alternatives, suggest::text AS suggest, \
                probe::text AS probe \
         FROM superhet.survey_channels WHERE device = $1 AND id = $2 FOR UPDATE",
    )
    .bind(device)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(false);
    };
    let earlier: Option<String> = row.try_get("probe")?;
    let confirmed = earlier
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|p| p["synced"] == true);
    if confirmed && !synced {
        return Ok(true);
    }
    let parse = |name: &str| -> Value {
        let t: String = row.try_get(name).unwrap_or_default();
        serde_json::from_str(&t).unwrap_or(Value::Null)
    };
    let mut c = Classification {
        class: row.try_get("class")?,
        label: row.try_get("label")?,
        confidence: row.try_get("confidence")?,
        evidence: serde_json::from_value(parse("evidence")).unwrap_or_default(),
        alternatives: serde_json::from_value(parse("alternatives")).unwrap_or_default(),
        suggest: serde_json::from_value(parse("suggest")).unwrap_or(
            superhet_survey::classify::Suggest {
                mode: None,
                bandwidth_hz: None,
                plugin_id: None,
            },
        ),
    };
    apply_probe(&mut c, class, label, synced, detail);
    sqlx::query(
        "UPDATE superhet.survey_channels SET class = $3, label = $4, confidence = $5, \
            evidence = $6::text::jsonb, alternatives = $7::text::jsonb, probe = $8::text::jsonb \
         WHERE device = $1 AND id = $2",
    )
    .bind(device)
    .bind(id)
    .bind(&c.class)
    .bind(&c.label)
    .bind(c.confidence)
    .bind(serde_json::to_string(&c.evidence).unwrap_or_else(|_| "[]".into()))
    .bind(serde_json::to_string(&c.alternatives).unwrap_or_else(|_| "[]".into()))
    .bind(json!({"class": class, "label": label, "synced": synced, "detail": detail}).to_string())
    .execute(&mut **tx)
    .await?;
    Ok(true)
}

/// The hops of a device with how long each was observed and when last watched.
///
/// # Errors
/// Fails if the query fails.
pub async fn hops(pool: &PgPool, device: &str) -> Result<Vec<Value>, Error> {
    let rows = sqlx::query(
        "SELECT center_hz, lo_hz, hi_hz, discovery_s, watched_s, passes, detections, \
                (extract(epoch FROM last_observed) * 1000)::bigint AS last_observed_ms, \
                (extract(epoch FROM last_watched) * 1000)::bigint AS last_watched_ms \
         FROM superhet.survey_hops WHERE device = $1 ORDER BY center_hz",
    )
    .bind(device)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(json!({
                "center_hz": r.try_get::<i64, _>("center_hz")?,
                "lo_hz": r.try_get::<i64, _>("lo_hz")?,
                "hi_hz": r.try_get::<i64, _>("hi_hz")?,
                "discovery_s": r.try_get::<f64, _>("discovery_s")?,
                "watched_s": r.try_get::<f64, _>("watched_s")?,
                "passes": r.try_get::<i32, _>("passes")?,
                "detections": r.try_get::<i64, _>("detections")?,
                "last_observed_ms": r.try_get::<Option<i64>, _>("last_observed_ms")?,
                "last_watched_ms": r.try_get::<Option<i64>, _>("last_watched_ms")?,
            }))
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(Error::from)
}

/// Heat map rows for `[from_hz, to_hz]` over the last `hours` hours: per hour and cell the
/// activity share (active seconds over observed seconds of the cell's block) and the peak level.
/// Cells without observation in an hour are absent.
///
/// # Errors
/// Fails if the query fails.
pub async fn heatmap(
    pool: &PgPool,
    device: &str,
    from_hz: i64,
    to_hz: i64,
    hours: i64,
) -> Result<Vec<Value>, Error> {
    let rows = sqlx::query(
        "SELECT (extract(epoch FROM h.hour) * 1000)::bigint AS hour_ms, h.cell, \
                LEAST(1.0, h.hit_s / NULLIF(cv.obs_s, 0)) AS share, h.max_db \
         FROM superhet.survey_heat h \
         JOIN superhet.survey_coverage cv ON cv.device = h.device AND cv.hour = h.hour \
              AND cv.block = ((h.cell::bigint * $5::bigint) / 1000000)::int \
         WHERE h.device = $1 AND h.cell BETWEEN $2 AND $3 \
           AND h.hour >= now() - make_interval(hours => $4::int) \
         ORDER BY h.hour, h.cell",
    )
    .bind(device)
    .bind(from_hz.div_euclid(CELL_HZ))
    .bind(to_hz.div_euclid(CELL_HZ))
    .bind(i32::try_from(hours.clamp(1, 24 * 90)).unwrap_or(24))
    .bind(CELL_HZ)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(json!({
                "hour_ms": r.try_get::<i64, _>("hour_ms")?,
                "cell": r.try_get::<i32, _>("cell")?,
                "share": r.try_get::<Option<f64>, _>("share")?.unwrap_or(0.0),
                "max_db": r.try_get::<f32, _>("max_db")?,
            }))
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(Error::from)
}

/// Delete heat map and coverage rows older than `days`; returns the rows removed.
///
/// # Errors
/// Fails if a query fails.
pub async fn prune(pool: &PgPool, days: i64) -> Result<u64, Error> {
    let a = sqlx::query(
        "DELETE FROM superhet.survey_heat WHERE hour < now() - make_interval(days => $1::int)",
    )
    .bind(i32::try_from(days.clamp(1, 36_500)).unwrap_or(30))
    .execute(pool)
    .await?;
    let b = sqlx::query(
        "DELETE FROM superhet.survey_coverage WHERE hour < now() - make_interval(days => $1::int)",
    )
    .bind(i32::try_from(days.clamp(1, 36_500)).unwrap_or(30))
    .execute(pool)
    .await?;
    Ok(a.rows_affected() + b.rows_affected())
}

/// Forget everything the survey stored for a device (settings stay).
///
/// # Errors
/// Fails if a query fails.
pub async fn clear(pool: &PgPool, device: &str) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    for table in [
        "survey_channels",
        "survey_blocks",
        "survey_heat",
        "survey_coverage",
        "survey_hops",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM superhet.{table} WHERE device = $1"
        )))
        .bind(device)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Delete one channel.
///
/// # Errors
/// Fails if the query fails.
pub async fn delete_channel(pool: &PgPool, device: &str, id: i64) -> Result<bool, Error> {
    let r = sqlx::query("DELETE FROM superhet.survey_channels WHERE device = $1 AND id = $2")
        .bind(device)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}
