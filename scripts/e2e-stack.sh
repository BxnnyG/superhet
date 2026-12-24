#!/usr/bin/env bash
# Throwaway stack for the browser smoke tests (web/e2e): superhet-api + two superhet-sdrd (file
# backend with a noise capture) + superhet-worker + superhet-pluginhost on loopback test ports,
# serving web/dist. The plugin host seeds the first-party plugins (plugins/pocsag, aprs, rtl433, dab, adsb, ais;
# their tools are not needed until an instance starts) and gets a private plugin directory;
# the plugin smoke test installs plugins/example-echo (python3) from its path.
# Runs in the foreground until it gets a signal (Playwright's webServer does that), then stops
# everything it started.
#
# Needs: a FRESH PostgreSQL database and a NATS server (JetStream not required), given as
# SUPERHET_DATABASE_URL / SUPERHET_NATS_URL (optionally SUPERHET_NATS_USER/PASSWORD; JetStream
# enabled for the plugin events), the four debug binaries (cargo build -p superhet-api
# -p superhet-sdrd -p superhet-worker -p superhet-pluginhost -p superhet-plugin-adapters) and web/dist
# (pnpm -C web build).
# scripts/e2e.sh sets all of that up locally.
#
# Ports (loopback only): api E2E_PORT (default 18073), sdrd +1, pluginhost +2, worker +3, second sdrd +4,
# updater +5, mocked release server +6.
# Never 8073.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${SUPERHET_DATABASE_URL:?set SUPERHET_DATABASE_URL to a fresh throwaway database}"
: "${SUPERHET_NATS_URL:?set SUPERHET_NATS_URL}"
port="${E2E_PORT:-18073}"
if [ "$port" = 8073 ]; then
    echo "refusing to use port 8073 (a real instance)" >&2
    exit 1
fi
bins="$(cd "${E2E_BIN_DIR:-target/debug}" && pwd)"
web="${E2E_WEB_DIR:-web/dist}"
for f in superhet-api superhet-sdrd superhet-worker superhet-pluginhost superhet-plugin-adapter superhet-updater; do
    [ -x "$bins/$f" ] || { echo "missing $bins/$f (cargo build -p $f)" >&2; exit 1; }
done
[ -f "$web/index.html" ] || { echo "missing $web/index.html (pnpm -C web build)" >&2; exit 1; }

