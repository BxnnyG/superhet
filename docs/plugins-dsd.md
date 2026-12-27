# DMR / dPMR / NXDN digital voice plugin (user-installed dsd-fme)

`org.superhet.decoder.dsd` (`plugins/dsd`), decision record ADR-0018. A non-exclusive,
framed-transport decoder around **`dsd-fme`**, the digital speech decoder fork by lwvmobile, for
DMR (MOTOTRBO, Hytera, ...), dPMR and NXDN (12.5 kHz). It is the first plugin of the "everything
encumbered stays external" side of ADR-0018.

**What this repository contains and what it does not.** The plugin manifest, the adapter
(`crates/superhet-plugin-adapters/src/dsd/`) and the web UI contain **no codec**. `dsd-fme`, and with
it the AMBE+2 / AMBE vocoder it links (`mbelib`), is **not** in the repository, the container image,
the CI or any release, and the plugin **never downloads it**. You install `dsd-fme` yourself; until
you do, the plugin shows "needs dsd-fme" and does nothing else.

## What it does

- **Taps a VFO.** Bind it to an NFM receiver on the channel (12.5 kHz raster). The VFO's FM audio at
  48 kHz is the 4FSK baseband `dsd-fme` reads from its standard input (`-i -`,
  `input.kind = discriminator`, `s16le`). Several receivers on different VFOs are separate
  instances.
- **Call events.** `dsd.call.start` when link control names a call and `dsd.call.end` when it is
  over (`reason`: `eos` terminator seen, `lost` no sign of life for 2 s, `new-call` another station
  took over the slot or channel, `stop` the plugin stopped). Fields: `mode` (`dmr`, `dpmr`, `nxdn`),
  `slot` (DMR 1 or 2; DMR can carry two calls at once), `src` (source ID), `dst` with `group`
  (talkgroup of a group call, radio ID of a private call), `cc` (DMR / dPMR colour code), `ran`
  (NXDN radio access number), `encrypted` and `algorithm` (an identifier is written as `0x21`); the end event adds `duration_ms`,
  `audio_ms`, `muted`. The events are in the decoder history like every plugin event
  (`docs/api-decoder-events.md`); the schema is `plugins/dsd/schema/events.json`.
- **Voice audio.** The decoded 8 kHz voice that `dsd-fme` writes to its standard output (`-o -`) is
  resampled to 48 kHz mono and goes out as an ordinary plugin audio stream (pseudo VFO
  `InstanceInfo.audio_vfo`, `docs/protocol-audio.md`, "Plugin audio"); the web UI mixes it like a VFO
  and mutes the receiver's own audio (the raw 4FSK buzz) while the decoder runs.
- **Encrypted calls** (privacy flag in the DMR service options, or an encryption algorithm in the
  privacy header) are reported and, by default, **not played**, per slot: a clear call on the other
  slot is still heard. Nothing is decrypted (`mute_encrypted: false` plays whatever `dsd-fme`
  produces). The encryption state can arrive after the call started (DMR sends the privacy header
  with the first frames), so the start event may still say `encrypted: false` for a call whose end
  event says `true`.

## Changed default: one slot instead of both

Earlier versions always mixed both slots. The default is now `auto`, which plays one of them. To get
both back, set the config member `voice` to `{"mode": "both"}`, or send the control message
`{"cmd": "voice", "mode": "both"}`.

## Which slot you hear

The same selection as TETRA's (`docs/plugins-tetra.md`), with the two DMR slots. Config member
`voice` at the start, and the control message while running
(`POST /api/v1/plugin-instances/{id}/control` with `{"cmd": "voice", ...}`, no restart):

| Member | Meaning |
|---|---|
| `mode` | `auto` (default: the first call; after its end a call on the other slot waits for a hang time of 3 s, while a new call on the same slot, or on a simplex channel, is heard at once), `slot` (with `slot`: 1 or 2), `ssi` (with `ssi`: the radio ID or talkgroup to follow) or `both` (both slots mixed) |
| `blocked` | radio IDs and talkgroups never played (at most 64) |
| `preferred` | radio IDs and talkgroups that take over in `auto` (at most 64) |

