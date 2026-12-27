#!/usr/bin/env bash
# Build `cdecoder` and `sdecoder`, the ETSI TETRA speech codec, from YOUR copy of the ETSI archive,
# for the TETRA plugin (docs/plugins-tetra.md, "Installing the ETSI codec").
#
#   scripts/build-tetra-codec.sh /path/to/en_30039502v010301p0.zip [output directory]
#
# The archive (EN 300 395-2, reference C source) is ETSI's under ETSI's terms: download it yourself,
# read the terms, and do not pass on the archive or the programs. Superhet does not contain,
# download or ship any of it. The build fixes for current compilers come from the osmo-tetra
# community (github.com/sq5bpf/osmo-tetra-sq5bpf, pinned below) and are fetched for this build.
#
# Everything is compiled in a throwaway container with the base image of Superhet, so the
# programs run inside the superhet-pluginhost container. Needs docker.
set -euo pipefail

usage() { sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }
[ $# -ge 1 ] && [ $# -le 2 ] || usage
archive=$(realpath -- "$1")
out=${2:-tetra-codec}
[ -f "$archive" ] || { echo "No such file: $archive" >&2; exit 1; }
if [ "$(md5sum <"$archive" | cut -d' ' -f1)" != a8115fe68ef8f8cc466f4192572a1e3e ]; then
    echo "This is not en_30039502v010301p0.zip as published by ETSI (checksum differs)." >&2
    exit 1
fi
mkdir -p "$out"
out=$(realpath -- "$out")

docker run --rm -i -v "$archive":/codec.zip:ro -v "$out":/out \
    -e OWNER="$(id -u):$(id -g)" debian:bookworm-slim sh -eu <<'EOC'
export DEBIAN_FRONTEND=noninteractive
{ apt-get update && apt-get install -y --no-install-recommends \
    gcc libc6-dev make patch unzip git ca-certificates; } >/tmp/apt.log 2>&1 || { tail /tmp/apt.log; exit 1; }
git init -q /patches && cd /patches
git fetch -q --depth 1 https://github.com/sq5bpf/osmo-tetra-sq5bpf 4e9f1b23b460a6b24270ece685ac68d4d7fd4cc8
git checkout -q FETCH_HEAD
mkdir /build && cd /build
unzip -q -L /codec.zip
patch -p1 -s </patches/etsi_codec-patches/codec.diff
# Speech must leave the pipe frame by frame: the programs open /dev/stdout themselves, so
# `stdbuf` has no effect on them, and 4 KiB blocks would be a quarter of a second of speech.
cat >/unbuffered.h <<'EOH'
#include <stdio.h>
static inline FILE *open_unbuffered(const char *path, const char *mode)
{
    FILE *f = fopen(path, mode);
    if (f && mode[0] == 'w')
        setvbuf(f, NULL, _IONBF, 0);
    return f;
}
#define fopen open_unbuffered
EOH
cd c-code
flags="-I. -include /unbuffered.h -w -O2 -fwrapv -fno-strict-aliasing"
make -s cdecoder sdecoder scoder ccoder CFLAGS="$flags"

# Self-test: a tone through the encoder pair and back must come out as loud as the encoder's own
# synthesis, sample by sample.
awk 'BEGIN { for (i = 0; i < 24000; i++) { v = int(8000 * sin(i * 0.35) * (1 + sin(i * 0.002)) / 2);
             if (v < 0) v += 65536; printf "\\%03o\\%03o", v % 256, int(v / 256) } }' >/tone.esc
printf "$(cat /tone.esc)" >/in.pcm
./scoder /in.pcm /serial /expected.pcm >/dev/null 2>&1
./ccoder /serial /channel >/dev/null 2>&1
./cdecoder /dev/stdin /dev/stdout </channel 2>/dev/null \
    | ./sdecoder /dev/stdin /dev/stdout >/decoded.pcm 2>/dev/null
[ -s /decoded.pcm ] && cmp -s /expected.pcm /decoded.pcm || { echo "self-test failed" >&2; exit 1; }

strip cdecoder sdecoder
install -m 755 cdecoder sdecoder /out/
chown "$OWNER" /out/cdecoder /out/sdecoder
EOC

cat <<EOT
Built and tested: $out/cdecoder and $out/sdecoder

Give them to the plugin host with a compose.override.yaml next to compose.yaml:

    services:
      superhet-pluginhost:
        environment:
          SUPERHET_TETRA_CODEC_DIR: /opt/tetra-codec
        volumes:
          - $out:/opt/tetra-codec:ro

then: docker compose up -d superhet-pluginhost
EOT
