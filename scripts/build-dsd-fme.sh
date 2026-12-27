#!/usr/bin/env bash
# Build `dsd-fme` for the DMR / dPMR / NXDN plugin (docs/plugins-dsd.md, "Installing dsd-fme").
#
#   scripts/build-dsd-fme.sh [output directory]
#
# dsd-fme and the vocoder library it links (mbelib) are third-party projects with their own
# licences, and the vocoder is covered by patents in some countries: read "Legal notes" in
# docs/plugins-dsd.md first. Superhet does not contain or ship either of them; this script fetches
# both from their authors, for you, when you run it. Do not pass the result on.
#
# Everything is compiled in a throwaway container with the base image of Superhet. The output
# directory holds the program and the libraries it needs, so it runs inside the
# superhet-pluginhost container as it is. Needs docker and about 1 GB of disk while building.
set -euo pipefail

[ $# -le 1 ] || { sed -n '2,5p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }
out=${1:-dsd-fme}
dsd_commit=${DSD_FME_COMMIT:-44422a1a80dab7e77a83c8cb62d90e445097997d}
mbe_commit=${MBELIB_COMMIT:-34adf9f054bc5650ace162a4917dcbc2cfa6102e}
mkdir -p "$out"
out=$(realpath -- "$out")
if [ -n "$(ls -A "$out")" ] && [ ! -x "$out/dsd-fme" ]; then
    echo "$out is not empty and holds no dsd-fme; choose another directory." >&2
    exit 1
fi

docker run --rm -i -v "$out":/out -e OWNER="$(id -u):$(id -g)" \
    -e DSD="$dsd_commit" -e MBE="$mbe_commit" debian:bookworm-slim sh -eu <<'EOC'
export DEBIAN_FRONTEND=noninteractive
{ apt-get update && apt-get install -y --no-install-recommends build-essential cmake git \
    ca-certificates pkg-config patchelf libsndfile1-dev libncurses-dev libpulse-dev \
    libcodec2-dev; } >/tmp/apt.log 2>&1 || { tail /tmp/apt.log; exit 1; }
fetch() {
    git init -q "$1" && cd "$1" && git fetch -q --depth 1 "$2" "$3" && git checkout -q FETCH_HEAD
}
build() {
    cmake -S "$1" -B "$1/build" -DCMAKE_BUILD_TYPE=Release >/tmp/build.log 2>&1 \
        && make -C "$1/build" -j"$(nproc)" >>/tmp/build.log 2>&1 || { tail -30 /tmp/build.log; exit 1; }
}
fetch /src/mbelib https://github.com/lwvmobile/mbelib "$MBE"
build /src/mbelib
make -C /src/mbelib/build install >/dev/null && ldconfig
fetch /src/dsd-fme https://github.com/lwvmobile/dsd-fme "$DSD"
build /src/dsd-fme
bin=$(find /src/dsd-fme/build -name dsd-fme -type f -perm -u+x | head -n1)

rm -rf /out/dsd-fme /out/lib && mkdir -p /out/lib
install -m 755 "$bin" /out/dsd-fme && strip /out/dsd-fme
# Its libraries come along (all but the C library, which the image has).
ldd "$bin" | awk '$3 ~ /^\// { print $3 }' \
    | grep -vE '/(libc|libm|libpthread|libdl|librt|libresolv)\.so' | while read -r lib; do cp -L "$lib" /out/lib/; done
patchelf --force-rpath --set-rpath '$ORIGIN/lib' /out/dsd-fme
for lib in /out/lib/*; do patchelf --force-rpath --set-rpath '$ORIGIN' "$lib"; done
for project in mbelib dsd-fme; do
    [ ! -f "/src/$project/COPYRIGHT" ] || cp "/src/$project/COPYRIGHT" "/out/COPYRIGHT.$project"
done
chown -R "$OWNER" /out
EOC

# It must start in the plain image, without anything installed there.
help=$(docker run --rm -v "$out":/opt/dsd-fme:ro debian:bookworm-slim /opt/dsd-fme/dsd-fme -h 2>&1 || true)
case "$help" in
    *"Build Version"*) ;;
    *) printf '%s\n' "$help" | tail -5 >&2; echo "the program does not start" >&2; exit 1 ;;
esac

cat <<EOT
Built: $out/dsd-fme

Give it to the plugin host with a compose.override.yaml next to compose.yaml:

    services:
      superhet-pluginhost:
        environment:
          SUPERHET_DSD_FME_PATH: /opt/dsd-fme/dsd-fme
        volumes:
          - $out:/opt/dsd-fme:ro

then: docker compose up -d superhet-pluginhost
EOT
