# License matrix

Superhet core: **AGPL-3.0-only** with attribution requirement (AGPL § 7(b), see `NOTICE`).

External components run as **separate processes** (plugins) or are **dynamically linked system libraries**; they keep their own licenses. Licenses below were taken from the upstream repositories on 2026-10-20 and must be re-verified before a plugin is published.

| Component | Use | License | Distribution by Superhet | Notes |
|---|---|---|---|---|
| librtlsdr (osmocom/rtl-sdr) | device backend (dynamic lib, hand-written FFI, cargo feature `rtlsdr`) | GPL-2.0-or-later | system package in image (`librtlsdr0`; `librtlsdr-dev` only in the build stage) | no source vendored; AGPL-3.0 core links it dynamically, see ADR-0001 |
| SoapySDR | device backend (later) | BSL-1.0 | system package | – |
| PostgreSQL | database (separate container) | PostgreSQL License | official image | – |
| NATS server | message bus (separate container) | Apache-2.0 | official image | – |
| libopus | VFO audio encoding in `superhet-sdrd` (dynamic link, in-repo FFI in `superhet-bus` feature `opus`; also decodes in tests) | BSD-3-Clause | system package in image (`libopus0`; `libopus-dev` only in the build stage) | not vendored or bundled; hand-written FFI like librtlsdr |
| rustfft and other Rust crates | core | MIT / Apache-2.0 (checked by `cargo deny` in CI) | compiled in | – |
| multimon-ng | POCSAG/FLEX plugin | GPL-2.0 | runtime image (Debian package, separate process, `docs/third-party.md`) | – |
| direwolf | APRS plugin | GPL-2.0 | runtime image (Debian package, separate process, `docs/third-party.md`) | – |
| rtl_433 | ISM plugin | GPL-2.0 | runtime image (Debian package, separate process, `docs/third-party.md`) | – |
| readsb (wiedehopf) | ADS-B plugin | GPL-3.0 (+ BSD parts) | runtime image (built from a pinned upstream commit in the Dockerfile, separate process, `docs/third-party.md`) | – |
| Leaflet | ADS-B map (web UI) | BSD-2-Clause | npm, bundled into the web build | – |
| OpenStreetMap tiles | ADS-B map | ODbL (data), tile usage policy | loaded by the viewer's browser, attribution on the map | – |
| SatDump | weather plugin (`docs/plugins-weather.md`) | GPL-3.0 | runtime image (built from a pinned upstream commit in the Dockerfile, separate process, `docs/third-party.md`) | ADR-0034 |
| AIS-catcher | AIS plugin (`docs/plugins-ais.md`) | GPL-3.0 | runtime image (built from a pinned upstream commit in the Dockerfile, separate process, `docs/third-party.md`) | ADR-0031 |
| acarsdec (f00b4r0 fork) | ACARS plugin (`docs/plugins-acars.md`) | GPL-2.0 | runtime image (built from a pinned upstream commit in the Dockerfile, separate process, `docs/third-party.md`) | original TLeconte repo archived; ADR-0031 |
| dumpvdl2 | VDL2 plugin (`docs/plugins-acars.md`) | GPL-3.0 | runtime image (built from a pinned upstream commit in the Dockerfile, separate process, `docs/third-party.md`) | ADR-0031 |
| libacars | ACARS and VDL2 plugins (ARINC 622 decoding) | MIT | runtime image (built from a pinned upstream commit in the Dockerfile, dynamic library) | ADR-0031 |
| redsea | RDS plugin | MIT | plugin image | – |
| dsd-fme | DMR / dPMR / NXDN plugin (`docs/plugins-dsd.md`) | ISC/GPL mix – verify | **user-installed, not in the repository, image or releases** (links mbelib); the plugin only runs it as a separate process | ADR-0005, ADR-0018 |
| Dream | DRM plugin (`docs/plugins-drm.md`) | GPL-2.0-or-later | runtime image (built from a pinned upstream commit in the Dockerfile, separate process, no fdk-aac, `docs/third-party.md`) | ADR-0038; pre-release tag |
| FAAD2 (DRM branch, `faad2_drm`) | DRM plugin (AAC decoding, loaded by Dream) | GPL-2.0-or-later | runtime image (built from a pinned upstream commit in the Dockerfile, unmodified) | ADR-0038. "Code from FAAD2 is copyright (c) Nero AG, www.nero.com" |
| digiham | digital voice plugin (candidate) | GPL-3.0 | plugin image | little maintenance since 2024 |
| codecserver | optional codec backend | GPL-3.0 | separate | little maintenance since 2024 |
| m17-cxx-demod (`m17-demod`) | M17 plugin | GPL-3.0 | runtime image (built from a pinned upstream commit in the Dockerfile, one-line sed patch, separate process, `docs/third-party.md`) | – |
| Codec2 | M17 voice codec | LGPL-2.1 | runtime image (Debian `libcodec2-1.0`, dynamic library) | patent-free |
| Blaze | build dependency of m17-cxx-demod | BSD-3-Clause | headers only at build time, licence text in the image | – |
| osmo-tetra-sq5bpf (`tetra-rx`) | TETRA plugin (`docs/plugins-tetra.md`) | AGPL-3.0 | runtime image (built from a pinned commit in the Dockerfile, separate process, `docs/third-party.md`); osmo-tetra upstream also stays a CI test oracle | ADR-0004, ADR-0021 |
| tetra-kit | TETRA test oracle in CI | GPL-3.0 | not distributed (CI dev container only) | ADR-0004 |
| libosmocore | `tetra-rx` runtime library | GPL-2.0-or-later | runtime image (Debian package `libosmocore19`) | ADR-0021 |
| ETSI TETRA ACELP reference codec | TETRA voice | ETSI IPR / download terms | **never distributed**; downloaded from etsi.org and built by the user; the TETRA plugin only runs the user's `cdecoder` / `sdecoder` from `SUPERHET_TETRA_CODEC_DIR` | `docs/plugins-tetra.md`; later a separate repo `superhet-codec-tetra` |
| mbelib | AMBE/AMBE+2/IMBE voice | ISC; patent status unclear (DVSI) | **never distributed**; fetched and built by the user | separate repo `superhet-codec-mbe` |
| WSJT-X (`jt9`, `wsprd`) | FT8 / FT4 / WSPR plugin (`docs/plugins-ft8.md`, ADR-0032) | GPL-3.0-or-later | runtime image (the two programs copied from Debian's `wsjtx` package, separate processes, `docs/third-party.md`) | – |
| ft8_lib | FT8 decoder alternative (considered, not used) | MIT | not distributed | FT4 did not decode in our test, less sensitive than `jt9` |
| SatDump | Meteor LRPT (optional, later) | GPL-3.0 | plugin image | – |
| FutureSDR / seify | not used (ADR-0001), re-evaluated later | Apache-2.0 | – | – |

## Data sources

| Source | Terms |
|---|---|
| RadioID.net dumps/API | free use, respect rate limits |
| HamQTH | free account |
| QRZ.com XML | paid subscription for full data, user's own account |
| adsbdb, hexdb.io | free APIs, rate limited |
| OpenSky aircraft DB | free download, attribution |
| OurAirports | public domain |
| ITU MID table | public reference data |
| IARU Region 1 bandplan | facts curated into own data file |
