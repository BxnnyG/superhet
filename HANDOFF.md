# HANDOFF

Current state only; finished work is in the git history, the ADRs (`docs/adr/`) and the release notes.

## Ziel
Self-hosted web SDR on the feature level of the tools it replaces, with everything a user needs inside the app. Pre-alpha, latest release `v0.1.0-alpha.31` (2026-12-24).

## Erledigt (since alpha.26)
- Decoder history for admins with streamed export (ADR-0035), weather satellites (ADR-0034), phone layout, band survey with decoder probes (ADR-0036), in-app version and optional update helper (ADR-0037).
- OIDC: issuer check and "Test connection" (#150), extra audiences accepted when `azp` is this client, for ZITADEL (#149, #164).
- Known flaky tests fixed at their cause (#148, #163); daily security workflow (#162), first run green.
- alpha.30 / alpha.31: AIS vessel panel (ADR-0039), DRM (ADR-0038), survey follow-ups (#165), SSO reads UserInfo (#169) and accounts can be linked in the app (#172, ADR-0040), IQ replay ring and replay of all receivers (#170), TETRA direct mode (#173, ADR-0041), TETRA / digital voice / DRM offered in the web UI (#175).

## Offen / Nächster Schritt
- Merged after alpha.31 (#176): TMO / DMO select next to the Digital mode, overload notice no longer covers the centre; goes into alpha.32.
- TETRA TMO and DMO, DRM, AIS, ACARS and weather plugins still need checks on real signals. TETRA DMO is only tested against a transmitter written from the standard.
- The update helper (ADR-0037) has only run against a fake Docker so far; first real run still open.
- Later: own TETRA network, DSD and TETRA reference recordings, port 8073 behind the host firewall.

## Release and deploy
- Merge only with green checks; tag `vX.Y.Z-alpha.N` only on a green main. The image tag `next` moves on release tags, not on merges.
- Update installs with `install.sh --update`. A plain `docker compose pull` leaves an outdated `compose.yaml`.
- OIDC settings reject unknown keys: write a new key only after the running image knows it, otherwise SSO falls back to its defaults (off).

## Entscheidungen (mit Kurzbegründung)
- DSP: own pipeline + rustfft + librtlsdr FFI (dynamic channels, drop control) – ADR-0001.
- Frontend: React + Vite SPA – ADR-0002.
- Plugins: separate processes/containers; container plugins via `compose.plugins.yaml`, never a Docker socket – ADR-0003.
- TETRA: native Rust stack for TMO + DMO (own cell + MTM hotspot, voice is primary); osmo-tetra/tetra-kit only as CI oracles – ADR-0004.
- Codecs: separate repos, fetch from origin + checksum + local build + UI acknowledgement – ADR-0005.
- DB: PostgreSQL only (user requirement: real DB), monthly-partitioned events, tsvector + pg_trgm – ADR-0006.
- Services sdrd/api/pluginhost/worker + NATS JetStream; IQ only via Unix sockets; subjects `sh.v1.dev.<dev>.*`, `sh.v1.events.*` – ADR-0007.
- User preference: production-grade choices from the start, no shortcuts.
- P1.5 backend: guests live in memory (api restart drops them, accounts persist); guest idle clock only runs without an open WebSocket; audio is limited to own + shared (ownerless) VFOs for listeners/guests; profile load makes all VFOs shared; lock holder = account (`u:<id>`), admin `?force=true`; system audit events use core NATS (durable stream is a follow-up); append-only via trigger plus optional INSERT/SELECT-only DB role (docs/api-audit.md).

## Relevante Dateien
- docs/SCOPE.md, docs/ARCHITECTURE.md, docs/ROADMAP.md, docs/adr/, docs/licenses.md, SECURITY.md
- Cargo.toml, crates/*, web/, compose.yaml, deploy/, .env.example, scripts/{check,gen-secrets,setup-dev}.sh, .github/workflows/ci.yml
