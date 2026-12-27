# TETRA receive plugin (TMO and DMO, voice with your own ETSI codec)

`org.superhet.decoder.tetra` (`plugins/tetra`), decision records ADR-0021 and ADR-0041 (and ADR-0004,
ADR-0018). A non-exclusive, framed-transport decoder for **TETRA**: the trunked mode (TMO) downlink
and **direct mode (DMO)**. TMO gives the cell, its neighbours, calls with subscriber and group numbers, short data and status messages, the encryption
flags, and the voice of clear-mode calls; DMO the calls, messages and voice between radios, also
through a repeater or gateway (below). It is built for **your own TETRA equipment** (a cell you
run, a test network); public-safety and other organisations' networks are not what it is for (see the
legal notes).

**What this repository contains and what it does not.** The plugin, its adapter
(`crates/superhet-plugin-adapters/src/tetra/`), its own pi/4-DQPSK demodulator and the web UI contain
**no ETSI codec code and no encryption code**. `tetra-rx` of osmo-tetra-sq5bpf (AGPL-3.0) is built
into the image as a separate process. The **ETSI TETRA speech codec** (EN 300 395-2 reference
code, `cdecoder` and `sdecoder`) is **not** in the repository, the image, the CI or any release and the
plugin **never downloads or builds it**. You obtain and install it yourself; until you do, the plugin
decodes everything else and the panel says "voice needs the ETSI codec".

## What it does

- **Taps a VFO as complex baseband.** Bind it to a receiver on the downlink carrier. The VFO is a
  25 kHz channel; the host hands the plugin its IQ at 144 kHz (`cf32`, 8 samples per symbol). TETRA is
  pi/4-DQPSK at 18 ksym/s (36 kbit/s) in 25 kHz channels. The web UI sets the VFO to NFM, 25 kHz,
  squelch off; the NFM audio itself is noise and is muted while the decoder runs.
- **Demodulates itself** (`phy.rs`): root-raised-cosine matched filter (alpha 0.35), feed-forward
  symbol timing, differential detection, the carrier offset taken out of the phase steps (capture
  range about plus/minus 2.25 kHz, the point where a phase step becomes ambiguous). The bits go to
  `tetra-rx`, which finds burst and frame sync, decodes MAC/LLC/MLE/CMCE and reports over a local UDP
  socket.
