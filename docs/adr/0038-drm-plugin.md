# ADR-0038: DRM receive as a decoder plugin around Dream

**Status:** accepted (2026-12-22)

## Context

1. Digital Radio Mondiale (DRM30, ETSI ES 201 980) is the digital successor of AM broadcasting on
   long, medium and short wave. Users of an HF-capable receiver (RTL-SDR with an upconverter,
   direct sampling, or another SDR) want to listen to it and see what a station sends (label, text,
   mode, signal quality), like DAB (ADR-0014).
2. Writing an OFDM / MLC / audio decoder ourselves is out of proportion. The maintained open
   implementation is **Dream** (Drm-tools/dream, GPL-2.0-or-later). Its latest tag is the
   pre-release `2.4.0pre9`. Debian packages neither 2.4 nor, in bookworm or trixie, Dream at all.
3. Dream decodes AAC through FAAD2 **with DRM support**, a branch upstream FAAD2 dropped
   (Drm-tools/faad2_drm, GPL-2.0-or-later). xHE-AAC needs fdk-aac, whose licence is not GPL
   compatible, so a Dream built with it cannot be distributed.
4. Dream 2.2 (SourceForge) is a GUI / TTY program without a way to feed it a stream or read its
   state. Dream 2.4 added raw IQ on standard input, audio on standard output and a JSON status
   file, which is what a plugin needs.

## Decision

- **First-party decoder plugin** `org.superhet.decoder.drm` (`plugins/drm`), adapter
  `superhet-plugin-adapter drm` (`crates/superhet-plugin-adapters/src/drm/`). Non-exclusive, framed
  transport, input `iq` / `cs16` / 48 kHz, bound to a VFO whose bandwidth is the DRM channel width
  (4.5, 5, 9, 10, 18 or 20 kHz, picked by the user). Audio goes back as plugin audio (pseudo VFO),
  the same path as DAB and the digital voice plugins.
- **Dream runs as a separate process** (`dream -n -c 6 -I - -O -mono --status-file ...`), so its
  licence does not touch ours. The adapter turns the status file (polled every 500 ms, debounced
  against flicker) into events `drm.signal`, `drm.mode`, `drm.service`, `drm.text` and a status
  document the UI polls (tool state, lock, SNR / MER, FAC / SDC / MSC stages, mode, services, text).
- **Dream and `libfaad_drm` are built into the image** from pinned commits (Dockerfile stage
  `dream`): both are GPL-2.0-or-later and can be redistributed with their source. The stage runs a
  self-test against a recorded DRM signal (`deploy/docker/dream-selftest.py`), so a broken build
  fails the image build instead of showing up at run time. The console build needs
  `DEFINES+=USE_CONSOLEIO`, which Dream's project file leaves off.
- **No fdk-aac in the image.** xHE-AAC services are shown (label, codec, bit rate) and flagged "not
  decodable"; a user who builds Dream with fdk-aac for private use points `SUPERHET_DREAM_PATH` at
  it and the plugin detects the codec (`codecs.xhe_aac` in the status). The same variable lets
  anyone replace the shipped Dream; a Dream without `--status-file` (2.2 and older) is reported as
  "unsupported" rather than started.
- **Golden test with a real signal.** There is no freely licensed DRM IQ recording, so the test
  signal is generated with Dream's own transmitter (mode B, 10 kHz, 64-QAM MSC, one AAC service
  "Superhet Test" with a 440 Hz tone) and stored as an 8-bit IQ file (672 kB). The test runs the
  real Dream through the real adapter and checks label, mode, bit rate, lock and the tone in the
  audio; it is skipped when Dream is not found. Plugin tests with a stand-in tool (a script that
  prints recorded status documents) cover the rest without Dream, like the dsd-fme plugin.

## Consequences

- The image grows by Dream, FAAD2-DRM and a few runtime libraries (fftw3, pcap, sndfile, speexdsp).
  The build compiles Qt's `qmake` project without Qt GUI modules.
- The image pins a **pre-release** of Dream. It is what upstream tags as latest and what the self
  test covers; the pin is raised deliberately, with the self-test as the gate.
- Dream's console interface exposes no language, country, slideshow or Journaline data and has no
  service selection without a terminal, so the plugin plays the first audio service and shows the
  list of the others. These stay open until Dream (or another decoder) offers them headless.
- DRM is HF: an RTL-SDR does not tune there without an upconverter or direct sampling
  (`docs/hf-comfort.md`). The plugin cannot change that; the UI and the docs say so.
- AAC audio codecs are patented in some jurisdictions; the install notice says Superhet takes no
  position and the user is responsible for their use.
- Bookmarks do not know DRM as a digital protocol (that list lives in the database schema); a
  bookmark of a DRM frequency stores the frequency and width, the decoder is started by hand.
