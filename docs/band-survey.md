# Band survey

Status: first cut, tested on synthetic spectra, recorded decoder audio and a mock device, **not yet proven on air**.
Design and reasons: ADR-0036. Code: `crates/superhet-survey` (pure logic), `crates/superhet-sdrd/src/survey.rs`
(sweep), `crates/superhet-worker/src/survey.rs` (schedule, aggregation), `crates/superhet-db/src/survey.rs`
(storage), `crates/superhet-api/src/admin/survey.rs` (API), `web/src/survey/` (console section).

## What it does

It sweeps the tuning range of one device, finds where something transmits, guesses which service it
is, and keeps a long-term map of when each channel is active. Admin console, section **Band survey**.

Two phases:

1. **Discovery sweep**: every hop once, a short dwell (default 2 s). Gives the first overview and
   the activity weights.
2. **Watch**: minutes per hop (default 180 s, per range overridable), rotating through all hops
   for good. Hops with past activity come round up to `1 + boost` times (default 4 times) as
   often as quiet ones; a quiet hop is never starved. Transmitters that send a few times an hour
   are found by this phase, not by discovery.

The console shows the progress of the current **pass** (the discovery sweep, or one watch round: every
hop long-dwelled once) with the hops done, the time left and the expected finish, per hop how long it
was observed in total and when it was last watched, and an estimate of one full round (it also tells
how many hops were never watched with the long dwell). The finish time is not given while the survey
waits for the device. The start of the previous round is kept for the "what changed" view.

## Sharing the device

The survey never takes a device away from a user. It holds no lock; any user action (tuning, VFO
changes, a lock, a profile, an exclusive plugin claim, the scanner) makes it give the device back at
once and restore the old tuning (unless the user retuned). It resumes after the device was quiet for
`resume_after_s` (default 2 minutes).

| Mode | Waits for |
| --- | --- |
| `idle` (default) | no spectrum/audio socket open on the device (the API announces viewers), no decoder tap, no lock, quiet time |
| `dedicated` | no lock or claim, quiet time after user actions (viewers and decoders do not matter) |

So with `idle`, leaving the web UI open on a device keeps its survey paused. Use a second stick
as a dedicated device for round-the-clock surveys (`docs/multi-device.md`).

