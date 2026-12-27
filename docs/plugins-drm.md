# DRM plugin (Digital Radio Mondiale, Dream)

`org.superhet.decoder.drm` (`plugins/drm`), decision record ADR-0038. A non-exclusive,
framed-transport decoder around **Dream 2.4** (Drm-tools/dream, GPL-2.0-or-later) for DRM30, the
digital broadcast mode of long, medium and short wave. Dream and its AAC decoder run as separate
processes; the plugin only feeds them and reads what they report.

## Read this first: what you need to receive DRM

- **A receiver that reaches HF.** DRM lives on long wave (148-283 kHz), medium wave (526-1606 kHz)
  and short wave (2-30 MHz). An RTL-SDR does not tune there without an **upconverter** or **direct
  sampling** (`docs/hf-comfort.md`), and the v5 is poor at direct sampling. The plugin cannot work
  around that; without a signal it sits in "Searching for a DRM signal".
- **An antenna and a band that is open.** DRM needs about 15-20 dB SNR in the channel for the usual
  16/64-QAM modes. Shortwave stations fade and change schedule; a station can come and go.
- **A wide enough VFO.** DRM channels are 4.5, 5, 9, 10, 18 or 20 kHz wide (9 / 10 kHz are the
  common ones). Put the VFO on the **centre** of the channel and set its bandwidth to the width; the
  digital select starts at 10 kHz. A narrower VFO cuts the signal, a wider one only costs SNR.

## What it does

- **Taps a VFO.** The VFO's complex baseband (`input.kind = iq`, `cs16`, 48 kHz) is Dream's input
  (`-I -`, "I/Q positive, 0 Hz IF"; `invert = true` switches to the mirrored spectrum). Several
  receivers on different VFOs are separate instances, each with its own Dream.
- **Plays the audio.** Dream's decoded audio (mono, 48 kHz) goes out as an ordinary plugin audio
  stream (pseudo VFO `InstanceInfo.audio_vfo`, `docs/protocol-audio.md`, "Plugin audio"), like DAB.
  The receiver's own audio, which would be OFDM noise, is muted while the decoder runs.
- **Events** (decoder history like every plugin event, `docs/api-decoder-events.md`; schema
  `plugins/drm/schema/events.json`):
  - `drm.signal`: lock gained or lost, with SNR, MER, mode and bandwidth.
  - `drm.mode`: robustness mode (A-D), bandwidth, MSC / SDC modulation, protection levels,
    interleaver, number of audio and data services.
  - `drm.service`: one per service of the multiplex (and again when it changes): id, label, audio or
    data, codec (AAC, HE-AAC, HE-AAC v2, xHE-AAC, Opus), mono / stereo, net bit rate, `selected`,
    `playable`.
  - `drm.text`: the text message of the selected service.
- **Status document** (`GET /api/v1/plugin-instances/{id}/status`): `tool` (state `ready`,
  `missing`, `unsupported`, `failed`; searched places; codecs), `locked`, `signal` (SNR, MER,
  Doppler, delay), `stages` (time, frame, FAC, SDC, MSC: none / ok / crc / error), `mode`,
  `services`, `text`, `time_utc` (the multiplex's clock), `if_level_db`. The web UI panel
  (`web/src/drm/`) shows the station with its codec, bit rate and text message, the mode, SNR / MER,
  all six sync lamps (IO, time, frame, FAC, SDC, MSC), the other services of the multiplex, the
  transmission details (WMER, Doppler, delay spread, IF level, DC carrier position, sample rate
  offset, interleaver, SDC modulation, protection levels, service counts) and a "Needs Dream" notice
  while the tool is missing.
- **Config** (`plugins/drm/schema/config.json`, all optional): `audio` (default true; false decodes
  and reports but plays nothing), `invert` (default false), `mlc_iterations` (0-4, default 1; more
  iterations decode weaker signals and cost CPU).

## The tool: where it comes from

The Superhet image contains Dream **2.4.0pre9** at `/usr/bin/dream` and `libfaad_drm`
(`/usr/local/lib`), both built from pinned commits in the Dockerfile stage `dream` and checked by a
self-test against a recording (`docs/third-party.md`, `docs/licenses.md`). Licences: Dream
GPL-2.0-or-later, FAAD2-DRM GPL-2.0-or-later ("any non-GPL usage forbidden"), source in the pinned
upstream repositories.

"Code from FAAD2 is copyright (c) Nero AG, www.nero.com"

Outside the image the adapter looks for the tool in this order:

1. `SUPERHET_DREAM_PATH` (a file, or a directory containing `dream`; passed to plugins by the
   plugin host),
2. `PATH`,
3. `bin/dream` inside the plugin directory.

The tool must understand `--status-file` (Dream 2.4 or newer **built with `DEFINES+=USE_CONSOLEIO`**;
the project file leaves it off for the console build). Older builds are reported as
"unsupported", missing ones as "missing"; in both cases the plugin stays running, shows the places
it searched and does nothing else. Dream writes its settings and data files into its working
directory, so the adapter runs it in a private directory under `TMPDIR` that is removed afterwards.

## Limits (honest list)

- **Never tested with a real over-the-air DRM signal.** Decoding was only verified with a synthetic
  recording made by Dream's own transmitter; fading, interference and real broadcasters are untested.
- **xHE-AAC is not decoded.** It needs fdk-aac, whose licence is incompatible with the GPL, so no
  Dream with it is distributed. The service is listed and marked as not playable. If you build
  Dream with fdk-aac for your own use and point `SUPERHET_DREAM_PATH` at it, the plugin notices the
  codec (stderr "Adding FDK codec") and plays xHE-AAC. HE-AAC and HE-AAC v2 are decoded by FAAD2 where
  the DRM branch supports them (the self-test covers plain AAC only).
- **No language, country, slideshow, Journaline or EPG.** Dream's headless status interface does not
  report them and the console build has no MOT / Journaline output. Text messages and the service
  label are shown.
- **No service switching.** Dream selects a service only through its terminal keys; the plugin plays
  the first audio service and lists the others.
- **Pre-release pin.** `2.4.0pre9` is the newest tag upstream; it is a pre-release and the pin is
  raised deliberately.
- **A tool that stops reporting** (no input, hung) is shown as no signal after about 8 seconds.
- **Dream does not exit at the end of its input**; the adapter stops it when the plugin stops.
- **Patents.** AAC audio codecs are covered by patents in some countries. The install notice says
  so; Superhet takes no position, you are responsible for how you use it.

## Tests

- `crates/superhet-plugin-adapters` unit tests: status parsing, debouncing, arguments, tool search.
- `tests/drm_plugin.rs`: the real adapter behind the fake host with a stand-in `dream` that replays
  recorded status documents (station, xHE-AAC, a dying tool, an old Dream, a missing tool, config
  errors). Always runs.
- `tests/drm_golden.rs`: real Dream through the real adapter on a synthetic recording (mode B,
  10 kHz, 64-QAM, AAC service "Superhet Test", 440 Hz tone): checks lock, mode, label, codec,
  bit rate, SNR and the tone in the audio. Skipped without Dream. How the recording was made:
  `crates/superhet-plugin-adapters/tests/drm/README.md`.
- The image build runs the same recording through the built Dream (`deploy/docker/dream-selftest.py`).