The status document says what was
chosen and what is heard in `audio` (`call`, `slot`, `calls` for `both`, or `silent` with the
reason), and marks every call in `now` with `audio`: `heard`, `withheld` (encrypted) or
`not-selected`.

`dsd-fme` writes one channel per slot, and copies the only talking slot to both channels. The
adapter takes that apart: two different channels are the two slots; two equal ones are one stream,
attributed to the slot whose voice bursts arrived last (the one talking longest while both seem to).
At the edges of an overlap a few tens of milliseconds can therefore still come from the other slot,
and an encrypted slot that `dsd-fme` did not silence itself is withheld from the moment its
encryption is known.

## Events

Every event has `mode`, and all but the call events a `summary` line for the history. `slot` is the
DMR time slot. Schema: `plugins/dsd/schema/events.json`; members are only added.

| Type | Content |
|---|---|
| `dsd.call.start` | `call`, `src`, `dst` with `group` (talkgroup, or radio ID of a private call), `cc` (colour code), `ran` (NXDN), `encrypted`, `algorithm`, `key_id` (never a key), `emergency`, `priority`, `broadcast`, `ovcm`, `fid` / `vendor`, `alias` |
| `dsd.call.end` | the same, plus `reason` (`eos`, `lost`, `new-call`, `stop`; a retune ends calls as `lost`), `duration_ms`, `audio_ms`, `muted`, `errors` (bursts that failed their check), `voice_errors` (bits the vocoder's error correction reported) |
| `dsd.position` | `id`, `lat`, `lon`, `source` (`embedded` = in the call's link control, `lip`, `lrrp`, `locn`, `gps`), `speed_kmh`, `course_deg`, `accuracy_m`, `altitude_m` |
| `dsd.message` | `src`, `dst`, `group`, `text` |
| `dsd.data` | a data transfer: `src`, `dst`, `group`, `delivery` (`udt` for Unified Data Transport, whose text is a `dsd.message`) |
| `dsd.grant` | a trunking channel grant: `lcn`, `ts`, `src`, `dst`, `group`, `data`, `emergency` |
| `dsd.site` | the trunking system, when it changes: `system` (`tier3`, `capacity-plus`, `connect-plus`, `xpt`, `nxdn`), `model`, `net`, `site`, `syscode`, `rest_lsn` |

## Status document

`GET /api/v1/plugin-instances/{id}/status`, schema `plugins/dsd/schema/status.json`:

- `tool` (`state` `ready`, `missing` or `failed`, the `path`, and for `missing` the places that were
  searched), `now` (the calls on the air, with `started_unix_ms`, `errors`, `voice_errors`,
  `position`, `audio`), `last` (the last finished call), `calls` and `messages` (counts).
- `signal`: `mode` (`repeater` or `simplex`), `cc`, `ran`. A colour code counts only after several
  readings, and replaces a known one only after many: one bad burst cannot put a false one into a
  call.
- `slots`: per DMR slot `use` (`idle`, `traffic`, `data`, `control`), `errors`, `voice_errors`.
- `timeline`: what each slot carried in the last 120 s (same shape as TETRA's).
- `audio`: see above.
- `ids`: radios and talkgroups heard, latest first, with counts, partner, alias and position
  (at most 100, aged out after 1 h).
- `site` (with `neighbours` and, for Capacity Plus, `lsns` with `use` `group`, `private`, `busy` (the tool shows only a number),
  `idle` or `rest`) and `channels` (grants of the last 60 s).

A status document that changes nothing about calls or the selection follows the previous one after
500 ms at the earliest.

When the host says that the receiver was moved (capability `tuned`, ADR-0044) by 2 kHz or more, all
of this is forgotten.

## Installing dsd-fme (you do this)

`dsd-fme` is third-party software under its own licences; build or obtain it from its origin
(https://github.com/lwvmobile/dsd-fme) according to its documentation. Superhet only needs the
executable, found in this order:

1. `SUPERHET_DSD_FME_PATH`: the full path of the executable (or of a directory containing it). The
   plugin host passes this one variable on to plugins (`docs/plugin-contract.md`).
2. `dsd-fme` on the plugin host's `PATH`.
3. `bin/dsd-fme` inside the installed plugin's directory (`/data/plugins/org.superhet.decoder.dsd/<version>/`).
   Updating the plugin installs a new version directory, so prefer 1 or 2 for anything permanent.

With the container setup the binary has to be visible to the `superhet-pluginhost` container **and**
runnable in it: the image is `debian:bookworm-slim`, and a dynamically linked `dsd-fme` brings its own
library needs (PulseAudio, mbelib, codec2, ...). The shortest way is

    scripts/build-dsd-fme.sh ~/dsd-fme

It fetches `dsd-fme` and `mbelib` from their authors (pinned commits), compiles them on your machine in
a throwaway container, puts the program and its libraries into that directory and prints the
`compose.override.yaml` to use. Read the legal notes below first. Two other ways:

- A statically linked build (or one built against the image's glibc), mounted read-only, for
  example in a `compose.override.yaml`:
  `volumes: ["/opt/dsd-fme/dsd-fme:/opt/tools/dsd-fme:ro"]` and
  `environment: { SUPERHET_DSD_FME_PATH: /opt/tools/dsd-fme }` on the `superhet-pluginhost` service.
- Your own image `FROM` the Superhet image that installs `dsd-fme` and its libraries. That image is
  yours to build and keep; do not publish it.

Restart the decoder (or the plugin host) after installing; the "needs dsd-fme" notice goes away on the
next start. Without any installation the plugin is harmless: it keeps running, takes the samples it is
sent and reports `tool.state = "missing"`.

## Using it

Web UI: pick **DMR**, **dPMR** or **NXDN** in the **Digital** select of the tuning strip (operators
and admins). The receiver is set to NFM, 12.5 kHz, squelch off and the plugin starts on it with that
protocol. The first start asks you to confirm the plugin's notice (it repeats the legal points
below). The output dock shows:

- a **"now talking"** area: one line per call on the air (DMR: per slot), with source ID, target
  (`TG 91` for a group call, `ID 4000123` for a private one), slot and colour code or RAN,
  encryption and a running clock; between calls "Channel idle" and the last call. While `dsd-fme` is
  missing it explains what to install instead, with the places the plugin looked.
- a **call log**, newest first, one row per finished call. The log is also in the Decoders tab and
  exportable like all decoder events.

API: start with `POST /api/v1/plugin-instances` (`plugin_id`, `device`, `vfo`, `freq_hz`, and
`config`), change settings with `.../reconfigure`:

| Config key | Default | Effect |
|---|---|---|
| `protocol` | `auto` | `auto`, `dmr`, `dpmr` or `nxdn`: the frame-type switch passed to `dsd-fme` (`-fa`, `-fs`, `-fm`, `-fn`). Events of a protocol the instance is not set to are ignored. Set it whenever you know it: in `auto`, `dsd-fme` took a repeater with calls in both slots for P25 phase 2 (same symbol rate) and lost the calls. |
| `audio` | `true` | `false` runs `dsd-fme` with `-o null`: no voice, call events only. |
| `mute_encrypted` | `true` | do not play the audio of encrypted calls |
| `voice` | `{"mode": "auto"}` | which slot is heard ("Which slot you hear") |
| `frame_flag` | none | overrides the frame-type switch (`-f` plus one or two letters or digits) for `dsd-fme` builds that spell it differently |

## Without the vocoder

The call metadata (who, to whom, slot, colour code, encryption flag) comes from link control that
`dsd-fme` decodes **before and independently of** the vocoder, so with `audio: false` the plugin
still produces every event. Whether a given `dsd-fme` build runs at all without `mbelib`, or prints
the same log with `-o null`, depends on that build; this was not verified (see below). The plugin
itself does not touch the vocoder in any case: it passes `dsd-fme` samples and reads its output.

## Legal notes (read before you use it)

- **Patents.** The AMBE+2 / AMBE vocoders are covered by patents held by DVSI in many countries, and
  `mbelib`, the open implementation inside `dsd-fme`, has an unclear patent status. That is why this
  project does not ship, build or link any of it (ADR-0005, ADR-0018) and why the plugin asks you to
  install `dsd-fme` yourself. Hardware vocoders (DV3000 / ThumbDV) are the licensed route; an adapter
  for them may come later.
- **Receive only.** The plugin cannot transmit. It does not decrypt: encrypted calls are flagged
  and withheld, nothing more.
- **Your responsibility.** Whether you may build or run `dsd-fme`, and whether you may listen to and
  decode digital voice radio, depends on the country and on what is received. Amateur radio and
  licence-free services are one thing, commercial and public-safety systems another. In Germany, for
  example, the eavesdropping ban of section 5 TDDDG (formerly TTDSG) forbids listening to or passing
  on the content of radio traffic that is not meant for you or the public, which can reach what you
  overhear when decoding voice; that is mentioned here as a pointer, not as legal advice. The project takes no
  position and keeps the responsibility with you.
- **Personal data.** Source IDs, talkgroups, call times, talker aliases, positions and text messages
  are kept in the decoder history until the
  retention period ends (`SUPERHET_EVENT_RETENTION_DAYS`). Do not share what you hear without
  checking the rules where you live.

## Limits you will notice

- **Tune accurately.** A 12.5 kHz channel with 4FSK leaves little margin. An RTL-SDR with an
  uncorrected clock is several kHz off at 430 MHz; click-tune onto the signal.
- **One protocol per instance.** `auto` asks `dsd-fme` to detect; for a known channel set the
  protocol, it locks faster and avoids false calls (the web UI always sets it).
- **NXDN is the 12.5 kHz variant** (NXDN96, 9600 baud). NXDN48 (6.25 kHz) needs a narrower filter
  than the 12.5 kHz this plugin asks for and a different `frame_flag`; it is not a tested path.
- **DMR Tier III / trunked systems:** only what the channel carries is decoded and listed; there is
  no control channel following or talkgroup hunting, and channel numbers are not turned into
  frequencies.
- **What stations send** (texts, aliases, positions) is read only where the tool's own words
  precede it, and is stripped of control and direction characters. One gap is in the tool: it prints
  the 7-byte Tait talker alias unfiltered, so a line break in it could start a very short line of its
  own.
- **The plugin log** and the error report leave out texts, aliases, positions, keys and message
  indicators.
- **Not reported:** message indicators of encryption, preambles and acknowledgements, service
  requests and supplementary services (stun, kill, radio check), channel moves, broadcast time and
  call timers, the per-channel lines of the XPT site status. Keys are never read, and there is no way to enter one.
- **Listeners can hear it.** The instance and its audio stream are announced to listeners (and to
  guests while the guest policy shows decoder output) through the read-only
  `GET /api/v1/plugin-streams` (no configuration); the web UI then shows the call log and mixes the
  voice like any VFO, without start / stop / settings. Only operators start and control it.
- **The log layout of `dsd-fme` is not a stable interface.** The adapter reads its human-oriented
  console log (see below). A release that changes the wording can make calls disappear until
  `lines.rs` is adapted; unrecognised lines are mentioned in the plugin log to help with that.

## How it is built

`superhet-plugin-adapter dsd` (`crates/superhet-plugin-adapters/src/dsd/`):

- `lines.rs` parses the log `dsd-fme` writes on stderr: ANSI colours are stripped, then keywords and
  `KEY=value` / `Key: value` pairs are looked for (`Sync: +DMR ... Color Code=01`, `Slot 1`,
  `TGT=` / `Target:`, `SRC=` / `Source:`, `FLCO=`, `SVC=`, `ALG ID:`, terminators; `lines/extra.rs`:
  data headers, text, positions, grants, site information). The tool runs with `-Z`, which adds the
  manufacturer and the vocoder error counts; payload dumps are not forwarded to the plugin log. The last column
  of a DMR sync line names the burst (`VC1` to `VC6` voice, `VLC` header, `TLC` terminator) and
  `[SLOT1]` its slot; the link control printed after a terminator does not start the call again. The service
  options byte (bit 6, privacy) and the link control opcode (0 group, 3 unit to unit) are decoded
  per the DMR specification.
- `call.rs` is the pure call state machine (one call per DMR slot, start, refine, end, mute),
  `survey.rs` what was heard besides calls (radios, messages, positions, the trunking system),
  `choice.rs` the slot selection (on TETRA's selector; the timeline is TETRA's too).
- `mod.rs` locates and starts the tool (via `stdbuf -o0`), feeds it the `samples` frames, resamples
  its 8 kHz voice and sends events, status and audio to the host. A tool that dies ends the plugin
  with an error (the last lines of its output are in the message), so the host's supervisor
  restarts it. A missing tool does **not** end the plugin: it stays up and says so in its status.

## Tests

- `lines.rs` / `call.rs` / `mod.rs` unit tests: line parsing (DMR, dPMR, NXDN, colours, private and
  group calls, privacy bit, algorithm, terminators, chatter), the call state machine, the colour
  code filter, retune, slot selection, configuration
  and the search for the tool.
- `tests/dsd_golden.rs`: **golden parser test.** Transcripts of the tool's log
  (`tests/dsd/transcripts/*.log`) must give exactly the events in `*.expected.json`, and every event
  must satisfy the events and status schemas. `dmr-simplex`, `dmr-repeater`, `dmr-talker` and
  `dmr-data` are **captures of a real `dsd-fme`** decoding the synthetic signals of
  `scripts/gen-dmr-iq.py`; the others (another DMR layout, a privacy header with ANSI colours,
  Capacity Plus, Tier III neighbours, LIP, NXDN with a release, dPMR ending by silence) are written
  by hand.
- `tests/dsd_plugin.rs` against a fake host with a **stand-in for dsd-fme** (`tests/dsd/fake-dsd-fme`,
  needs `python3`, replays the transcripts and writes one sine per slot as "voice"): each selection
  hears its slot, the control message, a retune, calls on both slots
  announced, played and closed, the tool's command line, an encrypted call withheld (and played
  with `mute_encrypted: false`), a vanished transmitter, `audio: false`, the tool named by
  `SUPERHET_DSD_FME_PATH` only, a dying tool, **the missing-tool state** (status `missing`, the
  places searched, the plugin stays up and ends cleanly), and the manifest.
- `the_real_tool_*` in the same file run **your own `dsd-fme`** end to end on those signals (who, slot,
  encryption, end of call, the audio of the chosen slot, alias, position, text message). They are skipped unless you name it:
  `SUPERHET_TEST_DSD_FME=/path/to/dsd-fme cargo test -p superhet-plugin-adapters --test dsd_plugin`
  (needs `python3` with numpy).
- `plugins/dsd` schemas: `crates/superhet-plugin-protocol/tests/shipped_plugin_configs.rs`.
- Web (vitest): model, event rendering, "now talking" with two slots, the missing-tool notice, the
  dock, the three picker modes of one plugin.

## Not verified

Checked with a real `dsd-fme` (branch `audio_work`, commit 44422a1, built with
`scripts/build-dsd-fme.sh`) on synthetic DMR signals: the command line (`-i - -o - -fs -Z`), the log
on stderr, the voice format (8 kHz s16le, two channels), simplex and repeater calls in both slots,
group and private calls, the encryption flag, the privacy header, the terminator, talker alias,
position in link control, a text message, an LRRP position, a Tier III system broadcast and grant,
and Connect Plus grant and neighbours. Still assumptions:

1. **NXDN and dPMR.** Their log lines and mono voice output are taken from the sources of `dsd-fme`,
   not from a running decode.
2. **Capacity Plus, XPT, the short link control site lines, Tier III neighbours, UDT, LIP, NMEA
   positions, encrypted data** are parsed after
   the sources of `dsd-fme` only.
3. **The synthetic signals are not real radios.** Vendors add their own layouts.

Open: a real DMR recording (an amateur repeater, DMR hotspot or a DMR-MARC / BrandMeister network
channel on 70 cm) through an RTL-SDR, to confirm call start, slot, IDs, colour code and the audio.
