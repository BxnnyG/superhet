//! The admin view of the decoder history (ADR-0035): the same `decoder_events` table the worker
//! fills, read with more filters than the per-user list, in either direction, with totals and in
//! pages that never use `OFFSET` (keyset on `(ts, id)`), so a history of millions of rows costs
//! the same per page as a small one. Exports walk these pages, so their memory use does not grow
//! with the number of rows.

use serde_json::Value;
use sqlx::Row;

use crate::decoder_events::{COLUMNS, Event, event, ts_of};
use crate::{Error, PgPool};

/// Keys inside `meta.data` that identify the sender, receiver or subject of an event across the
/// plugins: POCSAG/FLEX `address` and `capcode`, APRS `source`/`dest`/`addressee`, AIS `mmsi`,
/// ADS-B `icao`, ACARS/VDL2 `tail` and `flight`, ham-radio `callsign`/`to`, DMR/TETRA/M17
/// `src`/`dst`/`call`/`ssi`, rtl_433 `model`/`id`.
pub const IDENTIFIER_KEYS: [&str; 17] = [
    "address",
    "capcode",
    "callsign",
    "call",
    "icao",
    "mmsi",
    "source",
    "dest",
    "addressee",
    "src",
    "dst",
    "to",
    "tail",
    "flight",
    "ssi",
    "model",
    "id",
];

/// What to look at. Empty fields do not filter.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Only these event types (empty = all).
    pub kinds: Vec<String>,
    /// Only this source (`core` or a plugin id).
    pub source: Option<String>,
    /// Only this device.
    pub device: Option<String>,
    /// Only this VFO.
    pub vfo: Option<i32>,
    /// Events at or after this time, Unix milliseconds.
    pub from_ms: Option<i64>,
    /// Events before this time, Unix milliseconds.
    pub to_ms: Option<i64>,
    /// Tuned frequency at least this, Hz.
    pub freq_min_hz: Option<i64>,
    /// Tuned frequency at most this, Hz.
    pub freq_max_hz: Option<i64>,
    /// Case-insensitive substring of the message (`value`).
    pub search: Option<String>,
    /// Case-insensitive exact match of an address, callsign, ICAO, MMSI ... in
    /// [`IDENTIFIER_KEYS`].
    pub identifier: Option<String>,
}

/// Sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    /// Newest first.
    #[default]
    Newest,
    /// Oldest first (chronological, the natural order of an export).
    Oldest,
}

/// The shared `WHERE` clause; parameters `$1..=$11` are bound by [`bind`] and [`keys`].
const WHERE: &str = "(cardinality($1::text[]) = 0 OR kind = ANY($1)) \
    AND ($2::text IS NULL OR source = $2) \
    AND ($3::text IS NULL OR device = $3) \
    AND ($4::integer IS NULL OR vfo = $4) \
    AND ($5::bigint IS NULL OR ts >= FROM_MS) \
    AND ($6::bigint IS NULL OR ts < TO_MS) \
    AND ($7::bigint IS NULL OR freq_hz >= $7) \
    AND ($8::bigint IS NULL OR freq_hz <= $8) \
    AND ($9::text IS NULL OR strpos(lower(value), lower($9)) > 0) \
    AND ($10::text IS NULL OR EXISTS ( \
        SELECT 1 FROM unnest($11::text[]) AS k \
        WHERE lower(meta->'data'->>k) = lower($10)))";

fn where_clause() -> String {
    WHERE
        .replace("FROM_MS", &ts_of("$5"))
        .replace("TO_MS", &ts_of("$6"))
}

type Query<'q> = sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>;

fn bind<'q>(query: Query<'q>, f: &'q Filter) -> Query<'q> {
    query
        .bind(&f.kinds)
        .bind(&f.source)
        .bind(&f.device)
        .bind(f.vfo)
        .bind(f.from_ms)
        .bind(f.to_ms)
        .bind(f.freq_min_hz)
        .bind(f.freq_max_hz)
        .bind(&f.search)
        .bind(&f.identifier)
        .bind(
            IDENTIFIER_KEYS
                .iter()
                .map(|k| (*k).to_owned())
                .collect::<Vec<_>>(),
        )
}