Schedule (worker, evaluated every 30 s): continuous, nightly window (local hours), **weekly time
windows**, or manual. A window set has up to 14 windows, each with its weekdays and start/end time
(an end before the start runs past midnight, e.g. Fri 22:00 to 06:00 covers Friday night; 00:00 to
00:00 is the whole day); the survey runs while any window is open. Times are local to the IANA time
zone saved with the schedule (the browser's), and the worker resolves its offset each round, so
windows follow daylight saving time. A schedule saved before this keeps its fixed offset until it
is saved again. Combined with the `idle` mode this is "only at these times and only when nobody is
listening". **Start** in the console enables a scheduled survey and starts it at once, **Stop**
disables it again; with the manual schedule they only start and stop. A Start outside the windows is
an override: the survey runs for one hour (shown in the settings) and then stops; saving the
settings or Stop ends it. Otherwise a nightly or weekly schedule stops any survey outside its
windows within 30 s, also one the worker did not start.

## Configuration

Per device in the console (stored in PostgreSQL, `PUT /api/v1/admin/survey/{device}/settings`):

| Field | Default | Meaning |
| --- | --- | --- |
| `ranges` | 24-1766 MHz plus longer-dwell ranges for airband, APRS, marine/AIS, TETRA, PMR446/LPD433, paging | union is swept; `watch_dwell_s` per range, the longest override among the ranges a hop touches wins |
| `exclusions` | none | never reported, hops entirely inside are not visited |
| `sample_rate` | 2 400 000 | hop width; falls back to the device's rate if it refuses |
| `discovery_dwell_ms` | 2000 | phase 1 dwell per hop |
| `watch_dwell_s` | 180 | phase 2 default dwell per hop |
| `threshold_db` | 8 | level over the per-frame noise floor that counts |
| `min_hits` | 2 | frames above the threshold per observation |
| `mode` | `idle` | see above |
| `resume_after_s` | 120 | quiet time after a user action |
| `activity_boost` | 3 | how much more often active hops come round (0 = round robin) |
| `report_every_s` | 60 | long dwells report at this interval |
| `probes` | true | confirm protocols with short decoder probes (see below) |

HF (below 24 MHz) is only reachable with direct sampling or an upconverter; configure such ranges
only when the device does: a hop the device refuses is skipped and logged.

Environment: `SUPERHET_SURVEY_RETENTION_DAYS` (worker, default 30, `0` = keep): age after which the
frequency x time heat map is pruned. The channel map is kept until cleared.

## Classification

Cheapest evidence first; the result carries a confidence and its evidence (`prior`, `shape`,
`behaviour`, later `probe`):

1. **Band-plan prior**: `crates/superhet-survey/data/bandplan.json` (ITU Region 1 / Germany), one
   entry per range with expected bandwidth, shape, behaviour, raster, the listening mode and the
   first-party plugin, and a source text. `approx: true` marks what was not checked against a
   primary source. Fixed rules decide between overlapping entries (narrower range, bandwidth,
   flat-top vs. peaked, bursty vs. continuous): PMR446 analog vs. digital, POCSAG vs. a DMR
   channel, TETRA vs. GSM-R.
2. **Shape**: occupied bandwidth within 26 dB of the peak, flatness (digital modulation is
   flat-topped), peakiness (analog FM/AM is not).
3. **Behaviour**: share of the observed time the signal was present, burstiness, fit to the channel
   raster.

Without a probe the confidence is capped at 85 %. Only a decoder probe lifts it (evidence kind
`probe`, 97 %).

### Decoder probes

During a long dwell the survey hands a suspicious channel to the matching decoder for up to 20
seconds, to turn "probably POCSAG" into "POCSAG, 1200 baud" (`crates/superhet-sdrd/src/survey/probe.rs`).

| Looks like | Decoder | What is recorded |
| --- | --- | --- |
| POCSAG / FLEX paging | multimon-ng | protocol and baud rate (POCSAG 512/1200/2400, FLEX 1600/3200/6400), frame count |
| APRS | direwolf | "AX.25 Bell 202 AFSK 1200 baud", frame count |
| TETRA | tetra-rx | cell identity: colour code, MCC, MNC |
| AIS | AIS-catcher | "AIS", sentence count |
| DMR / dPMR / NXDN (incl. PMR446 digital) | dsd-fme, only when `SUPERHET_DSD_FME_PATH` is set | protocol, sync count |

- Candidates come from the classification (or its first alternative), are probed one at a time
  (at most four per dwell, none that fit no more into the dwell), at low priority (`nice 15`), and
  channels that only transmit now and then are probed while they are on air. A confirmed channel is
  probed again after 24 h, a silent one after 2 h.
- **No content is read out.** Only the start of each decoder line (the protocol tag) is looked at;
  the line is dropped. TETRA datagrams are reduced to the cell identity. Nothing else is stored,
  logged or published, and a probe result never contains an address, text, callsign, position or
  subscriber number. See the legal note.
- Safety of the runner (`crates/superhet-sdrd/src/survey/probe.rs`): one probe at a time, hard time
  box of 20 s (never more than 30) that holds even when a decoder stops reading its input (each decoder
  has a writer thread; the probe kills the decoder's process group at the deadline, so a wrapper script's children go too; scratch directories left by a killed daemon are removed at start), the decoder dies with its probe even
  if the probe thread panics, console output of a decoder is read line by line with a 4 KiB cap per line
  (the rest of a longer line is skipped unread) and tetra-rx's console is not read at all, the scratch
  directory is private (0700), and a yield or retune ends the probe at once.
- A failed probe (nothing synced in the time box) dents the confidence of that class a little until
  the next observation and never undoes an earlier confirmation: silence in 20 s is no proof.
- Switch it off with `probes: false` (console: "Confirm protocols with short decoder probes").
- ADS-B is not probed (readsb needs the device centred on 1090 MHz, a hop is not); it stays
  identified by prior and shape.
- The probe needs the decoder binaries where sdrd runs (the image has multimon-ng, direwolf,
  tetra-rx, AIS-catcher; dsd-fme is yours). `SUPERHET_TETRA_RX_PATH` is honoured.

Unknown signals are labelled `unknown` / `unknown_wideband` with 10 % confidence.

## Using the results

Open a channel in **Active channels**:

- **Tune here** and **Start decoder here** create a VFO with the detected mode and bandwidth (and
  start the first-party plugin of that service; wideband services take the device themselves).
- **Add to bookmarks** saves it as a bookmark (name from the service and frequency, tags `survey` and
  the class, the digital mode where the class is one: POCSAG, APRS, TETRA, DMR, ...). An existing
  bookmark of the same channel is reused, never duplicated: same mode and digital mode (or a bookmark
  the survey made) within half the channel bandwidth, because the survey refines frequencies.
- **Add to scanner list** does the same with "include in scan" set (an existing bookmark just gets
  the flag); the Scanner tab scans bookmarks marked for scanning.
- **Scanner list from results** (card header) turns every channel the current filters match into
  bookmarks flagged for scanning; new ones go into the group `Survey: POCSAG (date)` (reused on a rerun, not created when there is nothing new) that the Scanner tab can
  pick, e.g. filter "Confirmed by a decoder probe" plus service id `pocsag`. Up to 2000 channels;
  services without a listening mode (TETRA, ADS-B, ...) are skipped and counted.

## What changed

Card **What changed**: channels first seen since a point in time (the start of the previous round,
1 hour, 24 hours, 7 days), and channels that **went silent**: last seen before that point, but recently (within three times the asked period, at
least a day), although a hop covering it had a complete long dwell since then. A dwell that was
interrupted, or a hop not visited at all, does not make a channel "silent".

## Export

`GET .../export?format=csv|json|jsonl` takes the filters of the channel list, `delimiter=semicolon`
(CSV for German spreadsheets) and `bom=1`. It is streamed page by page like the decoder history export
(ADR-0035), at most 100 000 rows, two exports at once (HTTP 409 `busy` otherwise); every export writes an
audit row (`survey.export`) and one when the stream ends (`survey.export.finished`, with the row count and
whether it completed). Columns: id, frequency, bandwidth, class, label, confidence, confirmed, occupancy,
first and last seen, peak and median level, observations. CSV cells that a spreadsheet would run as
a formula are neutralised.

## Notifications

A channel that appears for the first time **during the long watch** is announced as a decoder event
(`source` `survey`, `kind` `survey.new-channel`; `value` "New transmitter 466.075 MHz: POCSAG paging
(85 %)"; `data` has `class`, `label`, `band`, `confidence`, `bandwidth_hz`, `peak_dbfs`, `channel_id`).
The discovery sweep and the first complete long dwell of each hop are the baseline and are not
announced (a first survey, or one after "clear data", would announce everything in range). A signal
that overlaps a known channel (measured a little off or wider) is not announced either. Make a rule on it: Admin > Notifications > New rule > "New transmitter
in a band", then set the frequency range (`freq_hz` at least / at most), optionally `data.class`
equals `pocsag` or `data.confidence` at least 0.8. The event carries the classification only, nothing
from inside a transmission, and appears in the decoder history like scanner hits. Clipped signals
never create a channel, so they never announce one.

## Storage

Aggregates only: per channel first/last seen, active time per hour of day (UTC) and weekday, peak
and median level (2 dB histogram), bandwidth, shape numbers, classification and evidence; per MHz
the observed seconds (the denominator of every occupancy figure); per hop the observed time per
phase; a 25 kHz x hour heat map (pruned). No IQ, no audio, no message content.

## API (admin)

`GET /api/v1/admin/survey/{device}` overview (settings, daemon status, channel count) ·
`PUT .../settings` · `POST .../start`, `POST .../stop` · `GET .../channels?min_hz&max_hz&class&min_confidence&min_occupancy&seen_within_s&confirmed&q&sort&order&limit&offset` ·
`GET|DELETE .../channels/{id}` · `GET .../hops` · `GET .../heatmap?from_hz&to_hz&hours` ·
`GET .../changes?since_ms|since_s&limit` (see "What changed") · `GET .../export` (see "Export") ·
`DELETE .../data`. A channel row carries `confirmed` (a decoder probe synced). Bus:
`sh.v1.dev.<dev>.ctl.survey.{start,stop,status,presence}`, reports on `sh.v1.dev.<dev>.survey.report`.

## Limits

- **Dynamic range**: an RTL-SDR has 8 bits. Strong signals (FM, GSM, DVB-T) create images, intermod
  and spurs that show up as weak "signals"; the level and the evidence help to judge them, there is no
  automatic rejection. The antenna and the gain setting matter more than anything here.
- **Blind spots**: each hop's centre +-10 kHz (DC spike) is masked, the outer 10 % per side of each
  hop is not trusted. Frequencies carry the tuner's ppm error; a drifting channel may appear twice.
- **Wide signals** (DVB-T, LTE, DAB) are wider than the trusted span of a hop and are detected as
  clipped; DAB and similar are identified by prior and plateau, not measured end to end.
- **Intermittent transmitters** need long surveys: the full watch round over the whole R820T range
  is on the order of days (the console shows the estimate). Narrow the ranges to what you care about.
- Occupancy is measured at frame resolution (40 ms); shorter bursts are seen but over-counted.
- Probes: the decoders' output formats were checked against the adapters' tests and recorded
  signals only for POCSAG, APRS and TETRA, and only with stand-in decoders where the real tools
  were not installed; AIS-catcher and dsd-fme parsing is unverified. A probe of a channel that
  pauses for the whole time box finds nothing. FM discriminator audio comes from a narrow channel
  filter; a channel off by more than the tuner error will not decode.
- Not proven on air: everything is tested with synthetic spectra and a mock device; no real RTL-SDR
  run has been made.

## Legal note

The survey measures levels and timing and, during probes, whether a decoder finds its protocol; it
stores no message content (a probe keeps the protocol name, a baud rate, a TETRA cell identity and a
frame count, nothing from inside a message). Content stays in the decoder plugins under their own
rules. Receiving and using the content of radio services that are not
meant for you can be restricted or forbidden (in Germany section 5 TDDDG protects the secrecy of
telecommunications; BOS radio, including TETRA 380-400 MHz and the BOS paging bands, is the usual
example). Finding out that a channel is busy is not the same as being allowed to listen to it.
