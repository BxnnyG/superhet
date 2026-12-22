# DRM test fixtures

- `mode-b-10khz.cs8` – the golden recording: 7 s of a DRM30 signal, interleaved signed 8-bit I/Q
  at 48 kHz, centred on 0 Hz (what the plugin gets from a VFO). Robustness mode B, 10 kHz,
  64-QAM MSC / 16-QAM SDC, one AAC mono service labelled "Superhet Test" (id 4D2, about 21 kbit/s)
  carrying a 440 Hz tone with a 2 Hz amplitude wobble. It is **synthetic**: made with Dream's own
  transmitter, so there is no third-party content and no licence question. It is also the input of
  the image build's Dream self-test (`deploy/docker/dream-selftest.py`).
- `status/*.jsonl` – recorded Dream status documents (one per line, `Nx ` prefix repeats a line)
  that the stand-in tool `fake-dream` replays for the tests that do not need the real Dream.
- `fake-dream` – a Python stand-in with Dream's command line (`--help` mentions `--status-file`),
  driven by the `FAKE_DREAM_*` variables; `harness.rs` is the shared fake-host harness.

The tests: `tests/drm_plugin.rs` (stand-in tool, always runs) and `tests/drm_golden.rs` (real Dream
through the real adapter; skipped when Dream is not found via `SUPERHET_DREAM_PATH`, `PATH` or the
plugin's `bin/`). Run the latter with, for example,
`SUPERHET_DREAM_PATH=/opt/dream cargo test -p superhet-plugin-adapters --test drm_golden`
(add `LD_LIBRARY_PATH` if `libfaad_drm.so.2` is not in a system path).

## Regenerating the recording

Needs a Dream 2.4 console build (see the Dockerfile stage `dream`) **and a transmit-side AAC
encoder**: Dream's transmitter loads `libfaac_drm` (Drm-tools/faac_drm, built with meson). That
library is test tooling only and is never part of the image. Opus transmit did not work in the
pinned Dream, hence AAC.

1. Write `Dream.ini` into an empty directory:

       [Transmitter]
       sampleratesig=48000
       samplerateaud=48000
       robustness=RM_ROBUSTNESS_MODE_B
       spectocc=SO_3
       protlevel=1
       msc=CS_3_SM
       sdc=CS_2_SM
       ifformat=OF_IQ_POS
       iffreq=6000
       currenttime=CT_UTC

       [Transmitter Service 1]
       id=1234
       label=Superhet Test
       language=8
       codec=AAC
       audiomode=mono
       sbr=0
       audiosamplerate=24000

2. Make 8 s of stereo s16le audio at 48 kHz (a 440 Hz tone, amplitude 9000, wobbling 2 Hz between
   0.2 and 1.0) as `in.s16`, then run Dream as transmitter from that directory:
   `dream -n -t -I - -O - < in.s16 > tx.iq6000.s16` (stderr tells when a codec library is missing).
3. `make-recording.py tx.iq6000.s16 mode-b-10khz.cs8` shifts the 6 kHz IF to 0 Hz, crops to 7 s and
   quantises to 8 bit (672 000 bytes).
4. Check it: the golden test must pass, and `dream -n -c 6 -I - -O -mono --status-file s.json`
   fed with the file (paced in real time, see `dream-selftest.py`) must lock.
