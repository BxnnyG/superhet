# Architecture decision records

Format: one file per decision, `NNNN-short-title.md`, sections *Status*, *Context*, *Options*, *Decision*, *Consequences*. Status is one of `proposed`, `accepted`, `superseded by NNNN`, `deprecated`. Accepted ADRs are not edited in substance; write a new ADR that supersedes them.

| ADR | Title | Status |
|---|---|---|
| [0001](0001-backend-dsp-approach.md) | Backend DSP approach | accepted |
| [0002](0002-frontend-framework.md) | Frontend framework | accepted |
| [0003](0003-plugin-execution-model.md) | Plugin execution model | accepted |
| [0004](0004-tetra-demodulator.md) | TETRA receive stack (TMO + DMO) | accepted |
| [0005](0005-codec-plugin-concept.md) | Codec plugin concept | accepted |
| [0006](0006-database.md) | Database | accepted |
| [0007](0007-service-decomposition-and-bus.md) | Service decomposition and message bus | accepted |
| [0008](0008-local-auth.md) | Local admin authentication | accepted |
| [0009](0009-zoom-fft.md) | Zoom FFT (real resolution when zoomed) | accepted |
| [0010](0010-wfm-stereo-and-rds.md) | WFM stereo, stereo audio streams and native RDS | accepted |
| [0011](0011-users-roles-and-guest-access.md) | Users, roles and guest access (amends 0008) | accepted |
| [0012](0012-audit-log-and-admin-console.md) | Audit log and admin console | accepted |
| [0013](0013-dab-via-plugin.md) | DAB/DAB+ via plugin | accepted |
| [0014](0014-plugin-contract-v1-and-host-supervision.md) | Plugin contract v1 and host supervision | accepted |
| [0015](0015-plugin-wiring.md) | Plugin wiring: input taps, claims, persistence, durable events | accepted |
| [0016](0016-dab-plugin-design.md) | DAB plugin design (addendum to 0013) | accepted |
| [0017](0017-adsb-plugin-and-map.md) | ADS-B plugin (readsb) and the aircraft map | accepted |
| [0018](0018-digital-voice-plan.md) | Digital voice plan: M17 bundled, everything encumbered stays external | accepted |
| [0019](0019-oidc-login.md) | Optional OpenID Connect login | accepted |
| [0020](0020-multi-device.md) | Several local SDRs, one daemon each | accepted |
| [0021](0021-tetra-receive-plugin.md) | TETRA receive plugin: own demodulator, osmo-tetra's tetra-rx, the user's ETSI codec | accepted |
| [0022](0022-plugin-ui-panels.md) | Plugin web panels in a sandboxed frame | accepted |
| [0023](0023-device-access.md) | Per-device access policies | accepted |
| [0024](0024-oidc-logout.md) | OIDC logout: RP-initiated and back-channel | accepted |
| [0025](0025-scanner.md) | Scanner in the device daemon, detection on the spectrum | accepted |
| [0026](0026-adsb-aircraft-database-and-range.md) | ADS-B aircraft database (Mictronics, ODC-By) and range statistics | accepted |
| [0027](0027-notifications.md) | Notifications: rules, targets, outbox delivery | accepted |
| [0028](0028-recordings-and-instant-replay.md) | Recordings and instant replay in the API service, no re-encoding | accepted |
| [0029](0029-share-links.md) | Public receiver page: share links and the embeddable player | accepted |
| [0030](0030-backup-and-restore.md) | Backup and restore: logical archive (optionally encrypted), ops scripts, scheduled backups | accepted |
| [0031](0031-ais-acars-vdl2-plugins.md) | AIS, ACARS and VDL Mode 2 plugins (AIS-catcher, acarsdec, dumpvdl2) | accepted |
| [0032](0032-ft8-ft4-wspr-plugin.md) | FT8 / FT4 / WSPR through the WSJT-X decoders (`jt9`, `wsprd`), UTC slots cut by the adapter | accepted |
| [0033](0033-adsb-online-details.md) | ADS-B aircraft panel with opt-in online details (adsbdb, Planespotters), charts and seen-before | accepted |
| [0034](0034-weather-satellites.md) | Weather satellites: Meteor-M LRPT through SatDump, SGP4 pass prediction, image gallery | accepted |
| [0035](0035-admin-decoder-history-and-aircraft-db-auto-update.md) | Admin decoder history with streaming export, and scheduled aircraft database updates | accepted |
| [0036](0036-band-survey.md) | Band survey: two-phase sweep that yields to users, classified and stored as aggregates | accepted |
| [0037](0037-in-app-version-and-updates.md) | In-app version, GitHub update check and an optional updater service (Docker socket, opt-in) | accepted |
| [0038](0038-drm-plugin.md) | DRM receive as a decoder plugin around Dream (GPL, in the image; no fdk-aac, so no xHE-AAC) | accepted |
| [0039](0039-ais-vessel-panel.md) | AIS vessel panel: flag from the MMSI, hull to scale, speed-coloured track, local seen-before, filters; no online photo source | accepted |
| [0041](0041-tetra-direct-mode.md) | TETRA direct mode: an own Rust receiver next to `tetra-rx` in the TETRA plugin | accepted |
| [0042](0042-device-supervision.md) | The device daemon outlives its sample stream: reopen with backoff, honest signal state, liveness unchanged | accepted |
| [0044](0044-retune-notice-to-plugins.md) | Telling a plugin that its receiver was retuned (`tuned` capability) | accepted |