- **Events** (schema `plugins/tetra/schema/events.json`, in the decoder history like every plugin
  event, `docs/api-decoder-events.md`):
  - `tetra.cell`: MCC, MNC, colour code, location area, downlink and uplink carrier, `encryption`
    (`none`, `air-interface`, `unknown`: what the system information announces),
    `encrypted_traffic_seen`, `encryption_modes` (the MAC modes 1..3 that were seen), the CCK
    identifier when broadcast, the BS `services` (voice, circuit-mode data, air interface encryption,
    ...). Sent when the cell is first seen and whenever something about it changes.
  - `tetra.neighbour`: neighbour cells from the network broadcast (carrier, uplink, MCC, MNC, LA, the
    serving cell's number for it). Sent when a neighbour is new or its identity changes.
  - `tetra.call.start` / `tetra.call.end`: `cid` (call identifier), `usage` (traffic channel), `dst`
    (called party: the group (GSSI) of a group call), `src` (calling party named by the set-up),
    `talker` (who got the right to transmit last), `encrypted`; when known also `call_type`
    (individual, group, acknowledged group, broadcast), `priority`, `duplex`, `end_to_end`,
    `encryption_mode`, `call_owner`, `tx_grant`, `tx_request_allowed`, `encryption_control`,
    `notification`, `carrier_hz` and `slots` of the channel allocation. The end event adds
    `duration_ms`, `voice_ms` (voice on the air, 60 ms per traffic slot), `audio_ms` (voice handed to
    the codec), `muted`, `reason` (`release`, `lost` after 12 s without a sign of life, `new-call`,
    `stop`) and the network's notice text.
  - `tetra.sds`: short data messages (source, destination, protocol identifier, text of text
    messages, the decoder's one-line description; `lat`, `lon` and `speed_kmh` of a location report).
    `tetra.status`: status values.
  - Repeats of the same SDS or status within 5 s are one event (the cell repeats them).
- **Voice.** The traffic-channel blocks `tetra-rx` sends go through the ETSI `cdecoder` and
  `sdecoder` (two processes joined by a pipe); the 8 kHz speech is resampled to 48 kHz mono and goes out
  as an ordinary plugin audio stream (pseudo VFO `InstanceInfo.audio_vfo`, `docs/protocol-audio.md`,
  "Plugin audio"). Listeners can hear it like M17/DMR (`GET /api/v1/plugin-streams`).
- **Encryption.** A call is flagged `encrypted` when the MAC header of one of its PDUs carries an
  encryption mode other than clear, or its set-up announces end-to-end encryption. By default (`mute_encrypted`) its audio is **not played**. **Nothing
  is decrypted, no keys are handled, no TEA code is present**, and the content of encrypted PDUs is not
  interpreted (`tetra-rx` runs without `-e`), so the parties of an encrypted call are often unknown.
  What the cell broadcasts about encryption is shown as it is (air interface encryption on or off);
  the *class* (1/2/3) and the algorithm (TEA1..4) are **not** distinguished: the decoder does not
  expose them.
- **Status document** (`GET /api/v1/plugin-instances/{id}/status`, schema
  `plugins/tetra/schema/status.json`), below. The UI polls it once a second.

## Status document

Members are only ever added, so an older document still reads. Absent means unknown; nothing is
guessed. Every list is capped and ages out, which bounds the document to a few tens of kilobytes.

| Member | Content | Cap, age |
|---|---|---|
| `tool`, `codec` | `tetra-rx` (`ready`, `missing`, `failed`, `unused`) and the codec (`ready`, `missing` with the places searched, `failed`, `disabled`) | |
| `signal` | `sync`, `offset_hz`, `sync_since_unix_ms`, `burst_rate` (TMO bursts per second over 5 s; a continuous downlink has about 71); in DMO `channel`, `slot`, `frame`, `level_dbfs` of the last synchronisation burst | |
| `cell` | as `tetra.cell`, plus `load` (1 low, 2 medium, 3 high) | the serving cell |
| `neighbours` | as `tetra.neighbour`, plus `load`, `synced`, `last_seen_unix_ms` | 32, 10 min |
| `slots` | downlink use of the four timeslots of the carrier (`unallocated`, `assigned-control`, `common-control`, `reserved`, `traffic`), from the access assignment; a change counts when read twice | 4, 10 s |
| `channels` | channel allocations: carrier, timeslots, SSI, usage marker, direction, count | 16, 60 s |
| `ssis` | groups and radios heard: `kind` (`group`, `subscriber`, `unknown`), call and message counts, last partner, what was heard last, encrypted | 100 (the longest silent goes first), 1 h |
| `pdus` | CMCE and mobility management PDUs by the decoder's name, with counts | 32 names |
| `timeline` | per timeslot, what it carried in the last 120 s (below) | 200 segments |
| `audio` | the voice selection and the call that is heard (below) | |
| `now`, `last`, `calls`, `messages`, `presence` | calls on the air (DMO ones with `channel` and `level_dbfs`), the last finished call, totals, the repeater's or gateway's presence signal | |

When the cell changes (another MCC, MNC or colour code, another downlink carrier or location area)
the neighbours, slots, allocations and PDU counts are dropped; `ssis` stays unless the network
(MCC/MNC) changed. A direct mode synchronisation drops all of it.

Where it comes from: the datagrams of `tetra-rx`, and for neighbour details, cell load, timeslot
use, allocations, set-up details, the CCK identifier and mobility management PDUs its console output.
An SSI is called a group only when a set-up said so. Encrypted MAC headers give no allocation and no
mobility PDU.

### Timeline

`timeline` is a list of segments, by slot and then time: `slot` (1 to 4), `use` (as in `slots`),
`from_unix_ms`, `to_unix_ms` (absent while it lasts) and, when known, the call in it: `call`, `dst`,
`talker`, `encrypted`.

- A change of use counts once it was read twice, as for `slots`. A segment ends when the slot was
  not read for 10 s or the cell is no longer heard (4 s without a burst); it ends where the slot was
  last read, and the gap stays a gap. A talker change starts a new segment; details learnt later
  about the same call are filled into the running one.
- A call is in a slot only when the cell **allocated** it that slot on this carrier (a channel
  allocation naming the call's usage marker or called party). "This carrier" is where the receiver
  is, within 12.5 kHz; it may be the main carrier or a traffic carrier. The plugin host says where
  that is, also after every retune of the VFO (`tuned`, `docs/plugin-contract.md`). An allocation
  of a slot takes it away from every other call.
- **Retuning** by half a carrier spacing or more (counted from where the history began): the calls
  end (`lost`), timeline, slot readings and allocations are dropped, and reports of `tetra-rx` are
  ignored for 500 ms while it works off the old samples. No restart is needed; calls on the new
  carrier are attributed from their first allocation. With a device daemon that does not report the
  frequency, the start `freq_hz` applies until the cell changes, after which no call is put into a
  slot. `tetra-rx` does not report the usage
  marker per timeslot, so a call whose allocation was not received (late entry) is in no segment:
  the slot shows `traffic` without a call.
- The timeline is dropped when the cell changes. Calls still open then end with reason `lost`.
- Direct mode: segments carry `mode: "dmo"`, `channel` (`A` or `B`) and `slot: 1` (speech is in slot
  1 of its DM channel's frames); `use` is `traffic` while somebody transmits and `reserved` while the
  call is held without a transmission.

### Which call you hear

The speech codec keeps state from block to block and takes one stream, so **exactly one call is
heard at a time**; voice of other calls is never handed to it. The selection:

| `mode` | Hears |
|---|---|
| `auto` (default) | the current call until it ends, then for 3 s only a follow-up call to the same group or subscriber, or the answer of an individual call (hang time), then the next clear call with voice: preferred SSIs first (in list order), then by call priority, then the one that was there first |
| `slot` with `slot: 1..4` | the call allocated that timeslot; calls with an unknown slot are not guessed |
| `ssi` with `ssi` | calls that group or subscriber takes part in (as called party, caller or talker) |

`blocked` (never heard) and `preferred` (go first) are lists of up to 64 SSIs and apply in every
mode. A call whose parties are not known (the set-up was missed: late entry) cannot be matched
against `blocked`: it is heard until signalling names them, and dropped then if one is blocked.
Nothing interrupts a current call, not even a higher priority or a new selection that still allows
it.

The codec is not restarted between calls. The speech decoder therefore starts a new call with the
state left by the previous one, and with a buffering codec build the tail of the previous call may
come first. How audible the first frames are was **not measured**: there is no codec in the tests. Encrypted calls are withheld
(with `mute_encrypted`, the default) and do not take part in the choice.

The end of a call can be missed on the air. A call that sent no voice for 3 s (`auto`) or 1 s
(`slot`, `ssi`) therefore no longer keeps another one from being heard, although it is listed as
running until it ends or times out.

Change it **while the decoder runs** with `POST /api/v1/plugin-instances/{id}/control` (role
`operator` and change access to the device, as `reconfigure`; audited as `plugin.control`, which
records the message including its SSIs). The body is the complete selection; omitted lists are empty:

    {"cmd": "voice", "mode": "slot", "slot": 2, "blocked": [9001], "preferred": []}

Receiver, cell, calls and timeline are untouched, unlike `reconfigure`, which restarts the process.
The change is not stored: after a restart the config key `voice` (the same shape without `cmd`)
applies again. An invalid message is logged by the plugin and changes nothing; read `audio` back. An invalid
config key `voice` is logged and `auto` applies.

`audio` has `mode`, `selected_slot` / `selected_ssi`, `blocked`, `preferred`, then either `call` (the
heard one) and its `slot` when known, or `silent`: `disabled`, `no-codec`, `no-call`, `no-voice` (a
matching call without speech on this carrier), `hang`, `encrypted`, `slot-unknown`, `not-selected`.
Each call in `now` has `audio`: `heard`, `withheld` or `not-selected` (absent when there is no
working codec and the call is not withheld).

## Direct mode (DMO)

`tetra-rx` has no direct mode, so the adapter receives it itself (`tetra/dmo/`, constants and layouts
in `docs/tetra-dmo-notes.md`). Tune a receiver to the DMO frequency and start the plugin as for TMO.

- **Operation:** radio to radio, through a repeater (type 1A on one frequency; of a two-frequency
  repeater or gateway you hear the frequency you tuned), and through a gateway.
- **Calls:** `tetra.call.start` / `tetra.call.end` with `mode: "dmo"`, `via` (`direct`, `repeater`,
  `gateway`), `repeater_address` / `gateway_address`, `src`, `dst`, `talker` (absent while a new
  master uses a pseudo SSI and DM-INFO has not named it), `call_type` (`group`,
  `individual`), `mcc`, `mnc`, `encrypted`, `end_to_end`; `cid` and `usage` do not exist in DMO. A call
  lasts over the changeovers of a conversation and ends on release, end of the reservation, or
  `lost` after 4 s of silence. A call joined in the middle starts at the next occupation message
  (every sixth frame, about a third of a second).
- **Short data:** `tetra.sds` (text messages in Latin-1 or UCS-2, other data as hex) and
  `tetra.status`, also when fragmented over several slots.
- **Voice:** clear speech calls go to the same codec pipe in the same block format as TMO. A slot of
  which signalling stole one half is not played (60 ms gap). Frame 18 carries no speech. Without the
  DSB of a transmission nothing can be descrambled.
- **Encryption:** air interface encryption (any class) and end-to-end encryption are flagged, the
  audio withheld (`mute_encrypted`), nothing decrypted or interpreted. With class DM-2-C only the
  fact of an encrypted transmission is known.
- **Status document:** `signal.mode = "dmo"` while synchronisation bursts arrive; `presence` (`via`,
  address, `state`) while a repeater or gateway sends its presence signal; `tool.state = "unused"` in
  `dmo` mode.
- **Sensitivity (synthetic, additive white noise only):** 99 of 100 synchronisation bursts decoded at
  Es/N0 8 dB, 55 at 6 dB, 6 at 4 dB; offsets up to plus/minus 1.5 kHz and any timing; raw speech bit
  error rate (before the codec's correction) 3.5 % at 8 dB, 1.1 % at 10 dB, 0.15 % at 12 dB. No false
  decode in 60 s of pure noise. Fading, phase noise and real transmitters were **not** tested.
- **CPU:** the adapter's own share, measured on the same IQ (white noise, one core of a desktop x86
  under load): `tmo` 1.9 %, `auto` 2.5 % while no direct mode signal is there (about a third more;
  `tetra-rx`, which runs in both, is not in these numbers). While direct mode is received the normal
  burst search adds to it (about 1 % of a core). `cargo test --release --test tetra_dmo cpu --
  --ignored --nocapture` prints it.
- **Not reported:** circuit mode data calls' content, packet data, SDS-TL delivery reports, gateway
  registration.

## Installing the ETSI codec (you do this, for voice)

The speech codec is third-party reference code published by ETSI under its own IPR terms; it is
not under a free licence and must not be redistributed by this project. Obtain it from ETSI
(EN 300 395-2, the reference C source in the download `en_30039502v010301p0.zip`; see the
Osmocom TETRA wiki page "Speech Codec" for the procedure that the osmo-tetra community documents,
and mind the terms you accept there), build `cdecoder` and `sdecoder` yourself, and put both
executables into one directory. Superhet only needs that directory:

1. `SUPERHET_TETRA_CODEC_DIR` names it. The plugin host passes this one variable (and
   `SUPERHET_TETRA_RX_PATH`) on to plugins (`docs/plugin-contract.md`). There is no other search
   path: not `PATH`, not the plugin directory.
2. The directory must contain executable files `cdecoder` and `sdecoder`. They are started as
   `cdecoder /dev/stdin /dev/stdout | sdecoder /dev/stdin /dev/stdout`; wrap them in scripts of the same
   names if your builds take their arguments differently, or buffer too much (below).

The shortest way is to let a script do the building, from the archive **you** downloaded:

    scripts/build-tetra-codec.sh ~/Downloads/en_30039502v010301p0.zip ~/tetra-codec

It checks that the archive is the published one, applies the build fixes of the osmo-tetra community,
compiles in a throwaway container with the image's base, makes the programs write frame by frame, tests
them with a tone and prints the `compose.override.yaml` to use. Keep the result to yourself.

With the container setup the directory has to be visible to the `superhet-pluginhost` container and
the programs runnable in it (`debian:bookworm-slim`; build them static or against bookworm's glibc), for
example in a `compose.override.yaml`:

    services:
      superhet-pluginhost:
        environment:
          SUPERHET_TETRA_CODEC_DIR: /opt/tetra-codec
        volumes:
          - /home/you/tetra-codec:/opt/tetra-codec:ro

Restart the decoder after installing; "voice needs the ETSI codec" goes away on the next start. Without
the codec the plugin is useful anyway: it keeps running, decodes everything else and reports
`codec.state = "missing"`. `audio: false` in the instance config starts without the codec on purpose.

`tetra-rx` is part of the image (`/usr/bin/tetra-rx`). Outside the image, put it on `PATH` or point
`SUPERHET_TETRA_RX_PATH` at it (a file or a directory containing it); the plugin sets
`TETRA_HACK_PORT` and friends itself.

## Using it

Web UI: pick **TETRA** in the **Digital** select of the tuning strip (operators and admins) after
tuning onto the downlink carrier of the cell; the receiver is set to NFM, 25 kHz, squelch off and the
plugin starts on it. The first start asks you to confirm the plugin's notice (it repeats the legal
points below). The output dock shows:

### The TETRA monitor

- **Cell line**: sync state, network (MCC/MNC), location area (LA), colour code (CC), cell
  load, number of neighbour cells and reception (frequency and carrier offset are in the **Cell**
  tab and the tooltip), plus a badge when the cell announces
  air interface encryption or encrypted traffic was seen.
- **What you hear**: one sentence names the call that is heard, or why nothing is (no call, call
  encrypted, held timeslot empty, no codec, ...). It shows what the decoder reports in `audio`; a
  change it does not take over within 4 s is reported as such.
  After a retune it says "Retuned, waiting for the cell" until the new carrier has been read
  (at most 8 s); the decoder needs no restart.
- **Timeslots**: four lanes with the last 60 or 120 s, one colour per group, encrypted traffic
  hatched and labelled, a thin mark for control channel use. Click a timeslot to hold it (click
  again or **Auto** to follow the calls). Calls whose timeslot the cell did not announce are listed
  below the lanes. In direct mode there is one lane with the DM channels A and B.
- **Calls**: calls on the air first, then finished ones; **More** shows every field of a call.
- **Neighbours**: sortable, with load and last seen; **Tune** moves the selected receiver there.
- **Groups** (groups and radios): everybody heard, with **Prefer** and **Block** (the `preferred` and `blocked`
  lists of "Which call you hear").
- **Cell**: everything about the serving cell and the signal with a short explanation each, the
  services, the codec and `tetra-rx` state, timeslot use, channel allocations and the signalling seen.
- **Messages**: short data messages (SDS) and status messages.

Listeners and guests see the same with the controls disabled and the reason. The choices made in the
monitor are not stored in the instance configuration: after a restart of the decoder (also when
switching between Auto, TMO and DMO) the config key `voice` applies again.

Times in the status are server time; the browser works out its offset from the HTTP `Date` header and
`updated_unix_ms` of the status reply, to within about a second or better. While the codec is missing,
one line says so and links here; it can be dismissed per browser.

API: start with `POST /api/v1/plugin-instances` (`plugin_id`, `device`, `vfo`, `freq_hz`, `config`);
change settings with `.../reconfigure`. In the web UI, the select next to the Digital mode switches a
running decoder between Auto, TMO and DMO:

| Config key | Default | Effect |
|---|---|---|
| `mode` | `auto` | `auto` receives TMO and DMO; `tmo` or `dmo` only one (`dmo` does not start `tetra-rx`) |
| `audio` | `true` | `false` does not start the codec: signalling only |
| `mute_encrypted` | `true` | do not play the audio of calls flagged as encrypted |
| `voice` | `{"mode": "auto"}` | which call is heard at the start ("Which call you hear"); the control message changes it while running |
| `invert` | `false` | conjugate the input, for a receiver chain that mirrors the spectrum (if nothing syncs on a signal you know is there, try it) |

## Legal notes (read before you use it)

- **Receive only.** The plugin cannot transmit. It does not decrypt: encrypted calls are flagged and
  withheld, nothing more; no keys, TEA code or key-recovery of any kind is in this project.
- **Your own network.** The design target is your own cell and equipment. Networks of authorities and
  organisations with security tasks (BOS) and commercial operators are not yours to listen to, and
  their traffic is largely encrypted.
- **Your responsibility.** Whether you may receive and decode TETRA, and whether you may listen to
  voice, depends on the country and on what is received. In Germany, for example, the eavesdropping
  ban of section 5 TDDDG (formerly TTDSG) forbids listening to or passing on the content of radio
  traffic that is not meant for you or the public; that is mentioned here as a pointer, not as legal advice. The
  project takes no position and keeps the responsibility with you.
- **The codec.** The ETSI reference code is published under ETSI's IPR terms and is part of a standard
  with essential patents. That is why this project does not ship, download, build or link it
  (ADR-0005, ADR-0018) and why the plugin asks you to install it yourself. Whether you may build or run
  it depends on those terms and on where you live; read what you accept when you download it.
- **Personal data.** Subscriber and group numbers, call times and short messages are kept in the
  decoder history until the retention period ends (`SUPERHET_EVENT_RETENTION_DAYS`). Do not share what
  you hear without checking the rules where you live.

## Limits you will notice

- **TMO downlink only.** The uplink of a cell is not received, so in TMO you see the base station's
  side of calls. In `auto` mode `tetra-rx`'s reports are ignored for 10 s after a direct mode
  synchronisation burst, because it takes such a burst for a cell's; the very first one may still
  show up as a cell before it is dropped.
- **Tune accurately and give it a signal.** The demodulator corrects about plus/minus 2.25 kHz, which an
  RTL-SDR with an uncorrected clock at 400 MHz can exceed (1 ppm is 400 Hz). Use the device's ppm
  setting. Weak signals fail without warning: there is no soft decision, the decisions are hard, and
  `tetra-rx` needs several error-free bursts to sync.
- **Registrations are not reported as events.** `tetra-rx` only prints the name of a mobility
  management PDU and the address it went to; that is counted in the status document (`pdus`, `ssis`),
  its content is not decoded.
- **No bit error rate, and no usage marker per timeslot.** `tetra-rx` reports neither, and its access
  assignment is not error corrected. A patch to `tetra-rx` could add a BER figure from the channel
  decoder, a timeslot map with usage markers as a datagram, decoded registrations (location update,
  group attachment), the disconnect cause and calling party's network in the datagrams, neighbour
  details as datagrams instead of console text, and AFC (it only sends it for float input). It would
  also fix a buffer overrun in its neighbour datagram. None of that is patched here.
- **Console text is a weaker source than the datagrams.** It is formatted for people, buffered (it
  can lag the datagrams) and contains message texts, so a crafted message could imitate a line.
- **A call is known by its set-up.** If the receiver tunes in during a call the call starts from its
  first voice block, without parties until a late-entry set-up or transmit grant names them.
- **Voice latency and tails depend on your codec build.** The ETSI programs use C stdio on the files
  they are given; on a pipe that is block buffered, so speech arrives in bursts of a quarter of a second
  and the last words of a call can wait for the next call. `stdbuf` does not help, because the programs
  open `/dev/stdout` themselves. `scripts/build-tetra-codec.sh` makes them write frame by frame. The
  adapter drops voice blocks rather than lag when the codec is slow.
- **Listeners can hear it.** The instance and its audio stream are announced to listeners (and guests
  while the guest policy shows decoder output) through the read-only `GET /api/v1/plugin-streams`; only
  operators start and control it.
- **The datagram format of the fork is not a stable interface.** The image pins the commit.
  Unrecognised datagrams are ignored.

## How it is built

`superhet-plugin-adapter tetra` (`crates/superhet-plugin-adapters/src/tetra/`):

- `phy.rs`: the TMO demodulator (`Demod`) and, for tests, a transmitter (`modulate`).
- `dmo/`: direct mode: `burst.rs` (detection and demodulation), `coding.rs` (CRC, RCPC, interleaver,
  scrambler, speech block), `pdu.rs`, `sds.rs`, `call.rs` (calls, slot timing, colour code),
  `mod.rs` (wires them; no I/O).
- `tetmon.rs`: parser of the `tetra-rx` datagrams (`TETMON_begin FUNC:... TETMON_end`, the `TRA:` voice
  datagram) and of the console lines the datagrams leave out.
- `survey.rs`: the capped, ageing lists of the status document and the burst rate.
- `voice.rs`: which call's voice goes to the codec; `timeline.rs`: the per-timeslot history.
- `call.rs`: the pure state machine (cell, neighbours, calls by call identifier and traffic channel,
  encryption, repeat suppression, sync).
- `mod.rs`: locates and starts the processes, wires them (bits to `tetra-rx`'s stdin, a loopback UDP
  socket back, voice blocks to the codec pipe) and talks to the host. A decoder that dies ends the plugin
  with an error so the host restarts it; a missing decoder or codec does **not** end it.

Dockerfile stage `tetra` builds `tetra-rx` from the pinned commit of osmo-tetra-sq5bpf (AGPL-3.0) with
Debian's `libosmocore`, and decodes osmo-tetra's own test burst as a self-test; the `etsi_codec-patches`
directory of the fork is not used and not copied (`docs/third-party.md`).

## Tests

- `phy.rs` unit tests: filter, phase-step mapping, and **bit-exact recovery of osmo-tetra's own test
  burst** (`tests/tetra/sync-burst.bits`, made by `build_sb()` of its `conv_enc_test.c`) from a synthetic
  transmitter at every sampling phase, with carrier offsets of plus/minus 2 kHz, with noise, mirrored
  with `invert`.
- `tetmon.rs` / `call.rs` / `mod.rs` unit tests: every datagram kind, padding and garbage, the call
  state machine (set-up, repeats, transmit grants, release, a call from voice alone, a channel
  reused, encryption and muting, idle timeout), repeat suppression, sync loss, configuration and the
  search for the decoder and the codec.
- `voice.rs` / `timeline.rs` / `call.rs` unit tests: two calls at once, hang time, priority and
  preference, fixed slot and SSI, block list, encrypted calls, segments, slot gaps, cell change.
- `tests/tetra_golden.rs`: **golden event test.** Transcripts of the datagrams
  (`tests/tetra/transcripts/*.udp`) must give exactly the events in `*.expected.json`, every event
  validated against the schema. `generator-sync.udp` is **captured**: a real `tetra-rx` (built from the
  pinned commit) decoded the generator burst (MCC 262, MNC 42) and sent these datagrams. The others are
  written by hand (group call, encrypted call, neighbours with SDS and status).
- `tests/tetra_plugin.rs` against a fake host with a **stand-in for `tetra-rx`** (`tests/tetra/fake-tetra-rx`,
  needs `python3`; it replays the transcripts as UDP datagrams and records the bits it gets) and
  **stand-ins for the codec** (`tests/tetra/codec`, a sine): the host feeds the generator burst as real
  modulated IQ, so the adapter's demodulator runs and the test checks the bits the decoder received; call
  announced, played and closed; the **missing-codec state** (all events, no audio, `codec.state =
  "missing"`); `audio: false`; a broken codec; an encrypted call withheld (and played with
  `mute_encrypted: false`); neighbours, status and SDS once each; the decoder named by
  `SUPERHET_TETRA_RX_PATH` only; a dying decoder; the **missing-decoder state**; the manifest.
- `tests/tetra_dmo.rs`: direct mode against `tests/dmo_air`, a transmitter written from the standard
  and separate from the decoder; the coding of both is also checked against osmo-tetra's TMO burst.
  Calls, late entry, changeover, repeater, gateway, encryption, stolen slots, fragmented short data,
  noise, offsets, sensitivity (`--release -- --nocapture` prints it). `tests/tetra_plugin.rs` also
  runs a direct mode call through the plugin, from IQ to events and codec input.
- `plugins/tetra` schemas: `crates/superhet-plugin-protocol/tests/shipped_plugin_configs.rs`.
- Web (vitest): model, event rendering, "now" with sync/calls/encryption, the missing-codec and
  missing-decoder notices, the dock, the picker mode.

## Not verified

No TETRA network, no real recording and no ETSI codec were available when this was written. What was
and was not checked:

- **Checked against a real `tetra-rx`:** it builds on Debian bookworm, decodes osmo-tetra's own generator
  burst, and sends `NETINFO1` (MCC and MNC as hexadecimal of the decimal value, `0106` is 262) and `ENCINFO1`
  as parsed here. The demodulator reproduces that burst bit-exactly from synthetic IQ.
- **Read from the sources only, never seen running:** every console line used (neighbour details,
  cell load, access assignment, allocations, set-up details, CCK identifier, mobility PDUs), the
  timeslot numbering derived from it, the bit layout of the basic service information, `FREQINFO2`,
  the location report text, and the layouts of `DSETUPDEC`, `DCONNECTDEC`,
  `DTXGRANTDEC`, `DRELEASEDEC`, `DSTATUSDEC`, `SDSDEC`, `FREQINFO1`, the generic PDU line and the voice
  datagram, the meaning of the usage marker as traffic channel, and `ENCR` as the encryption flag. The
  hand-written transcripts follow those layouts; they are not captures.
- **Not tested on air:** the demodulator against a real transmitter (real pulse shaping, phase
  noise, fading, a base station that is not continuous), the capture range and sync time, `invert`
  against a real chain, and what the host's 25 kHz channel filter (the VFO bandwidth) does to the
  outer part of the signal's roll-off.
- **The ETSI codec on received speech.** The command line (`cdecoder in out`, `sdecoder in out`, two
  processes on a pipe), the block format (690 `int16` in, 8 kHz s16le out) and the frame-by-frame output
  were checked with a real build and speech encoded by the same reference code; voice from the air was not.
- **Encryption detection is best effort:** a clear call on a cell that encrypts others, a missed
  encrypted header, or encrypted voice before its first flagged PDU play as noise.
- The ROADMAP P3 criterion 3 (PDUs match osmo-tetra/tetra-kit on reference recordings; DMO) is therefore
  **not** met: no recordings.
- **Direct mode was never received on air.** It is tested only against our own transmitter, written
  from the same standard.

Open: a recording of the user's own cell (SigMF) to turn into a golden test of the whole chain, a first
run with the real codec, a first run with a real direct mode radio, repeater and gateway, and a
stable event for registrations.