work="$(mktemp -d)"
pids=()
cleanup() {
    trap - EXIT INT TERM
    for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
    wait 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT INT TERM

# The bundled plugins as the image has them: copies of the first-party plugin directories.
mkdir -p "$work/bundled" "$work/plugins"
for name in pocsag aprs rtl433 dab adsb ais dsd tetra drm; do cp -r "plugins/$name" "$work/bundled/$name"; done

# The DAB plugin runs the real adapter against a stand-in welle-cli (python3): blocks 5C and 6A
# carry the "DR Deutschland" ensemble, a tone plays as audio, the slide is a tiny PNG.
mkdir -p "$work/bin"
# E2E_WELLE=/path/to/welle-cli (or a wrapper) swaps in a real decoder for manual checks.
ln -s "${E2E_WELLE:-$(pwd)/crates/superhet-plugin-adapters/tests/dab/fake-welle-cli}" "$work/bin/welle-cli"
# The ADS-B plugin the same way: a stand-in readsb (python3) that serves two recorded
# aircraft.json files (E2E_READSB swaps in the real one). The file device here replays at
# 2.048 MS/s and cannot be retuned to the 2.4 MS/s of ADS-B, so no IQ arrives and the stand-in
# must not wait for it (the adapter test covers the IQ path).
if [ -n "${E2E_READSB:-}" ]; then
    ln -s "$E2E_READSB" "$work/bin/readsb"
else
    cat >"$work/bin/readsb" <<WRAP
#!/bin/sh
FAKE_READSB_NEEDS_IQ=0 exec python3 "$(pwd)/crates/superhet-plugin-adapters/tests/adsb/fake-readsb" "\$@"
WRAP
    chmod +x "$work/bin/readsb"
fi

# A stand-in for multimon-ng so the digital-mode scenario needs no decoder installed: it prints a
# page per second (the inverted decoder, -i, prints different text) until its stdin is closed.
mkdir -p "$work/tools"
cat >"$work/tools/multimon-ng" <<'FAKE'
#!/bin/sh
tag=normal
for a in "$@"; do [ "$a" = "-i" ] && tag=inverted; done
(
    n=0
    while :; do
        n=$((n + 1))
        echo "POCSAG1200: Address: 1234567  Function: 3  Alpha:   e2e $tag page $n"
        sleep 1
    done
) &
loop=$!
cat >/dev/null
kill "$loop" 2>/dev/null
FAKE
chmod +x "$work/tools/multimon-ng"
# And one for AIS-catcher (python3): a small fleet as NMEA, one cycle every 1.5 s until stdin
# closes (the AIS vessel panel scenario, web/e2e/zz-ais.e2e.ts).
cat >"$work/tools/AIS-catcher" <<WRAP
#!/bin/sh
exec python3 "$(pwd)/crates/superhet-plugin-adapters/tests/ais-fleet/fleet.py"
WRAP
chmod +x "$work/tools/AIS-catcher"
# The plugin host passes PATH on to plugins: the adapter binary and the stand-in tool.
case "$bins" in /*) bin_abs="$bins" ;; *) bin_abs="$PWD/$bins" ;; esac
export PATH="$bin_abs:$work/tools:$PATH"

# 1 s of random cu8 samples at 2.048 MS/s: valid IQ, plays in a loop.
if [ -n "${E2E_IQ_FILE:-}" ]; then
    ln -s "$E2E_IQ_FILE" "$work/noise.cu8"
else
    head -c 4096000 /dev/urandom >"$work/noise.cu8"
fi

# 1 s of noise plus one steady carrier 100 kHz above the centre of the second device: the scanner
# scenario (web/e2e/zz-scanner.e2e.ts) finds it. A whole number of cycles per second, so the loop
# has no click.
python3 - "$work/carrier.cu8" <<'PY'
import math, random, struct, sys
rate, n = 2048000, 2048000
random.seed(7)
out = bytearray()
for i in range(n):
    ph = 2 * math.pi * 100000 * i / rate
    re = 0.3 * math.cos(ph) + random.uniform(-0.01, 0.01)
    im = 0.3 * math.sin(ph) + random.uniform(-0.01, 0.01)
    out += struct.pack("BB", round(127.5 + 127 * re), round(127.5 + 127 * im))
open(sys.argv[1], "wb").write(out)
PY

# Update check and updater (web/e2e/zz-updates.e2e.ts): a mocked GitHub (release list and the
# release's compose.yaml), an install directory and a stand-in `docker` that only logs, so the
# real updater runs its whole pipeline without touching Docker.
python3 scripts/e2e-mock-releases.py "$((port + 6))" &
pids+=($!)
mkdir -p "$work/install" "$work/backups"
printf 'name: old\n' >"$work/install/compose.yaml"
printf 'POSTGRES_PASSWORD=e2e-not-a-secret-pw\nSUPERHET_TAG=0.1.0\n' >"$work/install/.env"
cat >"$work/tools/docker" <<'FAKE'
#!/bin/sh
echo "$SUPERHET_TAG|$*" >> "$(dirname "$0")/docker-calls.log"
case "$*" in
*'version --short'*) echo 5.0.0 ;;
*'--format json'*) echo '{"services":{"superhet-api":{"image":"ghcr.io/bxnnyg/superhet:9.9.9"},"postgres":{"image":"postgres:18"}}}' ;;
*'config --services'*) printf 'postgres\nsuperhet-api\nsuperhet-updater\n' ;;
*' pull'*) echo 'superhet-api Pulling'; sleep 2; echo 'superhet-api Pulled' ;;
*' up '*) echo 'superhet-api Started'; sleep 1; echo 'superhet-api Healthy' ;;
*) : ;;
esac
FAKE
chmod +x "$work/tools/docker"

export SUPERHET_NATS_URL
export RUST_LOG="${RUST_LOG:-error}"

SUPERHET_LISTEN="127.0.0.1:$((port + 1))" \
    SUPERHET_DEVICE_ID=dev0 \
    SUPERHET_DEVICE="file:$work/noise.cu8?format=cu8&rate=2048000&freq=${E2E_IQ_FREQ:-100000000}&block=4096" \
    "$bins/superhet-sdrd" &
pids+=($!)

# A second daemon on its own file device (another centre, a label): the multi-device scenario
# (web/e2e/zz-devices.e2e.ts). The other scenarios stay on dev0.
SUPERHET_LISTEN="127.0.0.1:$((port + 4))" \
    SUPERHET_DEVICE_ID=dev1 \
    SUPERHET_DEVICE_LABEL="Second stick" \
    SUPERHET_IQ_RING_SECONDS=10 \
    SUPERHET_DEVICE="file:$work/carrier.cu8?format=cu8&rate=2048000&freq=145500000&block=4096" \
    "$bins/superhet-sdrd" &
pids+=($!)

SUPERHET_LISTEN="127.0.0.1:$port" \
    SUPERHET_MAP_TILE_MODE=direct \
    SUPERHET_SETUP_TOKEN="${E2E_SETUP_TOKEN:-e2e-setup-token-0123456789}" \
    SUPERHET_COOKIE_SECURE=false \
    SUPERHET_WEB_DIR="$web" \
    SUPERHET_RECORDINGS_DIR="$work/recordings" \
    SUPERHET_RECORDINGS_MAX_GB=1 \
    SUPERHET_UPDATE_API_URL="http://127.0.0.1:$((port + 6))/repo" \
    SUPERHET_UPDATER_URL="http://127.0.0.1:$((port + 5))" \
    SUPERHET_UPDATER_TOKEN=e2e-updater-token-0123456789 \
    SUPERHET_UPDATE_BACKUP_DIR="$work/backups" \
    "$bins/superhet-api" &
pids+=($!)

# The api applies the migrations; the worker starts once it answers.
for _ in $(seq 1 120); do
    curl -fsS "http://127.0.0.1:$port/healthz" >/dev/null 2>&1 && break
    sleep 0.5
done

SUPERHET_LISTEN="127.0.0.1:$((port + 3))" "$bins/superhet-worker" &
pids+=($!)

SUPERHET_UPDATER_LISTEN="127.0.0.1:$((port + 5))" \
    SUPERHET_UPDATER_TOKEN=e2e-updater-token-0123456789 \
    SUPERHET_INSTALL_DIR="$work/install" \
    SUPERHET_UPDATER_DOCKER="$work/tools/docker" \
    SUPERHET_UPDATER_RELEASE_BASE="http://127.0.0.1:$((port + 6))/download" \
    "$bins/superhet-updater" &
pids+=($!)

SUPERHET_LISTEN="127.0.0.1:$((port + 2))" \
    SUPERHET_PLUGIN_DIR="$work/plugins" \
    SUPERHET_BUNDLED_PLUGIN_DIR="$work/bundled" \
    PATH="$work/bin:$bins:$PATH" \
    "$bins/superhet-pluginhost" &
pids+=($!)

# Stop as soon as any process dies; the caller sees a non-zero exit.
wait -n
echo "e2e stack: a process exited" >&2
exit 1
