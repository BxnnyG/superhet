# Decoder event history

A persistent log of what the decoders heard: DTMF bursts, CTCSS tone changes and RDS station
name / RadioText / PI changes, plus the events of decoder plugins, each with time, device, VFO,
tuned frequency and mode. Stored in PostgreSQL (table `superhet.decoder_events`, migrations 0006
and 0009), so it survives restarts and can be searched, filtered and exported. DCS is part of the
schema (`dcs`) but nothing detects it yet.

Every row has a `source`: `core` for the built-in detectors above (kinds `dtmf, ctcss, dcs,
rds_ps, rds_rt, rds_pi`), the plugin id (`org.superhet.decoder.pocsag`) for plugin events, whose
`kind` is the plugin's event type (`pocsag.message`). See "Plugin events" below.

## Device access

Per-device access policies (ADR-0023) apply to reading: a `dev` filter on a device the caller may not see is `403 device_forbidden`; without a filter the list and the CSV export leave out the events of such devices, and `DELETE` removes only the events of devices the caller may change. `/api/v1/ws/events?dev=` needs view access to the device. Events of plugin instances without a device (stored with device `-`) are not device-bound.

## Write path

`superhet-worker` subscribes to the live subjects of every device (`sh.v1.dev.*.tones.>`,
`sh.v1.dev.*.rds.>`, `sh.v1.dev.*.state`; tuning of a VFO also from the `STATE` KV bucket), turns the
periodic state messages into discrete events and inserts them. Every stored event is announced as
JSON on `sh.v1.events.core.decoder.<dev>`; the API forwards it on `/api/v1/ws/events`.
The worker needs `SUPERHET_DATABASE_URL` and `SUPERHET_NATS_URL`; without either it runs idle and
only serves `/healthz`.

NATS note: the `worker` user needs subscribe rights on `sh.v1.dev.*.state`, `sh.v1.dev.*.tones.>`
and `sh.v1.dev.*.rds.>` (see `deploy/nats/nats.conf`). If you keep your own copy of `nats.conf`,
add them, otherwise the worker records nothing.

### Plugin events

The plugin host publishes the events of its instances into the durable JetStream stream `EVENTS`
(`docs/plugin-contract.md`); the worker's durable consumer `worker-plugin-events` stores each one:
`source` = plugin id, `kind` = event type, `device` / `vfo` / `freq_hz` = binding of the instance
(`device` is `-` and `vfo` / `freq_hz` are `null` when the instance has none; `mode` is `null`),
`ts` = receive time at the host, `value` = the first string among `data.summary`, `data.text`,
`data.message`, `data.value`, else the compact JSON of `data` (cut at 256 characters), `meta` =
`{"instance":"i-...","ts":<plugin's own timestamp or null>,"data":{...the event data...}}`. The
message is acknowledged after the insert; while the database or the worker is down the stream
keeps events for 7 days (512 MiB). Retention and the row cap below apply to plugin events too.
The NATS user `worker` needs `$JS.API.>` / `$JS.ACK.>` (it has them in `deploy/nats/nats.conf`).

### Rules

- **DTMF**: digits arriving within 1.5 s of each other are one event whose `value` is the digit
  sequence (`0-9 A-D * #`); `ts_ms` is the first digit. A burst also ends when the VFO is retuned or
  removed, or after 64 digits. `meta`: `{"digits":n,"duration_ms":ms}`.
- **CTCSS**: a tone has to be present 0.8 s before it is reported, and gone 1.5 s before it is
  reported as ended; shorter dropouts are bridged. Two events per tone, `value` `"88.5 Hz"`,
  `meta`: `{"hz":88.5,"edge":"start"}` and `{"hz":88.5,"edge":"stop","duration_ms":ms}` (`ts_ms` of
  the stop is the moment the tone vanished). A different tone ends the old one and starts the new.
- **RDS**: `rds_ps` (station name, trimmed), `rds_rt` (RadioText, trimmed), `rds_pi` (four hex
  digits) when the value changes; `meta`: `{"pi":"D220","pty":10}`. A cleared state (retune, signal
  gone) forgets the last values, so tuning back to a station logs it again.
- Retuning a VFO closes its open bursts and tones with the old frequency.

## Retention

`SUPERHET_EVENT_RETENTION_DAYS` (worker, default 30, `0` keeps everything) – pruned at start and
hourly. Independent of the age, only the newest 2 000 000 rows are kept. The worker reports the
value it prunes by, and admins see it next to the stored size on the decoder history page
(`docs/api-decoder-history.md`); it is an environment variable, not a database setting.

## REST

All routes need a session (like the other `/api/v1` routes); `DELETE` also checks the Origin.

`GET /api/v1/decoder-events` – newest first. Query parameters (all optional):
`kind` (comma list of `dtmf,ctcss,dcs,rds_ps,rds_rt,rds_pi` and/or plugin event types such as
`pocsag.message`), `source` (`core`, `scanner` or a plugin id), `dev`, `vfo`, `from` (Unix ms, inclusive),
`to` (Unix ms, exclusive), `q` (case-insensitive substring of `value`, max 100 characters),
`limit` (1..=1000, default 100), `cursor` (the previous `next_cursor`).
Unknown parameters and invalid values are `400 {"code":"invalid"}`.

Response: `{"v":1,"events":[Event...],"next_cursor":null|"<ts_ms>.<id>"}`; `next_cursor` is `null`
on the last page. Event: `{"id","ts_ms","device","vfo":null|int,"freq_hz":null|int,
"mode":null|string,"kind","source","value","meta":{}}` (`vfo` is only `null` for plugin events of
instances without a VFO).

`GET /api/v1/decoder-events/export.csv` – same filters (not `limit` / `cursor`), up to 100 000
rows, `text/csv`, attachment `superhet-decoder-events.csv`. Columns:
`time,ts_ms,device,vfo,freq_hz,mode,kind,value,meta,source`; `time` is ISO 8601 UTC. Fields starting with
`= + - @` get a leading `'` so over-the-air RadioText cannot become a spreadsheet formula.

Admins have a page for the whole history with more filters, totals and streamed exports without a
row limit: `docs/api-decoder-history.md`.

`DELETE /api/v1/decoder-events` – removes the whole history: `200 {"v":1,"deleted":n}`.

Without a database every route answers `503 {"code":"unavailable"}`.

## Live feed

`GET /api/v1/ws/events?dev=<id>` (WebSocket, Origin checked, 503 without bus). Text frames
`{"v":1,"type":"decoder_event","event":Event}` for each newly stored event of the device. One-way;
client messages are ignored. Clients load history through REST and append live frames, de-duplicating
by `id`.
