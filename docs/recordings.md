# Recordings and instant replay

Design: ADR-0028. Everything runs in `superhet-api`; the files live in `SUPERHET_RECORDINGS_DIR`
(default `/data/recordings`, a volume in `compose.yaml`).

## What it does

- **Audio recording** of a VFO: the daemon's Opus packets in an Ogg file (`.ogg`, plays in every
  browser and player), no re-encode. Optional *skip silence* keeps only the transmissions
  (100 ms pre-roll, 400 ms hang); the wall-clock time of every segment is in `meta.segments`.
- **IQ recording** as SigMF: `<id>.sigmf-data` + `<id>.sigmf-meta`. Source `window` is the whole
  device stream (device rate and centre, default `cu8`), `vfo` is the decimated baseband of one VFO
  (default 48 kHz `ci16_le`; `cu8`, `cs16`, `cf32` selectable). Defaults 300 s / 2048 MB, hard caps
  3600 s / 16384 MB. `core:sha512` is in the metadata. IQ travels over core NATS, which can drop
  data under load: `meta.completeness_percent` says how much of the wall time arrived. A retune
  during a window recording leaves a gap (blocks of another centre are not sent).
- **Instant replay**: the last `SUPERHET_REPLAY_SECONDS` (default 60) of every VFO are kept in
  memory. The Receiver tab plays the last 10 / 30 / 60 s, or saves them as a recording.
- **Save all receivers**: key `C`, the *Save all receivers* button of the Receiver tab or the
  command palette saves the replay of every VFO of the device at once. The clips share a group
  (`meta.group`) and show up under one *Saved together* header in the Recordings tab. It asks for
  the whole buffer (up to 5 minutes, cut to `SUPERHET_REPLAY_SECONDS`) and takes well under 2 s:
  the Ogg files are built from memory and written in parallel (e2e test asserts < 2 s).
- **IQ instant replay** (optional, off by default): the device daemon keeps the last seconds of
  the *whole sample window* in RAM and *IQ 10 / 30 / 60 / 120 s* in the Receiver tab saves them as
  a SigMF recording (`cu8`, device rate and centre, `source` `replay`). See below.
- **Library** (Recordings tab): play with seeking (HTTP Range), download (IQ: data and meta),
  rename, *Keep*, delete, stop a running recording.
- **Scanner**: *Record hits* in the Scanner tab (`record_hits` on `scanner/start`).

## Configuration

| variable | default | meaning |
|---|---|---|
| `SUPERHET_RECORDINGS_DIR` | `/data/recordings` | where files go (`audio/`, `iq/`) |
| `SUPERHET_RECORDINGS_MAX_GB` | 20 | quota; `0` = unlimited |
| `SUPERHET_DISK_RESERVE_MB` | 2048 | free disk space to keep, in MiB; `0` = no check |
| `SUPERHET_REPLAY_SECONDS` | 60 | replay window, 5..600 |
| `SUPERHET_IQ_RING_SECONDS` | 0 (off) | sdrd: IQ ring window, 0..300 s; per device daemon |
| `SUPERHET_IQ_RING_MAX_MB` | 512 | sdrd: memory cap of the IQ ring, 1..8192 MB |

Quota: before every start and every 30 s the oldest finished recordings that are not *kept* are
deleted until the total is below 90 % of the quota. If only kept ones remain a new recording is
refused (HTTP 507 `quota_full`) and running ones stop with `end_reason` `quota`.

Disk reserve: the recordings usually share their disk with PostgreSQL. While less than
`SUPERHET_DISK_RESERVE_MB` would remain, no recording starts (HTTP 507 `disk_full`), running ones
stop with `end_reason` `disk_full`, map tiles are served but not cached, and the Recordings tab
says so. Nothing is deleted for the reserve; only the quota does that. Backups, weather images and
the aircraft database are not covered.

## Gaps and outages

Only what was received is stored; no silence or zero samples are inserted, so decoders never see
made-up data. When data is missing for 1 s or more, `meta.gaps` lists
`{at_ms, unix_ms, length_ms}` (position in the file, wall-clock start, missing time) and
`meta.gap_ms` the total; the library shows them. Audio gaps come from the capture times of the
frames (squelch silence is not a gap), IQ gaps from arrival times. While the receiver reports no
signal (or the bus is down) a running recording waits up to 15 minutes instead of ending after
the usual 15 s. On `docker stop` the api closes all recordings (`end_reason` `shutdown`).

## IQ ring (wideband instant replay)

Off unless `SUPERHET_IQ_RING_SECONDS` is set on the **device daemon** (compose: `sdrd` service,
`.env`). It costs RAM, so the UI shows the cost before anything is saved and the Receiver tab
says "Off" with the variable to set when it is not running.

Memory: `cu8` is 2 bytes per sample. The ring holds the window plus 25 % (a full-window dump
reads faster than the ring fills, the slack keeps the oldest samples from being overwritten
while they are read), never more than `SUPERHET_IQ_RING_MAX_MB`:

| rate | per second | 30 s window | 60 s window | 120 s window |
|---|---|---|---|---|
| 2.4 MS/s (RTL-SDR default) | 4.8 MB | 180 MB | 360 MB | 720 MB |
| 2.048 MS/s | 4.1 MB | 154 MB | 307 MB | 614 MB |
| 3.2 MS/s | 6.4 MB | 240 MB | 480 MB | 960 MB |

