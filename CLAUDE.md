# Superhet – project guide for Claude

Self-hosted, single-user web SDR (modern alternative to OpenWebRX, SDR#-like freedom) with a process-based plugin system (decoder / codec / lookup / ui). Status: pre-alpha. See `docs/SCOPE.md`, `docs/ARCHITECTURE.md`, `docs/ROADMAP.md`, `docs/adr/`.

## Conventions
- Chat with the user in German, short and direct. Code, comments, docs, commits, issues: English only.
- Be honest about technical/legal limits; name existing alternatives.
- Conventional Commits (`feat:`, `fix:`, `docs:`, `chore:`, `refactor:`, `test:`, `ci:`; scope optional, e.g. `feat(dsp): ...`). Enforced by `.githooks/commit-msg`.
- Only commit when the user asks. Branch off `main` for features.
- License: AGPL-3.0-only. External decoders/codecs keep their own license and run as separate processes; never vendor ETSI TETRA codec or mbelib/AMBE code into this repo, images or releases.
- Architecture decisions go into `docs/adr/NNNN-title.md` (status, context, decision, consequences).
- Rust: stable toolchain, edition 2024, `cargo fmt`, `cargo clippy -D warnings`, no `unwrap()` outside tests.
- Frontend: React + Vite + TypeScript (strict) + Tailwind, pnpm. Hot paths (waterfall, audio) live outside React render cycles.

## Layout
- `crates/superhet-api` – binary `superhet-api` (axum edge: HTTP, WebSocket, auth; `/healthz`, `/readyz`; port 8073, the only published one)
- `crates/superhet-sdrd` – binary `superhet-sdrd` (device + DSP daemon, one per SDR; port 8074)
- `crates/superhet-pluginhost` – binary `superhet-pluginhost` (supervises out-of-process plugins; port 8075)
- `crates/superhet-worker` – binary `superhet-worker` (background jobs, event consumers; port 8076)
- `crates/superhet-notify` – notification rule matching, templates, SSRF-guarded webhook / SMTP / Web Push senders (worker evaluates and sends, api validates)
- `crates/superhet-backup` – logical backup/restore archive (zip + JSONL, optional AES-GCM/Argon2id encryption, transactional import, schedule helpers; used by api and worker; `docs/backup.md`, ADR-0030)
- `crates/superhet-buildinfo` – version / git revision / build date baked in at image build time + semver comparison (ADR-0037) · `crates/superhet-updater` – binary `superhet-updater` (optional, compose profile `updater`, own image: applies updates through the mounted Docker socket = root on the host; port 8077, internal only; `docs/updates.md`)
- `crates/superhet-bus` – NATS subjects (`sh.v1.*`, versioned) + connect helper · `crates/superhet-db` – PostgreSQL pool + migrations (`migrations/`)
- Config via env: `SUPERHET_DATABASE_URL`, `SUPERHET_NATS_URL`, `SUPERHET_NATS_USER`/`SUPERHET_NATS_PASSWORD`, `SUPERHET_LISTEN`, `SUPERHET_ALLOWED_ORIGINS` (api WebSocket origin allowlist; default same-origin), `SUPERHET_WEB_DIR` (api static web UI, default `/usr/share/superhet/web`; served without auth), `SUPERHET_SETUP_TOKEN` (optional fixed first-run token), `SUPERHET_COOKIE_SECURE` (`auto|true|false`), `SUPERHET_TRUST_PROXY` (honour `X-Forwarded-*` from every peer), `SUPERHET_TRUSTED_PROXIES` (api: CIDR list of reverse proxies whose forwarding headers are believed; `docs/client-addresses.md`), `SUPERHET_REVERSE_DNS` (api, default on), `SUPERHET_GEOIP_DB` (api: user-supplied MMDB paths for offline GeoIP; never bundled), `SUPERHET_EVENT_RETENTION_DAYS` (worker: decoder history retention, default 30, `0` = keep; admin history page, search and streamed CSV / JSON Lines export: `docs/api-decoder-history.md`, ADR-0035), `SUPERHET_MAP_TILE_URL` / `SUPERHET_MAP_ATTRIBUTION` / `SUPERHET_MAP_ATTRIBUTION_URL` (api: ADS-B map tile server, default OpenStreetMap; fetched through the api's caching tile proxy), `SUPERHET_MAP_TILE_MODE` (`proxy` default | `direct` = browser fetches, CSP `img-src` follows), `SUPERHET_MAP_TILE_CACHE_DIR` (default `/data/tiles`), `SUPERHET_MAP_TILE_CACHE_MAX_MB` (default 512; `docs/plugins-adsb.md`), `SUPERHET_AIRCRAFT_DB_DIR` (api: where the downloaded aircraft database archive is kept, default `/data/aircraft-db`) / `SUPERHET_AIRCRAFT_DB_FILE` (api: offline import of a Mictronics export; the data is never shipped, ODC-By, `docs/plugins-adsb.md`, ADR-0026), `SUPERHET_ADSB_ONLINE` (api: `off` locks the opt-in online aircraft details off, `adsbdb`/`planespotters`/`all` locks those on, unset = admin switches; sends ICAO address and callsign to those services; `docs/plugins-adsb.md`, ADR-0033), `SUPERHET_RECORDINGS_DIR` (api: recordings library, default `/data/recordings`) / `SUPERHET_RECORDINGS_MAX_GB` (quota, default 20, `0` = off; oldest non-kept first) / `SUPERHET_REPLAY_SECONDS` (instant replay window, default 60; `docs/recordings.md`, ADR-0028), `SUPERHET_WEATHER_DIR` (api + pluginhost, passed to plugins: image store of the weather plugin, default `/data/recordings/weather`) / `SUPERHET_WEATHER_MAX_GB` (api: gallery quota, default 5, `0` = off) / `SUPERHET_SATDUMP_PATH` (pluginhost, passed to plugins: alternative `satdump`; `docs/plugins-weather.md`, `docs/api-weather.md`), `SUPERHET_DSD_FME_PATH` (pluginhost, passed to plugins: path of the user-installed `dsd-fme` for the DMR/dPMR/NXDN plugin; never shipped, `docs/plugins-dsd.md`), `SUPERHET_TETRA_CODEC_DIR` (pluginhost, passed to plugins: directory with the user's ETSI TETRA codec `cdecoder`/`sdecoder`; never shipped, `docs/plugins-tetra.md`), `SUPERHET_TETRA_RX_PATH` (same, optional: location of `tetra-rx` outside the image), `SUPERHET_DREAM_PATH` (same, optional: a Dream 2.4 other than the one in the image, e.g. built with fdk-aac for xHE-AAC; DRM plugin, `docs/plugins-drm.md`, ADR-0038), `SUPERHET_MAX_VFOS` (sdrd: VFO cap per device, default 8, max 64), `SUPERHET_IQ_RING_SECONDS` / `SUPERHET_IQ_RING_MAX_MB` (sdrd: optional wideband IQ ring for "save the last N s as SigMF", default off, RAM about 4.8 MB/s at 2.4 MS/s plus 25 %; `docs/recordings.md`, ADR-0028), `SUPERHET_DEVICE_ID` / `SUPERHET_DEVICE_LABEL` (sdrd: device id in API paths and subjects, default `dev0`; picker name; several sticks: `docs/multi-device.md`, `deploy/compose.device2.yaml`), `SUPERHET_PLUGIN_DIR` / `SUPERHET_BUNDLED_PLUGIN_DIR` (pluginhost: installed plugins, default `/data/plugins`; plugins shipped in the image, default `/usr/share/superhet/plugins`; `docs/plugins-decoders.md`), `SUPERHET_PLUGIN_DIR` (pluginhost: installed plugins, default `/data/plugins`; contract `docs/plugin-contract.md`, REST `docs/api-plugins.md`, ADR-0015; pluginhost also takes `SUPERHET_DATABASE_URL` to keep started instances across restarts). Users, roles, guest policy, audit retention and IP mode live in the database and the admin API (`docs/api-users.md`, `docs/api-audit.md`), `SUPERHET_METRICS_LISTEN` (api: separate unauthenticated `/metrics` listener, off by default; sdrd/worker serve `/metrics` on their internal ports; `docs/perf.md`), `SUPERHET_SMTP_HOST`/`_PORT`/`_USER`/`_PASSWORD`/`_FROM`/`_TLS` and `SUPERHET_VAPID_SUBJECT` (worker: notification e-mail and Web Push contact; `docs/notifications.md`, ADR-0027), `SUPERHET_SHARE_MAX_LISTENERS` (api: connections of all public share links together, default 100; links, embed player and limits: `docs/api-share.md`, ADR-0029), `SUPERHET_BACKUP_DIR` / `_SCHEDULE` / `_KEEP` / `_PASSPHRASE` / `_CREDENTIALS` / `_HISTORY` (worker: scheduled logical backups; api: `SUPERHET_BACKUP_MAX_UPLOAD_MB`, `SUPERHET_BACKUP_TMP`; `docs/backup.md`, ADR-0030), `SUPERHET_SURVEY_RETENTION_DAYS` (worker: age after which the band survey's heat map is pruned, default 30, `0` = keep; `docs/band-survey.md`, ADR-0036), `SUPERHET_UPDATE_CHECK` (api: `off|on` fixes the update-check switch; the check contacts api.github.com every 6 h) / `SUPERHET_UPDATER_URL` / `SUPERHET_UPDATER_TOKEN` (api + updater: shared secret of the optional updater service) / `SUPERHET_INSTALL_DIR` (updater: absolute install directory) / `SUPERHET_UPDATE_BACKUP_DIR` (api: pre-update backup, default `/data/backups`) / `SUPERHET_UPDATE_API_URL` (api, tests only; `docs/updates.md`, ADR-0037), `SUPERHET_OIDC_*` / `SUPERHET_PUBLIC_URL` (api: optional OpenID Connect login; client secret env-only; `docs/api-oidc.md`, ADR-0019)
- `crates/superhet-satpass` – satellite element sets (TLE / OMM) and pass prediction with SGP4, pure Rust, plus the weather satellite catalogue (`docs/plugins-weather.md`, ADR-0034)
- `crates/superhet-survey` – band survey logic shared by sdrd, worker and api (hop plan, detection, band-plan classification, schedule; pure, no I/O; `docs/band-survey.md`, ADR-0036)
- `crates/superhet-device` – device abstraction (RTL-SDR first; Soapy/rtl_tcp later)
- `crates/superhet-dsp` – FFT, DDC, demodulators, resampling
- `crates/superhet-plugin-protocol` – versioned plugin contract (manifest, wire types, schemas in `schema/`, contract test suite) · `crates/superhet-plugin-adapters` – binary `superhet-plugin-adapter` (runs multimon-ng / direwolf / rtl_433 / jt9 / wsprd for the first decoder plugins; golden tests on SigMF recordings)
- `web/` – frontend · `plugins/` – first-party plugin manifests · `deploy/` – Docker, NATS config, udev, systemd · `scripts/` – dev/analysis scripts

## Commands
- Dev setup (hooks): `scripts/setup-dev.sh`
- All checks: `scripts/check.sh`
- Rust: `cargo fmt --all --check` · `cargo clippy --workspace --all-targets -q -- -D warnings` · `cargo nextest run --failure-output final` (fallback `cargo test -q`)
- Web: `pnpm -C web install` · `pnpm -C web lint` · `pnpm -C web build` · `pnpm -C web test -- --silent`
- Browser smoke test (Playwright, Chromium; needs Docker for a throwaway PostgreSQL + NATS): `scripts/e2e.sh` (builds, starts the stack on :18073, runs `web/e2e`; `E2E_SKIP_BUILD=1` reuses builds). CI job `e2e`. Never on :8073.
- Security: `cargo deny check` (`deny.toml`) · `gitleaks` (`.gitleaks.toml`, run by pre-commit if installed and in CI)
- Run: `scripts/gen-secrets.sh` (creates `.env` once) then `docker compose up --build`
- DB tests: `DATABASE_URL=postgres://... cargo test -p superhet-db` (skipped when unset)

## Pitfalls
- RTL-SDR on the host: blacklist `dvb_usb_rtl28xxu`, install udev rules (`deploy/udev/`), see `docs/setup-host.md` (P1).
- RTL-SDR v5 has ~2.4 MS/s usable bandwidth and no usable HF without an upconverter.

---
### Orchestrator-Modus (Token-Disziplin)

**Rolle:** Du bist in diesem Projekt Orchestrator, nicht Ausführender. Dein Hauptkontext ist teuer, weil er bei jedem Turn komplett mitgeschickt wird. Ziel: Hauptkontext klein halten, Arbeit in isolierte Subagents auslagern, nur Ergebnisse zurückholen.

**Grundregeln**
1. Hauptkontext = Plan + Entscheidungen + Ergebnisse. Keine Datei-Dumps, keine langen Logs, keine kompletten Diffs im Hauptchat.
2. Delegieren statt selbst lesen, sobald eine Aufgabe: mehr als ~3 Dateien lesen/durchsuchen erfordert, lange Ausgaben erzeugt (Tests, Builds, Logs, grep über das Repo), oder in sich abgeschlossen ist (Feature-Teil, Refactoring einer Datei, Recherche).
3. Selbst machen, wenn es schneller ist als der Briefing-Overhead: einzelne bekannte Datei, kleine Edits, kurze Befehle. Ein Subagent startet kalt und kostet ebenfalls Tokens – Delegation lohnt sich nur bei echtem Kontext-Ballast.
4. Kein doppeltes Lesen. Was ein Subagent schon zusammengefasst hat, liest du nicht nochmal selbst.

**Subagent-Briefing (Pflichtformat)**
```
ZIEL: <ein Satz>
KONTEXT: <nur relevante Fakten, Pfade, Konventionen – max. ~10 Zeilen>
GRENZEN: <was nicht angefasst wird>
FERTIG WENN: <prüfbares Kriterium, z. B. Tests grün>
RÜCKGABE: max. 15 Zeilen – was geändert wurde (Dateien), Ergebnis, offene Punkte.
          Keine Code-Blöcke, keine Logs, außer bei Fehlern (dann nur die relevanten Zeilen).
```

**Modellwahl**
- Suchen, Lesen, Zusammenfassen, Logs auswerten → `haiku` bzw. eingebauter `Explore`-Agent.
- Implementierung, Refactoring → `sonnet`.
- Architekturentscheidungen → triffst du selbst im Hauptkontext, basierend auf den Zusammenfassungen.

**Token-Sparsamkeit**
- Ausgaben immer begrenzen: `| head -n 50`, `| tail -n 30`, `grep -c`, `--quiet`, `-q`.
- Tests: nur Fehlschläge ausgeben (z. B. `cargo nextest run --failure-output final`, `pnpm test -- --silent`).
- Dateien gezielt lesen (Zeilenbereiche), nie komplett, wenn nur eine Funktion relevant ist.
- Wiederkehrende Analysen als Skript in `scripts/` ablegen.

**Projektgedächtnis statt Chat-Gedächtnis**
- Dauerhaftes Wissen (Architektur, Konventionen, Befehle, Fallstricke) → `CLAUDE.md` bzw. `docs/`.
- Laufender Arbeitsstand → `HANDOFF.md` mit: `## Ziel`, `## Erledigt`, `## Offen / Nächster Schritt`, `## Entscheidungen (mit Kurzbegründung)`, `## Relevante Dateien`.
- `HANDOFF.md` nach jedem abgeschlossenen Teilschritt aktualisieren (kurz, Stichpunkte).

**Kontext-Hygiene**
- Wenn der Kontext groß wird oder ein Teilziel abgeschlossen ist: `HANDOFF.md` aktualisieren, dann sagen: „Kontext ist groß – bitte `/compact` ausführen“ bzw. bei Themenwechsel „`/clear` ausführen, Stand liegt in HANDOFF.md“. Du kannst Slash-Commands nicht selbst ausführen – schlag sie proaktiv vor.
- Neuer Chat startet mit `CLAUDE.md` (automatisch) + `HANDOFF.md` lesen. Nicht das ganze Repo erkunden.

**Antwortstil im Hauptchat:** Kurz. Plan als Stichpunkte, Ergebnisse als Zusammenfassung. Keine Wiederholung von Subagent-Ergebnissen in voller Länge. Keine Erklärungen von Dingen, die nicht gefragt wurden.
---
