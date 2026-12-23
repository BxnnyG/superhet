//! "Seen before" for AIS vessels (ADR-0038): when a vessel was first and last heard, how often and
//! under which names, read from the decoder history of the AIS plugin.

use sqlx::Row;

use crate::{Error, PgPool};

/// Plugin id the AIS history rows carry in `decoder_events.source`.
const PLUGIN_ID: &str = "org.superhet.decoder.ais";
/// Names listed in a vessel's history at most.
const HISTORY_NAMES: i64 = 8;

/// One name a vessel was heard under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenName {
    pub name: String,
    pub events: i64,
    pub last_ms: i64,
}

/// What the decoder history knows about one vessel ("seen before").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VesselHistory {
    /// History events (rationed: at most one per vessel per `event_interval_s`, plus news).
    pub events: i64,
    /// Distinct UTC days with at least one event.
    pub days: i64,
    pub first_ms: i64,
    pub last_ms: i64,
    /// Newest name first.
    pub names: Vec<SeenName>,
}

/// The history of one vessel (MMSI), ignoring events of the devices in `exclude_devices`.
/// `None` when it never appeared.
///
/// # Errors
/// Fails if a query fails.
pub async fn vessel_history(
    pool: &PgPool,
    mmsi: u32,
    exclude_devices: &[String],
) -> Result<Option<VesselHistory>, Error> {
    let key = mmsi.to_string();
    let totals = sqlx::query(
        "SELECT count(*) AS events, \
                count(DISTINCT (ts AT TIME ZONE 'UTC')::date) AS days, \
                floor(extract(epoch FROM min(ts)) * 1000)::bigint AS first_ms, \
                floor(extract(epoch FROM max(ts)) * 1000)::bigint AS last_ms \
         FROM superhet.decoder_events \
         WHERE source = $1 AND kind = 'ais.vessel' AND meta->'data'->>'mmsi' = $2 \
           AND NOT (device = ANY($3))",
    )
    .bind(PLUGIN_ID)
    .bind(&key)
    .bind(exclude_devices)
    .fetch_one(pool)
    .await?;
    let events: i64 = totals.try_get("events")?;
    if events == 0 {
        return Ok(None);
    }
    let rows = sqlx::query(
        "SELECT meta->'data'->>'name' AS name, count(*) AS events, \
                floor(extract(epoch FROM max(ts)) * 1000)::bigint AS last_ms \
         FROM superhet.decoder_events \
         WHERE source = $1 AND kind = 'ais.vessel' AND meta->'data'->>'mmsi' = $2 \
           AND NOT (device = ANY($3)) AND meta->'data'->>'name' IS NOT NULL \
         GROUP BY 1 ORDER BY max(ts) DESC LIMIT $4",
    )
    .bind(PLUGIN_ID)
    .bind(&key)
    .bind(exclude_devices)
    .bind(HISTORY_NAMES)
    .fetch_all(pool)
    .await?;
    let names = rows
        .iter()
        .map(|r| {
            Ok(SeenName {
                name: r.try_get("name")?,
                events: r.try_get("events")?,
                last_ms: r.try_get("last_ms")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()?;
    Ok(Some(VesselHistory {
        events,
        days: totals.try_get("days")?,
        first_ms: totals.try_get("first_ms")?,
        last_ms: totals.try_get("last_ms")?,
        names,
    }))
}