The memory is allocated once at start (zeroed pages, committed by the OS as the ring fills) and
sized for the rate the device runs at then; if you later raise the rate, the same bytes hold
fewer seconds (the Receiver tab shows what a save returns right now). A retune or rate change
starts a new run: a save returns the newest stretch with one centre and rate only. The default cap
(512 MB) cuts windows above 89 s at 2.4 MS/s; raise `SUPERHET_IQ_RING_MAX_MB` for more.

**What a setting costs:** `seconds x sample rate x 2 bytes x 1.25`, at most
`SUPERHET_IQ_RING_MAX_MB`, resident for as long as the daemon runs, per device daemon. At
2.4 MS/s that is 6 MB per second of window: 30 s = 180 MB, 60 s = 360 MB, 120 s = 720 MB (capped
to 512 MB, which holds 89 s). Saving adds less than 1 MB in the API, whatever the window.

**On a 2 GB host** use 30 s (180 MB), or 60 s (360 MB) if nothing else heavy runs next to
Superhet. Do not go higher, and count each extra device daemon with a ring again. 120 s needs a
4 GB host.

How it works: the DSP thread hands every IQ block, shared and not copied, to a thread of its own
(`sdrd-iqring`) that converts it into a reused scratch buffer and copies it into the
pre-allocated ring; nothing is allocated per sample, and a lagging ring thread drops blocks
instead of delaying the spectrum or the VFOs. A save (`POST /devices/{dev}/iq-ring/save`) claims
the dump on the daemon (`ctl.iqring.dump`, one at a time) and pulls it in 256 KiB chunks
(`ctl.iqring.read`, then `ctl.iqring.done`): only one chunk is in flight, so a slow disk does not
pile data up in memory. A disk slower than the IQ rate can be overtaken by the ring; a save that
lost data that way (or to dropped blocks, a full disk or a lost daemon) keeps the unbroken part
and ends as `failed` with `meta.incomplete` and `meta.end_reason` (`overrun`, `gap`, `error`,
`stream_ended`), also noted in the SigMF description. After a retune or rate change the first
50 ms are not stored, because they may have been captured with the old tuning.

## Access

| action | who |
|---|---|
| list, show, play, download, replay, IQ ring status | accounts (no guests) that may view the device (ADR-0023); replay of a VFO: own and shared VFOs, operators all |
| start, stop, rename, keep, delete, save replay, save all, save IQ ring | operators and admins with *control* of the device |

## REST (`/api/v1`, session cookie, mutating calls need a same-origin `Origin`)

- `GET /recordings?dev=&kind=audio|iq&state=&keep=&q=&before=&limit=` ->
  `{"v":1,"recordings":[...],"next_before":id|null}`, newest first.
- `GET /recordings/config` -> `{available, replay_seconds, max_bytes, used_bytes, quota_exhausted,
  disk_free_bytes, disk_reserve_bytes, disk_low, replay_buffers, hit_recording, limits}`.
- `GET /recordings/{id}` · `PATCH` `{"title"?,"keep"?}` · `DELETE` (409 `recording_active` while
  running) · `POST /recordings/{id}/stop`.
- `GET /recordings/{id}/file[?download=true][&part=meta]` (Range supported).
- `POST /devices/{dev}/recordings` `{"kind":"audio","vfo","gated"?,"title"?,"max_seconds"?,"max_mb"?}`
  or `{"kind":"iq","source":"window"|"vfo","vfo"?,"format"?,"rate"?,"max_seconds"?,"max_mb"?}`
  -> 201 with the recording.
- `GET /devices/{dev}/vfos/{id}/replay?seconds=&gated=true` -> `audio/ogg`; 404 `empty` until
  audio was buffered.
- `POST /devices/{dev}/vfos/{id}/replay/save` `{"seconds"?,"gated"?,"title"?}` -> 201.
- `POST /devices/{dev}/replay/save-all` `{"seconds"?,"gated"?}` -> 201
  `{"v":1,"group","recordings":[...],"skipped":[vfo ids with nothing buffered]}`; 404 `empty` when
  no VFO has audio, 409 `too_many` while a save-all of this device is running. Receivers of public
  share links are never saved; those of other users only if the caller could replay them alone. The clips carry `meta.group`.
- `GET /devices/{dev}/iq-ring` -> `{enabled, seconds, datatype:"cu8", capacity_bytes,
  dumpable_seconds, rate, center_hz, dumping, bytes_per_second}`.
- `POST /devices/{dev}/iq-ring/save` `{"seconds"?,"title"?}` (default 30, at most what the ring
  holds) -> 201 with the IQ recording (`source` `replay`, `state` `recording` until the dump is
  in); 400 `invalid` when the ring is off, 404 `empty` while nothing is buffered, 409 `too_many`
  while another dump runs.

A recording is `{id, kind, source: manual|replay|scanner, state: recording|done|interrupted|failed,
title, device, vfo, freq_hz, mode, owner (operators only), started_ms, stopped_ms, duration_ms,
size_bytes, keep, meta}`. Errors: `{"v":1,"ok":false,"code","error"}`; codes `quota_full` (507),
`disk_full` (507),
`too_many` (409), `empty` (404), `recording_active`, `not_running`, `device_read_only`,
`device_forbidden`, `invalid`.

## Limits

Plugin audio (DAB, M17, DSD) is not buffered or recorded. Full-band IQ at 2.4 MS/s generates about
5 MB/s: use a fast disk. The IQ ring has no sigmf-reference validation in CI yet (the metadata
follows SigMF 1.2 and is checked by the unit and e2e tests). For gap-free long captures use `rtl_sdr` on the host.
