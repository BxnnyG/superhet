# ADR-0035: Admin decoder history with streaming export, and scheduled aircraft database updates

**Status:** accepted (2026-12-09)

## Context

1. A decoder (say POCSAG) can run for days. The worker stores every event it publishes
   (`decoder_events`, retention `SUPERHET_EVENT_RETENTION_DAYS`), but a user only sees the newest
   few hundred of the devices they may watch, with a handful of filters and a capped CSV export.
   The admin needs to see and export everything that was received and stored, for all plugins and
   devices, without a second copy of the data.
2. The ADS-B aircraft database (ADR-0026) is replaced only when an admin presses Download. It goes
   stale.

## Decision

### Decoder history

- **One store.** The admin page reads `superhet.decoder_events`, the table the worker fills. No new
  table, no duplicate write path. A new `superhet_db::decoder_history` module has the admin
  queries; the routes live in `superhet-api` under `/api/v1/admin/decoder-history` and are
  admin-only through `access::RULES` (the role matrix test requires an entry for every route, and
  every `/admin/` route to be admin-only). They are not limited to the devices a user may see,
  because only admins reach them.
- **Keyset pagination**, never `OFFSET`: `(ts, id)` cursor, newest or oldest first, planned per
  request (`persistent(false)`) so the optional filters pick their index. Migration 0023 adds
  `(device, ts DESC, id DESC)`; the time, plugin and event type indexes exist.
- **Filters:** time range, plugin (`source`), event type, device, VFO, frequency range, message
  text, and one identifier field matched exactly against the keys plugins use for addresses and
  names inside `meta.data` (POCSAG `address` / `capcode`, APRS `source`, AIS `mmsi`, ADS-B `icao`,
  ...). A fixed key list instead of "any JSON key" keeps `id=7` from matching a `snr` of 7.
- **Totals** per plugin and per UTC day for the same filter, an overview (rows, span, disk use,
  plugins, devices, event types) and a detail view with the raw JSON (`meta` holds the plugin's
  complete event; `value` is only the 256-character summary).
- **Export streams.** The server reads 1,000 rows per query by keyset and sends each page before
  reading the next: constant memory for any row count, no connection held between pages, and a
  read failure aborts the connection instead of ending a file early. CSV follows RFC 4180, has an
  optional UTF-8 BOM and a semicolon delimiter for comma-decimal Excel locales, and defuses cells
  starting with `=`, `+`, `-`, `@`, tab or CR with a leading apostrophe (the data is received over
  the air, so anybody can send it). JSON Lines carries the full event. Two exports at a time.
  Each export is audit-logged when it starts (with the filter) and when it ends (rows, complete).
  A test exports 300,000 rows and asserts that the server's peak memory does not grow with the
  download.
- **Retention stays an environment variable.** It was never a database setting, and making it one
  would let an admin shorten it from a browser tab and delete data irreversibly at the next prune.
  The worker reports the value it prunes by at start (`settings` key
  `decoder_history_retention`), the page shows it with the stored size and says where to change
  it. The 2,000,000-row safety cap stays.

### Aircraft database updates

- **Frequency from the source's terms.** The Mictronics repository states "File update once per
  week". The schedule is therefore **off / weekly / monthly** (no daily). Weekly is the default,
  but only once the admin has downloaded the database; a fresh install fetches nothing on its
  own, so the privacy statement of ADR-0026 (nothing leaves the server unless an admin asked)
  holds. A database imported from a file is never replaced behind the admin's back.
- **Conditional requests.** The download keeps `ETag` and `Last-Modified` and sends
  `If-None-Match` / `If-Modified-Since`; `304` means no import and a few hundred bytes of traffic.
- **Jitter and backoff.** A check is due one interval after the last one plus up to 6 hours of
  random jitter; failures retry after 1 h, 2 h, 4 h ... capped at 1 day and at the interval.
- **A failure changes nothing.** The new archive is fetched into a temporary file, parsed, imported
  in one transaction and only then promoted over the kept archive. The same change applies to the
  manual download.
- **Where it runs:** in `superhet-api`, because the download, parser and import already live there
  (the worker would need all of them). The schedule is two `settings` documents
  (`adsb_aircraft_db_auto`, `adsb_aircraft_db_auto_state`), so it survives restarts; the API is a
  single instance, and a running manual import blocks a scheduled one and vice versa. Scheduled
  runs are audit-logged with the actor `system`. The admin card shows mode, next check, last
  result and, after failures, how many in a row.

## Consequences

- Admins can answer "what was received on day X on device Y" and hand the answer over as a file.
  The history is only as long as the retention allows; the page says so and where to change it.
- Text, identifier and frequency filters scan the rows the time, plugin and device filters leave;
  that is fine for an admin tool but not a search engine. A trigram index could be added if
  histories of tens of millions of rows become real.
- Exports of personal data (pager messages, callsigns) are an admin action with an audit trail;
  the admin is responsible for what they do with them (`docs/plugins-decoders.md`).
- The aircraft database stays current without a click, at a rate the source's maintainers asked for
  and with the cheapest possible request.
