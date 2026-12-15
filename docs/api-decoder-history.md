# Admin decoder history

Everything the decoders received and stored, for admins: **Admin, Decoder history**
(`/admin/decoder-history`). It reads the same table as the per-user history
(`docs/api-decoder-events.md`, written by `superhet-worker`); there is no second store. The
per-user list shows a user the newest events of the devices they may see; this page shows all
of it, for all devices, with more filters, totals and exports (ADR-0035).

Example: a POCSAG decoder has run for five days. A session shows the last 100 messages; here the
admin sees every stored message (which device and VFO, which frequency, which plugin, when),
filters by capcode or text, and exports the lot.

Admin only. Routes are under `/api/v1/admin/decoder-history`; everything under `/admin/` needs
the `admin` role (`access::RULES`). Without a database: `503 {"error":"unavailable"}`.

## What is stored, and for how long

One row per event: time (millisecond precision), device, VFO (absent for plugin instances without
one), the VFO's frequency at that time, plugin id (`source`; `core` for the built-in DTMF / CTCSS /
RDS detectors), event type (`kind`, e.g. `pocsag.message`), a one-line `value` (the message,
at most 256 characters), and `meta`: the plugin's complete event (`instance`, `ts`, `data`), so the
full message and every field the plugin reported are in the raw JSON.

**Retention is an environment variable, not a database setting:** `SUPERHET_EVENT_RETENTION_DAYS`
on `superhet-worker` (default 30, `0` keeps everything). The worker prunes at start and hourly and
never keeps more than 2,000,000 rows (the oldest go first). To keep a longer history, raise the
variable in `.env` and restart the worker; to keep specific events for good, export them. The page
shows the value the worker reported at start (`settings` key `decoder_history_retention`), the
stored row count, the time span covered and the disk use of table and indexes.

## Filters (query parameters, all optional)

| Parameter | Meaning |
| --- | --- |
| `from`, `to` | Unix ms, `from` inclusive, `to` exclusive |
| `source` | plugin id or `core` |
| `kind` | comma list of event types (`pocsag.message,dtmf`) |
| `dev`, `vfo` | device id, VFO number |
| `freq_min`, `freq_max` | tuned frequency range, Hz, inclusive |
| `q` | case-insensitive substring of the message (`value`, max 128 characters) |
| `id` | an address, callsign, ICAO address, MMSI ..., exact and case-insensitive; matched against these keys of the event's `data`: `address`, `capcode`, `callsign`, `call`, `icao`, `mmsi`, `source`, `dest`, `addressee`, `src`, `dst`, `to`, `tail`, `flight`, `ssi`, `model`, `id` (numbers match their decimal text) |
| `order` | `newest` (list default) or `oldest` (export default) |

Unknown parameters and invalid values are `400 {"error":"invalid"}`.

## Routes

`GET /api/v1/admin/decoder-history` – one page. Adds `limit` (1..=1000, default 100) and `cursor`
(the previous `next_cursor`). Response `{"v":1,"events":[Event...],"next_cursor":null|"<ts_ms>.<id>"}`.
Event as in `docs/api-decoder-events.md` plus `time` (ISO 8601 UTC). Pages are **keyset** pages on
`(ts, id)`, never `OFFSET`: a page costs the same however deep it is, and rows with the same
millisecond are neither skipped nor repeated.

`GET /api/v1/admin/decoder-history/stats` – totals for the filter (paging parameters ignored):
`{"v":1,"total":n,"by_source":[{"source","count","first_ms","last_ms"}],"by_day":[{"day":"YYYY-MM-DD","source","count"}]}`;
days are UTC, newest first, at most 2,000 day/source rows.

`GET /api/v1/admin/decoder-history/overview` – `{"v":1,"rows","oldest_ms","newest_ms","storage_bytes",
"sources":[{"source","count"}],"devices":[{"device","count"}],"kinds":[{"kind","count"}],
"retention":null|{"days","max_rows","env"}}` (the lists feed the filter drop-downs; `retention` is
`null` until the worker has started once).

`GET /api/v1/admin/decoder-history/{id}` – one event, `{"v":1,"event":Event}`; `404` if it has been
pruned.

## Export

`GET /api/v1/admin/decoder-history/export.csv` and `.../export.jsonl` take the same filters as the
list (not `limit` / `cursor`) and export **exactly that filter**. The response is streamed: the
server reads 1,000 rows at a time by keyset and writes them out before reading the next page, so a
five-day, million-row export needs the same memory as a small one (the test
`export_memory_does_not_grow_with_the_row_count` exports 300,000 rows, 180 MB, and checks that the
server process's peak memory stays flat). No row limit other than what is stored. Two exports run
at a time (`409 {"error":"busy"}` beyond that). A database failure half-way aborts the connection,
so a truncated download is an error in the browser, never a silently short file.

- **CSV** (`text/csv; charset=utf-8`, RFC 4180: CRLF line ends, cells with the delimiter, a quote
  or a line break are quoted, quotes doubled, line breaks inside a cell kept). Columns:
  `time,ts_ms,id,device,vfo,freq_hz,source,kind,mode,message,data` (`data` is the raw event JSON).
  Parameters: `bom=1` writes a UTF-8 byte order mark (Excel then reads umlauts correctly),
  `delimiter=comma|semicolon` (semicolon for Excel with a German or other comma-decimal locale).
  **Formula injection:** any text cell that starts with `=`, `+`, `-`, `@`, tab or CR gets a
  leading `'`, because the content comes from the air and anybody can transmit it. Numeric
  columns are never touched.
- **JSON Lines** (`application/x-ndjson`): one event per line, the list's event object including
  `time` and the full `meta`.
- Headers: `Content-Disposition: attachment; filename="superhet-decoder-history-<UTC time>.csv|jsonl"`,
  `Cache-Control: no-store`, `X-Accel-Buffering: no` (so a reverse proxy does not buffer it).

Each export is audit-logged twice (`docs/api-audit.md`): `decoder_history.export` when it starts
(format, order, BOM, the filters) and `decoder_history.export.finished` when the stream ends, with
the number of rows written and `complete` (`false` if the client went away or a read failed).

## Indexes

Time, plugin and event type use the indexes of migrations 0006 and 0009; migration 0023 adds
`(device, ts DESC, id DESC)` for the device filter. Message text, `id` and frequency filters scan
the rows the other filters leave, which is fine for an admin page; narrow the time range first.