/// One page of events in `order`, starting after `after` (the `(ts_ms, id)` of the last row of the
/// previous page). Rows with the same millisecond are ordered by id, so the pages neither skip
/// nor repeat a row.
///
/// # Errors
/// Fails if the query fails.
pub async fn page(
    pool: &PgPool,
    filter: &Filter,
    order: Order,
    after: Option<(i64, i64)>,
    limit: i64,
) -> Result<Vec<Event>, Error> {
    let (cmp, dir) = match order {
        Order::Newest => ("<", "DESC"),
        Order::Oldest => (">", "ASC"),
    };
    let sql = format!(
        "SELECT {COLUMNS} FROM superhet.decoder_events \
         WHERE {} AND ($12::bigint IS NULL OR (ts, id) {cmp} ({}, $13::bigint)) \
         ORDER BY ts {dir}, id {dir} LIMIT $14",
        where_clause(),
        ts_of("$12"),
    );
    // Planned for the actual values (not as a generic plan), so the filters that are set pick
    // their index.
    let query = bind(
        sqlx::query(sqlx::AssertSqlSafe(sql)).persistent(false),
        filter,
    )
    .bind(after.map(|(ts, _)| ts))
    .bind(after.map_or(0, |(_, id)| id))
    .bind(limit.clamp(1, 10_000));
    let rows = query.fetch_all(pool).await?;
    Ok(rows.iter().map(event).collect::<Result<_, _>>()?)
}

/// Count and per-source / per-day totals of the events a filter matches.
#[derive(Debug, Clone, Default)]
pub struct Totals {
    /// All matching events.
    pub total: i64,
    /// `(source, count, first_ms, last_ms)`, the busiest source first.
    pub by_source: Vec<(String, i64, i64, i64)>,
    /// `(day "YYYY-MM-DD" UTC, source, count)`, newest day first, at most [`MAX_DAY_ROWS`].
    pub by_day: Vec<(String, String, i64)>,
}

/// Most `(day, source)` rows of [`Totals::by_day`].
pub const MAX_DAY_ROWS: i64 = 2000;

/// Totals of the events a filter matches.
///
/// # Errors
/// Fails if a query fails.
pub async fn totals(pool: &PgPool, filter: &Filter) -> Result<Totals, Error> {
    let w = where_clause();
    let by_source = format!(
        "SELECT source, count(*)::bigint AS n, \
                floor(extract(epoch FROM min(ts)) * 1000)::bigint AS first_ms, \
                floor(extract(epoch FROM max(ts)) * 1000)::bigint AS last_ms \
         FROM superhet.decoder_events WHERE {w} GROUP BY source ORDER BY n DESC, source"
    );
    let rows = bind(
        sqlx::query(sqlx::AssertSqlSafe(by_source)).persistent(false),
        filter,
    )
    .fetch_all(pool)
    .await?;
    let mut totals = Totals::default();
    for row in &rows {
        let n: i64 = row.try_get("n")?;
        totals.total += n;
        totals.by_source.push((
            row.try_get("source")?,
            n,
            row.try_get("first_ms")?,
            row.try_get("last_ms")?,
        ));
    }
    let by_day = format!(
        "SELECT to_char(ts AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS day, source, count(*)::bigint AS n \
         FROM superhet.decoder_events WHERE {w} \
         GROUP BY 1, 2 ORDER BY 1 DESC, n DESC, 2 LIMIT {MAX_DAY_ROWS}"
    );
    let rows = bind(
        sqlx::query(sqlx::AssertSqlSafe(by_day)).persistent(false),
        filter,
    )
    .fetch_all(pool)
    .await?;
    for row in &rows {
        totals.by_day.push((
            row.try_get("day")?,
            row.try_get("source")?,
            row.try_get("n")?,
        ));
    }
    Ok(totals)
}

