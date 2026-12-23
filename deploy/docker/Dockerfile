# syntax=docker/dockerfile:1

# ---- Stage 1: frontend build ----
FROM node:24-slim AS web
RUN npm install --global pnpm@12.14.0
WORKDIR /src/web
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
# Build identity shown in the About card (ADR-0037); empty for a local build.
ARG SUPERHET_VERSION=
ARG SUPERHET_GIT_SHA=
ARG SUPERHET_BUILD_DATE=
ARG SUPERHET_BUILD_KIND=
ENV VITE_SUPERHET_VERSION=$SUPERHET_VERSION
RUN pnpm build

# ---- Stage 2: build all service binaries ----
FROM rust:1-bookworm AS rust
RUN apt-get update \
    && apt-get install -y --no-install-recommends librtlsdr-dev libopus-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# LD_PRELOAD shim that confines welle-cli's web interface to 127.0.0.1 (plugins/dab/loopback-bind.c).
COPY plugins/dab/loopback-bind.c /tmp/loopback-bind.c
RUN gcc -shared -fPIC -O2 -Wall -o /usr/local/lib/libsuperhet-loopback-bind.so /tmp/loopback-bind.c
COPY Cargo.toml Cargo.lock rust-toolchain.toml rustfmt.toml ./
COPY crates/ crates/
# Build identity baked into the binaries (superhet-buildinfo, ADR-0037); declared late so that a
# new revision only invalidates the cargo layer. Empty = local build (`<crate version>+dev`).
ARG SUPERHET_VERSION=
ARG SUPERHET_GIT_SHA=
ARG SUPERHET_BUILD_DATE=
ARG SUPERHET_BUILD_KIND=
ENV SUPERHET_VERSION=$SUPERHET_VERSION SUPERHET_GIT_SHA=$SUPERHET_GIT_SHA \
    SUPERHET_BUILD_DATE=$SUPERHET_BUILD_DATE SUPERHET_BUILD_KIND=$SUPERHET_BUILD_KIND
RUN cargo build --release --locked --features superhet-sdrd/rtlsdr \
    --bin superhet-api --bin superhet-sdrd --bin superhet-pluginhost --bin superhet-worker \
    --bin superhet-plugin-adapter --bin superhet-updater

