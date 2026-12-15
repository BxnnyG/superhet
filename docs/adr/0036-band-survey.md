# ADR-0036: Band survey: a two-phase sweep that yields to users, classified and stored as aggregates

**Status:** accepted (2026-12-15)

## Context

The scanner (ADR-0025) looks at a list of channels or one range and stops on a signal. What is
missing is the question "what transmits on this antenna at all": a sweep over the whole tuning
range, a guess which service each signal is (paging near 466 MHz, TETRA at 380-400 and 410-430 MHz,
PMR446, DMR, APRS, ADS-B, AIS, FM broadcast, DAB, aircraft AM) and a long-term map of when it is
active. Two things make that harder than it sounds: transmitters are intermittent (a pager that
sends twice an hour is invisible to a 2 s look), and the device belongs to whoever listens, so a
survey may never take it from a user. Superhet is single-user in spirit but multi-account in
practice (ADR-0011, ADR-0023), and one stick serves everybody.

## Decision

1. **One sweep engine: the spectrum frames the daemon publishes anyway.** The survey lives in
   `superhet-sdrd` next to the scanner (`survey.rs`) and reads the same `ScanProbe` frames
   (capture is off unless a survey or scan runs). It hops the device across the configured ranges
   in steps of 60 % of the sample rate, trusting 80 % of it, so neighbouring hops overlap by 20 %
   of the rate; the DC spike (+-10 kHz around each centre) is masked and a signal cut by a hop
   edge is joined with its other half from the next hop. Rejected: a second FFT path or stepping
   a VFO (slow, audible, one channel at a time; same reasons as ADR-0025).
2. **Two phases.** *Discovery* visits every hop once with a short dwell (default 2 s). *Watch*
   stays minutes per hop (default 3 min, longer overrides per range: airband, APRS, marine, TETRA,
   PMR446/LPD, paging by default) and rotates for good. The rotation picks the hop with the
   highest `age x (1 + boost x activity)`: never-watched hops first, then hops with past activity
   come round `1 + boost` times as often as quiet ones, but a quiet hop's age grows without bound
   so it is never starved. A long dwell reports every minute (an interval report), so a yield in
   the middle loses nothing. The UI shows per hop how long it was observed in total, when it was
   last watched, and an estimate of a full round.
3. **Detection is per frame, adaptive and cheap.** Per frame the noise floor is the 20th
   percentile of the usable bins, a bin is "hit" when it exceeds that floor by the threshold
   (default 8 dB), and the dwell's hits give occupancy, burstiness (max hold over mean) and the
   shape numbers (bandwidth within 26 dB of the peak, flatness, peakiness). `superhet-survey` is a
   pure crate (no I/O, no clock) shared by the daemon, worker and API.
4. **It never takes a device a user is on.** The survey holds **no lock**: a lock would make users
   the refused party. Every user action (tune, VFO change, lock, profile, claim, scanner start)
   sets a flag under the gate the survey retunes under, so the survey either finished its retune
   before the action or sees the flag and gives way; it cannot overwrite what a user just set. On
   yielding it restores the previous tuning unless the user retuned. It resumes when the device was
   quiet for `resume_after_s` (default 120 s). *Idle* mode additionally waits while viewers
   (spectrum or audio sockets, announced by the API every 5 s as `ctl.survey.presence`), decoder
   taps or any lock holder exist; *dedicated* mode (a stick reserved for surveys) ignores viewers
   and decoders but still yields to locks, claims and user actions. The worker only starts and
   stops surveys by their schedule (continuous, nightly window, manual) and never stops one an admin
   started by hand.
5. **Classification, cheapest first, with evidence.** A band-plan prior (a data file with a source
   per entry, ITU Region 1 / Germany, `approx` where unchecked), then bandwidth and spectrum shape,
   then temporal behaviour (continuous or bursty, on the channel raster). Every result has a
   confidence (capped at 0.85 without a probe) and its evidence list (`prior`, `shape`,
   `behaviour`, `probe`). A confirmation probe from a decoder with a cheap sync check (POCSAG/FLEX,
   TETRA, DMR, APRS, ADS-B, AIS) lifts a result to 0.97; the data model, the classifier hook and
   the storage are in place (`record_probe`), **the probe runner is not built yet** (see
   Consequences).
6. **Storage: aggregates only.** Migration 0024: per-device settings (JSONB), `survey_hops`
   (observed seconds per phase, last watched), `survey_channels` (the long-term map: first/last
   seen, active seconds split by hour of day and weekday, level histogram for the median, peak,
   mean shape numbers, classification with evidence), `survey_blocks` (observed seconds per MHz:
   the occupancy denominator), and the short-lived `survey_heat` / `survey_coverage` (25 kHz cells
   per hour, pruned after `SUPERHET_SURVEY_RETENTION_DAYS`, default 30). No IQ, no audio, no
   message content. Occupancy is active time over observed time, so a channel that was never
   looked at long does not look busy or quiet by accident.
7. **Admin API and console.** `/api/v1/admin/survey/{device}/...` (settings, start/stop, channels,
   channel detail, hops, heat map, CSV/JSON export, clear), all admin-only. The console section
   "Band survey" shows progress, the heat map, the filterable channel list with "Tune here" and
   "Start decoder here" (creates a VFO for the user and starts the suggested first-party plugin),
   settings and the hop statistics.

## Consequences

- A survey of the whole R820T range (24-1766 MHz) is about 1 200 hops: a discovery sweep takes
  roughly an hour, one long-dwell round about 60 hours at the 3 min default. That is the price of
  watching for intermittent transmitters with one stick; ranges and per-range dwell times exist to
  spend the time where it matters.
- Idle-mode surveys only run when nobody has the web UI open on that device: a spectrum socket
  counts as a viewer. A dedicated stick is the answer for round-the-clock surveys.
- Frequencies carry the tuner's ppm error, so a signal can drift by a raster step between
  observations; channels are matched by proximity and bandwidth ratio, a drifting transmitter may
  appear twice.
- Wideband services (DVB-T, LTE, DAB) are wider than a hop's trusted span: they show as clipped
  detections that never create a channel on their own (discovery joins the halves it sees in
  order); the classifier compares only the upper bandwidth bound for clipped signals.
- The RTL-SDR's dynamic range, image and spur products and strong out-of-band signals produce
  false detections; the evidence list and the level histogram are there to judge them, there is
  no automatic spur rejection. Each hop's centre +-10 kHz is blind.
- Decoder sync probes are not implemented: they need a path that feeds a decoder without storing
  its output (the normal plugin instances write message content into the decoder history, which the
  survey must not do). Until then confidences stay at or below 0.85 and say "prior" and "shape".
- Legal: the survey only measures levels and timing. Content stays in the decoder plugins under
  their own rules; reception of some services (BOS radio, section 5 TDDDG) is restricted and the
  band plan labels those entries.
- The survey does not survive a daemon restart by itself; the worker restarts scheduled ones within
  30 s, manual ones have to be started again.