/// What the table holds and how much room it takes.
#[derive(Debug, Clone, Default)]
pub struct Overview {
    /// All rows.
    pub rows: i64,
    /// Oldest event time, Unix milliseconds.
    pub oldest_ms: Option<i64>,
    /// Newest event time, Unix milliseconds.
    pub newest_ms: Option<i64>,
    /// Table, indexes and TOAST on disk, bytes.
    pub storage_bytes: i64,
    /// `(source, count)`, busiest first.
    pub sources: Vec<(String, i64)>,
    /// `(device, count)`, busiest first.
    pub devices: Vec<(String, i64)>,
    /// `(kind, count)`, busiest first.
    pub kinds: Vec<(String, i64)>,
}

async fn counts(pool: &PgPool, column: &str) -> Result<Vec<(String, i64)>, Error> {
    let sql = format!(
        "SELECT {column} AS k, count(*)::bigint AS n FROM superhet.decoder_events \
         GROUP BY 1 ORDER BY n DESC, 1 LIMIT 500"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_all(pool)
        .await?;
    Ok(rows
        .iter()
        .map(|r| Ok((r.try_get("k")?, r.try_get("n")?)))
        .collect::<Result<_, sqlx::Error>>()?)
}

/// Row count, time span, disk use and the sources, devices and event types present.
///
/// # Errors
/// Fails if a query fails.
pub async fn overview(pool: &PgPool) -> Result<Overview, Error> {
    let row = sqlx::query(
        "SELECT count(*)::bigint AS n, \
                floor(extract(epoch FROM min(ts)) * 1000)::bigint AS oldest, \
                floor(extract(epoch FROM max(ts)) * 1000)::bigint AS newest, \
                pg_total_relation_size('superhet.decoder_events')::bigint AS bytes \
         FROM superhet.decoder_events",
    )
    .fetch_one(pool)
    .await?;
    Ok(Overview {
        rows: row.try_get("n")?,
        oldest_ms: row.try_get("oldest")?,
        newest_ms: row.try_get("newest")?,
        storage_bytes: row.try_get("bytes")?,
        sources: counts(pool, "source").await?,
        devices: counts(pool, "device").await?,
        kinds: counts(pool, "kind").await?,
    })
}

/// One event by id (the raw JSON of the detail view).
///
/// # Errors
/// Fails if the query fails.
pub async fn get(pool: &PgPool, id: i64) -> Result<Option<Event>, Error> {
    let sql = format!("SELECT {COLUMNS} FROM superhet.decoder_events WHERE id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.as_ref().map(event).transpose()?)
}

/// `settings` key under which the worker reports the retention it prunes by.
pub const RETENTION_KEY: &str = "decoder_history_retention";

/// Record the retention the worker prunes by, for the admin page.
///
/// # Errors
/// Fails if the query fails.
pub async fn report_retention(pool: &PgPool, days: u32, max_rows: i64) -> Result<(), Error> {
    let doc = serde_json::json!({"days": days, "max_rows": max_rows});
    crate::settings::put(pool, RETENTION_KEY, &doc, "worker").await
}

/// The retention the worker reported, `(days, max_rows)`; `None` before its first start.
///
/// # Errors
/// Fails if the query fails.
pub async fn retention(pool: &PgPool) -> Result<Option<(u32, i64)>, Error> {
    let doc = crate::settings::get(pool, RETENTION_KEY).await?;
    Ok(doc.and_then(|v: Value| {
        Some((
            u32::try_from(v.get("days")?.as_u64()?).ok()?,
            v.get("max_rows")?.as_i64()?,
        ))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_clause_binds_every_filter() {
        let w = where_clause();
        for n in 1..=11 {
            assert!(w.contains(&format!("${n}")), "${n}");
        }
        assert!(!w.contains("FROM_MS") && !w.contains("TO_MS"));
    }
}