# ---- Stage 3: welle-cli from the Debian package ----
# The DAB plugin wraps welle-cli. Debian's `welle.io` package also pulls in the Qt GUI (about
# 300 MB); only the unmodified command line binary is needed, so it is taken from the package
# here and its few runtime libraries are installed in the final stage.
FROM debian:bookworm-slim AS welle
RUN apt-get update \
    && apt-get install -y --no-install-recommends welle.io \
    && rm -rf /var/lib/apt/lists/*

# ---- Stage 4: readsb built from source ----
# The ADS-B plugin wraps readsb (wiedehopf's dump1090 fork, GPL-3.0-or-later; ADR-0017). Debian
# bookworm does not package it, so it is compiled here from a pinned upstream commit (tag
# v3.16.20) and only the binary and its licence reach the runtime stage. Nothing is vendored into
# the repository. No SDR libraries: the plugin feeds IQ on stdin (`--device-type ifile`).
FROM debian:bookworm-slim AS readsb
ARG READSB_COMMIT=dadfa3307a1951b7ef687cfe3fd66cdb708a4f6f
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential git ca-certificates \
        libzstd-dev zlib1g-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src/readsb
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/wiedehopf/readsb "$READSB_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && make -j"$(nproc)" readsb DISABLE_INTERACTIVE=yes OPTIMIZE="-O2" \
    && strip readsb \
    && ./readsb --version

# ---- Stage 5: m17-demod built from source ----
# The M17 plugin wraps m17-demod from mobilinkd's m17-cxx-demod (GPL-3.0; M17 is an open amateur
# radio standard whose voice codec, Codec2, is open and patent-free; ADR-0018). Debian does not
# package it, so it is compiled here from a pinned upstream commit; Codec2 (LGPL-2.1) and Boost
# come from Debian and are linked dynamically. The upstream build wants the Blaze maths library
# (BSD-3-Clause) as a git submodule: fetched from its pinned commit and used as headers only.
# m17-demod prints the link setup frame (callsigns, type, CAN) with `-l`; upstream leaves the
# encryption bits out of that line, so a one-line sed (deploy/docker/m17-demod-type.sed) adds the
# raw TYPE field. Only m17-demod and the licence texts reach the runtime stage; m17-mod is built
# for the self-test below (a synthetic call must decode) and to generate test recordings.
FROM debian:bookworm-slim AS m17
ARG M17_COMMIT=9b8cec24d3f8d5e9f7f6e9c23661439e32343d6b
ARG BLAZE_COMMIT=7a9086596e7783afb3cac0394bbc55d4c8b45a80
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake git ca-certificates \
        libcodec2-dev libboost-program-options-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src/m17
COPY deploy/docker/m17-demod-type.sed /tmp/m17-demod-type.sed
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/mobilinkd/m17-cxx-demod "$M17_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && cd blaze \
    && git init -q . \
    && git fetch -q --depth 1 https://bitbucket.org/blaze-lib/blaze "$BLAZE_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && cd .. \
    && rm -rf .git blaze/.git \
    && sed -i -f /tmp/m17-demod-type.sed apps/m17-demod.cpp \
    && grep -q 'TYPE: 0x' apps/m17-demod.cpp \
    && cmake -S . -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_FLAGS="-I/src/m17/blaze" \
    && cmake --build build --target m17-demod m17-mod -j"$(nproc)" \
    && strip build/apps/m17-demod build/apps/m17-mod
# Self-test: a synthetic call must come out with callsigns and the TYPE field.
RUN head -c 96000 /dev/zero | build/apps/m17-mod -S SELFTEST 2>/dev/null \
        | build/apps/m17-demod -l 2>&1 >/dev/null | grep -q 'SRC: SELFTEST.*TYPE: 0x'

# ---- Stage 6: tetra-rx built from source ----
# The TETRA plugin wraps tetra-rx from osmo-tetra-sq5bpf (AGPL-3.0; the "telive" fork of
# osmo-tetra, which sends the decoded signalling and the voice blocks as UDP datagrams), built
# against Debian's libosmocore. Only `src/` is built and only the tetra-rx binary and the licence
# text reach the runtime stage. The fork's `etsi_codec-patches/` directory holds patches for the
# ETSI speech codec, which is NOT part of this image, this repository or any release: the user
# installs it (docs/plugins-tetra.md, ADR-0021, ADR-0005).
FROM debian:bookworm-slim AS tetra
ARG TETRA_COMMIT=4e9f1b23b460a6b24270ece685ac68d4d7fd4cc8
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential git ca-certificates pkg-config \
        libosmocore-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src/tetra
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/sq5bpf/osmo-tetra-sq5bpf "$TETRA_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && make -C src tetra-rx CFLAGS="-O2 -Wall $(pkg-config --cflags libosmocore) -I. -fcommon" \
    && strip src/tetra-rx
# Self-test: the sync burst that osmo-tetra's own test generator builds (MCC 262, MNC 42) must be
# decoded (tests/tetra/sync-burst.bits, one character per bit after the comment lines).
COPY crates/superhet-plugin-adapters/tests/tetra/sync-burst.bits /tmp/sync-burst.bits
RUN grep -v '^#' /tmp/sync-burst.bits | tr -d '\n' | tr '01' '\000\001' > /tmp/one.raw \
    && for i in $(seq 40); do cat /tmp/one.raw; done > /tmp/burst.raw \
    && src/tetra-rx /tmp/burst.raw | grep -q 'MCC 0100000110(262) MNC 00000000101010(42)'

# ---- Stage 6b: jt9 and wsprd from the Debian WSJT-X package ----
# The FT8 / FT4 / WSPR plugin runs the command-line decoders of WSJT-X (GPL-3.0-or-later; ADR-0032).
# Debian's `wsjtx` package also pulls in the Qt GUI (about 150 MiB), so it is installed here only
# and the two decoders are copied; the runtime stage adds the few libraries they link against.
FROM debian:bookworm-slim AS wsjtx
RUN apt-get update \
    && apt-get install -y --no-install-recommends wsjtx \
    && rm -rf /var/lib/apt/lists/*

# ---- Stage 7: runtime ----

# ---- Stage 7: AIS-catcher built from source ----
# The AIS plugin wraps AIS-catcher (GPL-3.0; ADR-0031). Debian does not package it, so it is
# compiled here from a pinned upstream commit (tag v0.71). Everything optional is switched off:
# no SDR libraries (the plugin feeds IQ on stdin, `-r cu8 .`), no web viewer, no database, no TLS;
# the binary only needs libc and zlib. Self-test: a synthetic GMSK frame (scripts/gen-ais-iq.py,
# gpsd's documented position report) must come out as the NMEA sentence it was made from.
FROM debian:bookworm-slim AS ais
ARG AIS_CATCHER_COMMIT=a3cb3bf8f30b462dff58c9b874dd9d932b45406a
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake git ca-certificates \
        pkg-config zlib1g-dev python3 \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src/ais
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/jvde-github/AIS-catcher "$AIS_CATCHER_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && cmake -S . -B build -DCMAKE_BUILD_TYPE=Release \
        -DRTLSDR=OFF -DAIRSPY=OFF -DAIRSPYHF=OFF -DSDRPLAY=OFF -DHACKRF=OFF -DHYDRASDR=OFF \
        -DSOAPYSDR=OFF -DSOXR=OFF -DSAMPLERATE=OFF -DZMQ=OFF -DPSQL=OFF -DSQLITE=OFF \
        -DOPENSSL=OFF -DNMEA2000=OFF -DWEBVIEWER=OFF -DAPI=OFF -DDELIVERY=OFF \
    && cmake --build build -j"$(nproc)" \
    && strip build/AIS-catcher
COPY scripts/gen-ais-iq.py /tmp/gen-ais-iq.py
RUN python3 -I /tmp/gen-ais-iq.py 3 | build/AIS-catcher -r cu8 . -s 192000 -o 1 2>/dev/null \
        | grep -q '^!AIVDM,1,1,,[AB],177KQJ5000G?tO`K>RA1wUbN0TKH,0\*'

# ---- Stage 8: acarsdec and dumpvdl2 (with libacars) built from source ----
# The ACARS and VDL2 plugins wrap acarsdec (GPL-2.0, Thierry Leconte's decoder as maintained by
# Thibaut Varene, tag v4.7) and dumpvdl2 (GPL-3.0, tag v2.7.0); both use libacars (MIT, tag
# v2.2.1) to decode ARINC 622 content. Debian bookworm packages none of them in a usable version,
# so they are compiled from pinned commits. Only the IQ-from-stdin input is built (no SDR
# libraries, no MQTT, no statsd); libacars and cJSON are linked dynamically and copied below.
FROM debian:bookworm-slim AS datalink
ARG LIBACARS_COMMIT=9af09a0121d4ec577339cbd4c7420d7519da48fa
ARG ACARSDEC_COMMIT=4f0e5541240f930bc3b5d206e8a4033391120a5d
ARG DUMPVDL2_COMMIT=686e87f2294ef6275855ba7364bd4bb9a0f8f56a
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake git ca-certificates \
        pkg-config zlib1g-dev libglib2.0-dev libcjson-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src/libacars
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/szpajder/libacars "$LIBACARS_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && cmake -S . -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr/local \
        -DCMAKE_INSTALL_LIBDIR=lib \
    && cmake --build build -j"$(nproc)" \
    && cmake --install build \
    && ldconfig
WORKDIR /src/acarsdec
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/f00b4r0/acarsdec "$ACARSDEC_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && cmake -S . -B build -DCMAKE_BUILD_TYPE=Release \
        -DRTLSDR=OFF -DSOAPYSDR=OFF -DAIRSPY=OFF -DSDRPLAY=OFF -DSNDFILE=OFF -DALSA=OFF -DMQTT=OFF \
    && cmake --build build -j"$(nproc)" \
    && strip build/acarsdec
WORKDIR /src/dumpvdl2
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/szpajder/dumpvdl2 "$DUMPVDL2_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && cmake -S . -B build -DCMAKE_BUILD_TYPE=Release \
        -DRTLSDR=OFF -DMIRISDR=OFF -DSDRPLAY=OFF -DSDRPLAY3=OFF -DSOAPYSDR=OFF \
        -DETSY_STATSD=OFF -DSQLITE=OFF -DZMQ=OFF -DRAW_BINARY_FORMAT=OFF \
    && cmake --build build -j"$(nproc)" \
    && strip build/src/dumpvdl2
# Self-test: both tools start with their IQ-from-stdin options and decode (nothing, but cleanly)
# a second of silence.
RUN head -c 480000 /dev/zero | /src/acarsdec/build/acarsdec -e --output json:file:path=- \
        --iqfile file=/dev/stdin,sr=240000,format=U8 -c 131.725 131.725 \
    && head -c 840000 /dev/zero | /src/dumpvdl2/build/src/dumpvdl2 --iq-file - --sample-format U8 \
        --oversample 4 --centerfreq 136975000 --output decoded:json:file:path=- 136975000

# ---- Stage 8b: SatDump (headless) built from source ----
# The weather-satellite plugin wraps SatDump (GPL-3.0; ADR-0034) for Meteor-M LRPT and NOAA APT.
# Debian bookworm does not package it, so the CLI is compiled from the pinned tag 1.2.2 (commit
# below). No GUI, no OpenCL, no SDR source plugins (IQ comes from a file written by the adapter)
# and only the Meteor and NOAA product plugins. It is installed below /usr/local together with
# its resources (pipelines, config) and the few shared libraries it needs.
FROM debian:bookworm-slim AS weather
ARG SATDUMP_COMMIT=7aef0fe8441bc3eb440b1b6ba053556da5e40991
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake git ca-certificates \
        pkg-config libpng-dev libtiff-dev libfftw3-dev libvolk2-dev libnng-dev libjemalloc-dev \
        libcurl4-openssl-dev libzstd-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src/satdump
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/SatDump/SatDump "$SATDUMP_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && cmake -S . -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr/local \
        -DBUILD_GUI=OFF -DBUILD_OPENCL=OFF -DBUILD_ZIQ=OFF -DBUILD_TOOLS=OFF -DBUILD_TESTING=OFF \
        -DPLUGINS_ALL=OFF -DPLUGIN_METEOR=ON -DPLUGIN_NOAA_METOP=ON \
        -DPLUGIN_SIMD_SSE41=OFF -DPLUGIN_SIMD_NEON=OFF -DPLUGIN_SIMD_AVX2=OFF \
        -DPLUGIN_AIRSPY_SDR_SUPPORT=OFF -DPLUGIN_AIRSPYHF_SDR_SUPPORT=OFF -DPLUGIN_HACKRF_SDR_SUPPORT=OFF \
        -DPLUGIN_LIMESDR_SDR_SUPPORT=OFF -DPLUGIN_SDRPLAY_SDR_SUPPORT=OFF -DPLUGIN_PLUTOSDR_SDR_SUPPORT=OFF \
        -DPLUGIN_BLADERF_SDR_SUPPORT=OFF -DPLUGIN_USRP_SDR_SUPPORT=OFF -DPLUGIN_RTLSDR_SDR_SUPPORT=OFF \
        -DPLUGIN_MIRISDR_SDR_SUPPORT=OFF -DPLUGIN_SDRPP_SERVER_SUPPORT=OFF -DPLUGIN_RFNM_SDR_SUPPORT=OFF \
        -DPLUGIN_NET_SOURCE_SDR_SUPPORT=OFF -DPLUGIN_REMOTE_SDR_SUPPORT=OFF -DPLUGIN_SDDC_SDR_SUPPORT=OFF \
        -DPLUGIN_SOAPY_SDR_SUPPORT=OFF \
    && cmake --build build -j"$(nproc)" \
    && cmake --install build --strip \
    && (strip --strip-unneeded /usr/local/lib/*.so /usr/local/lib/satdump/plugins/*.so 2>/dev/null || true)
# Self-test: a second of silence goes through the exact command line of the adapter; SatDump has to
# finish, find no frames and still write its dataset (it exits 0 and decodes nothing). It runs under
# the same 1280 MiB address-space limit as in the plugin (DEFAULT_MEM_LIMIT_MB), so a limit that
# is too tight for SatDump breaks the build instead of the first pass.
RUN ldconfig \
    && head -c 768000 /dev/zero > /tmp/silence.cs16 \
    && (ulimit -v 1310720 && HOME=/tmp OMP_NUM_THREADS=2 satdump meteor_m2-x_lrpt baseband \
        /tmp/silence.cs16 /tmp/silence-out --samplerate 192000 --baseband_format cs16 > /dev/null) \
    && test -f /tmp/silence-out/dataset.json \
    && rm -rf /tmp/silence.cs16 /tmp/silence-out

# ---- Stage 8c: the optional updater (compose profile `updater`, ADR-0037, docs/updates.md) ----
# Own image, never part of the runtime image: it needs the Docker CLI and compose plugin and is
# started with the Docker socket mounted (root on the host), so it ships separately as
# ghcr.io/bxnnyg/superhet-updater and only runs when the admin enables the profile. Build it with
# `--target updater`; it is not the default target.
# Pinned by digest (the supply chain of a root-equivalent image); Dependabot's docker ecosystem
# bumps the tag and the digest together.
FROM docker:29-cli@sha256:cc8dfc3346c62e18fef4a763004e6a4a09edbe23c2796b5a531bc416fea27439 AS dockercli

FROM debian:bookworm-slim AS updater
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
# The Docker CLI and the compose plugin are static Go binaries, copied from the official image.
COPY --from=dockercli /usr/local/bin/docker /usr/local/bin/docker
COPY --from=dockercli /usr/local/libexec/docker/cli-plugins/docker-compose /usr/local/libexec/docker/cli-plugins/docker-compose
COPY --from=rust /src/target/release/superhet-updater /usr/local/bin/superhet-updater
EXPOSE 8077
ENTRYPOINT ["superhet-updater"]

# ---- Stage 8d: Dream (DRM receiver) and FAAD2 with DRM support, built from source ----
# The DRM plugin wraps Dream (GPL-2.0-or-later; ADR-0038), the console receiver since 2.4 can read
# the baseband on stdin, write the audio to stdout and the receiver status to a JSON file. Debian
# does not package Dream 2.4 (not at all in bookworm), so it is compiled from the pinned tag
# 2.4.0pre9 (commit below). The AAC decoder is FAAD2 with its DRM code, which upstream FAAD2
# removed: Dream loads `libfaad_drm` at run time, built here from the DRM branch (GPL-2.0-or-later,
# unmodified). NOT built: fdk-aac (xHE-AAC; its licence is not GPL-compatible, so no Dream with
# fdk-aac is distributed) and the GUI. libsndfile and speexdsp (LGPL / BSD) are linked as Dream requires them.
# `-DUSE_CONSOLEIO` switches on the console interface, which Dream's project file leaves off for the
# console build and which writes the status file.
FROM debian:bookworm-slim AS dream
ARG DREAM_COMMIT=0431305ecb49b30cce04093fb58b7bc96d8f2bf2
ARG FAAD2_DRM_COMMIT=602a6a8cc10f30334718b5bec090823a979bb2fc
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake git ca-certificates pkg-config \
        qt5-qmake qtbase5-dev libfftw3-dev libpcap-dev libopus-dev zlib1g-dev libsndfile1-dev libspeexdsp-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src/faad2
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/Drm-tools/faad2_drm "$FAAD2_DRM_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && cmake -S . -B build -DCMAKE_BUILD_TYPE=Release -DFAAD_BUILD_CLI=OFF -DCMAKE_INSTALL_PREFIX=/usr/local \
    && cmake --build build --target faad_drm -j"$(nproc)" \
    && cp -a build/libfaad_drm.so* /usr/local/lib/ \
    && strip --strip-unneeded /usr/local/lib/libfaad_drm.so.*.*.* \
    && ldconfig
WORKDIR /src/dream
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/Drm-tools/dream "$DREAM_COMMIT" \
    && git checkout -q FETCH_HEAD \
    && mkdir /tmp/dream-build && cd /tmp/dream-build \
    && qmake CONFIG+=console CONFIG+=release CONFIG+=sound "DEFINES+=USE_CONSOLEIO" /src/dream/dream.pro \
    && make -j"$(nproc)" \
    && strip dream
# Self-test: the binary has to answer --help with the status option the adapter relies on, and it
# has to decode a committed synthetic DRM recording (made with Dream's own transmitter: station
# label, AAC, audio) through the exact command line of the adapter. It runs in real time, 10 s.
RUN apt-get update \
    && apt-get install -y --no-install-recommends python3 \
    && rm -rf /var/lib/apt/lists/*
COPY deploy/docker/dream-selftest.py /tmp/dream-selftest.py
COPY crates/superhet-plugin-adapters/tests/drm/mode-b-10khz.cs8 /tmp/mode-b-10khz.cs8
RUN /tmp/dream-build/dream --help 2>&1 | grep -q -- '--status-file' \
    && python3 -I /tmp/dream-selftest.py /tmp/dream-build/dream /tmp/mode-b-10khz.cs8

# ---- Stage 9: runtime ----
FROM debian:bookworm-slim
# multimon-ng, direwolf and rtl-433 are the external decoders of the first-party plugins
# (plugins/): separate GPL-2.0 processes started by the plugin host through
# superhet-plugin-adapter; about 27 MiB (docs/third-party.md). welle-cli (DAB plugin) needs the
# libraries on the second line: about 7 MiB together with the binary copied below; readsb (ADS-B
# plugin) needs zstd; m17-demod (M17 plugin) needs Codec2 and Boost.Program_options (about 3 MiB);
# tetra-rx (TETRA plugin) needs libosmocore; dumpvdl2 (VDL2 plugin) needs GLib and acarsdec (ACARS
# plugin) cJSON; jt9 / wsprd (FT8 plugin) need Qt5Core, libgfortran and
# libgomp (libfftw3-single3 above); SatDump (weather plugin) needs VOLK, nng, jemalloc, libpng,
# libtiff and libcurl (about 14 MiB; SatDump itself is about 53 MiB with its resources); Dream
# (DRM plugin) needs libfftw3-double3, libpcap0.8, libsndfile1 and libspeexdsp1 (libopus0 is above).
RUN apt-get update \
    && apt-get install -y --no-install-recommends librtlsdr0 libopus0 multimon-ng direwolf rtl-433 \
        libfaad2 libfftw3-single3 libfftw3-double3 libpcap0.8 libsndfile1 libspeexdsp1 libmp3lame0 libmpg123-0 libasound2 libairspy0 libsoapysdr0.8 libusb-1.0-0 libzstd1 ca-certificates \
        libcodec2-1.0 libboost-program-options1.74.0 libosmocore19 libglib2.0-0 libcjson1 \
        libqt5core5a libgfortran5 libgomp1 \
        libvolk2.5 libnng1 libjemalloc2 libpng16-16 libtiff6 libcurl4 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /home/superhet superhet \
    && mkdir -p /data/plugins /data/tiles /data/recordings /data/backups \
    && chown -R superhet:superhet /data

# welle-cli as built by Debian, with its licence text (GPL-2.0-or-later; source: apt-get source welle.io).
COPY --from=welle /usr/bin/welle-cli /usr/bin/welle-cli
COPY --from=welle /usr/share/doc/welle.io/copyright /usr/share/doc/welle.io/copyright

# readsb as compiled above, with its licence text (GPL-3.0-or-later).
COPY --from=readsb /src/readsb/readsb /usr/bin/readsb
COPY --from=readsb /src/readsb/COPYING /usr/share/doc/readsb/copyright

# m17-demod as compiled above (GPL-3.0, one-line patch: deploy/docker/m17-demod-type.sed), with its
# licence and the one of the Blaze headers it was built with (BSD-3-Clause).
COPY --from=m17 /src/m17/build/apps/m17-demod /usr/bin/m17-demod
COPY --from=m17 /src/m17/LICENSE /usr/share/doc/m17-cxx-demod/copyright
COPY --from=m17 /src/m17/blaze/LICENSE /usr/share/doc/m17-cxx-demod/blaze-LICENSE

# tetra-rx as compiled above (AGPL-3.0), with its licence text. No ETSI codec code is in the image.
COPY --from=tetra /src/tetra/src/tetra-rx /usr/bin/tetra-rx
COPY --from=tetra /src/tetra/COPYING /usr/share/doc/osmo-tetra-sq5bpf/copyright

# jt9 and wsprd as built by Debian (WSJT-X 2.6.1, GPL-3.0-or-later), with the package's licence text.
COPY --from=wsjtx /usr/bin/jt9 /usr/bin/wsprd /usr/bin/
COPY --from=wsjtx /usr/share/doc/wsjtx/copyright /usr/share/doc/wsjtx/copyright

# AIS-catcher, acarsdec, dumpvdl2 and libacars as compiled above, with their licence texts
# (GPL-3.0, GPL-2.0, GPL-3.0, MIT).
COPY --from=ais /src/ais/build/AIS-catcher /usr/bin/AIS-catcher
COPY --from=ais /src/ais/LICENSE /usr/share/doc/ais-catcher/copyright
COPY --from=datalink /src/acarsdec/build/acarsdec /usr/bin/acarsdec
COPY --from=datalink /src/acarsdec/LICENSE.md /usr/share/doc/acarsdec/copyright
COPY --from=datalink /src/dumpvdl2/build/src/dumpvdl2 /usr/bin/dumpvdl2
COPY --from=datalink /src/dumpvdl2/LICENSE /usr/share/doc/dumpvdl2/copyright
COPY --from=datalink /usr/local/lib/libacars-2.so* /usr/local/lib/
COPY --from=datalink /src/libacars/LICENSE.md /usr/share/doc/libacars/copyright
# SatDump (headless CLI, GPL-3.0) as compiled above: binary, its core library and plugins, and the
# resources (pipelines, maps). Meteor-M LRPT and NOAA APT only; no GUI and no SDR drivers.
COPY --from=weather /usr/local/bin/satdump /usr/local/bin/satdump
COPY --from=weather /usr/local/lib/libsatdump_core.so /usr/local/lib/libsatdump_core.so
COPY --from=weather /usr/local/lib/satdump /usr/local/lib/satdump
COPY --from=weather /usr/local/share/satdump /usr/local/share/satdump
COPY --from=weather /src/satdump/LICENSE /usr/share/doc/satdump/copyright
# Dream (console receiver, GPL-2.0-or-later) and FAAD2 with DRM support (libfaad_drm, GPL-2.0-or-later) as
# compiled above, with their licence texts. No fdk-aac, so no xHE-AAC (docs/plugins-drm.md).
COPY --from=dream /tmp/dream-build/dream /usr/bin/dream
COPY --from=dream /src/dream/COPYING /usr/share/doc/dream/copyright
COPY --from=dream /usr/local/lib/libfaad_drm.so* /usr/local/lib/
COPY --from=dream /src/faad2/README /usr/share/doc/faad2-drm/copyright
COPY --from=dream /src/faad2/COPYING /usr/share/doc/faad2-drm/COPYING
RUN ldconfig

COPY --from=rust /usr/local/lib/libsuperhet-loopback-bind.so /usr/local/lib/superhet/libsuperhet-loopback-bind.so

# One image for every service; compose selects the binary via `command`.
COPY --from=rust /src/target/release/superhet-api /src/target/release/superhet-sdrd \
    /src/target/release/superhet-pluginhost /src/target/release/superhet-worker \
    /src/target/release/superhet-plugin-adapter /usr/local/bin/
# First-party plugins; the plugin host installs them into /data/plugins on first start.
COPY plugins/pocsag /usr/share/superhet/plugins/pocsag
COPY plugins/aprs /usr/share/superhet/plugins/aprs
COPY plugins/rtl433 /usr/share/superhet/plugins/rtl433
COPY plugins/dab /usr/share/superhet/plugins/dab
COPY plugins/adsb /usr/share/superhet/plugins/adsb
COPY plugins/m17 /usr/share/superhet/plugins/m17
COPY plugins/ais /usr/share/superhet/plugins/ais
COPY plugins/acars /usr/share/superhet/plugins/acars
COPY plugins/vdl2 /usr/share/superhet/plugins/vdl2
# DMR / dPMR / NXDN: the manifest and the adapter only. dsd-fme (with its AMBE vocoder) is NOT in
# this image; the user installs it (docs/plugins-dsd.md).
COPY plugins/dsd /usr/share/superhet/plugins/dsd
# TETRA: manifest, adapter and tetra-rx. The ETSI speech codec is NOT in this image; the user
# installs it and points SUPERHET_TETRA_CODEC_DIR at it (docs/plugins-tetra.md).
COPY plugins/tetra /usr/share/superhet/plugins/tetra
# FT8 / FT4 / WSPR (jt9 and wsprd are in the image, docs/plugins-ft8.md).
COPY plugins/ft8 /usr/share/superhet/plugins/ft8
# Weather satellites (Meteor-M LRPT): SatDump is in the image, the images go to the recordings volume
# (docs/plugins-weather.md).
COPY plugins/weather /usr/share/superhet/plugins/weather
# DRM (Dream is in the image, docs/plugins-drm.md).
COPY plugins/drm /usr/share/superhet/plugins/drm
# The API does not serve the frontend yet; the build output is shipped for later use.
COPY --from=web /src/web/dist /usr/share/superhet/web

USER superhet
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8073 8074 8075 8076
CMD ["superhet-api"]
