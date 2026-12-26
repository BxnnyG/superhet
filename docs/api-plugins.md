# Plugin API

REST endpoints to manage plugins and their instances. They are a thin, audited edge in front of
the plugin host's bus API (`docs/plugin-contract.md`, ADR-0014 / ADR-0015): the API checks the
role and the Origin, validates the shape of the request, forwards it to
`sh.v1.plugin.ctl.<cmd>` and relays the host's answer. Without a bus every route answers
`503 {"code":"unavailable"}`; if the plugin host is not running, `503` with a message saying so.

All routes need a session; mutations also check the Origin and, for bodies, `Content-Type:
application/json`. Roles (`access::RULES`, `docs/api-users.md`):

| Route | Role |
|---|---|
| `GET /api/v1/plugins`, `GET /api/v1/plugin-instances[/{id}]` | `operator` |
| `POST /api/v1/plugin-instances`, `POST .../{id}/stop`, `POST .../{id}/restart`, `POST .../{id}/reconfigure`, `POST .../{id}/control` | `operator` |
| `GET .../{id}/status`, `GET .../{id}/media/{key}` | everybody who may see the decoder history (listener, guests per guest policy) |
| `POST /api/v1/plugins`, `DELETE /api/v1/plugins/{id}` | `admin` |
| `GET /api/v1/plugin-panels` | everybody who may see the decoder history |
| `GET /api/v1/plugin-ui/{plugin_id}/{path}` | **no session** (public, sandboxed assets) |

`listener` and guests get 403 everywhere. (Listing plugins is `operator` rather than `admin`
because an operator needs the plugin ids and manifests to start an instance.)

Errors are `{"v":1,"ok":false,"code":"...","error":"..."}`: `invalid` 400 (also `unsupported`),
`not_found` 404, `conflict` 409, `unavailable` 503, `timeout` 504, anything else 502.

## Plugins

`GET /api/v1/plugins` – `{"v":1,"ok":true,"plugins":[{"manifest":{...}}]}`, the active (highest)
version of every installed plugin with its full manifest (`schema/manifest.schema.json`). The
image brings POCSAG/FLEX, APRS and rtl_433 (`docs/plugins-decoders.md`); the host installs them on
its first start, so they are listed without any install call.

`POST /api/v1/plugins` `{"path":"/dir/with/plugin.toml"}` – install a plugin from a directory
**on the host running the plugin host** (inside its container: a mounted volume). The host
validates the manifest, refuses symbolic links and copies the tree to
`<plugin dir>/<id>/<version>`; build commands are shown in the manifest but not run. `201` with
`{"plugin":{"manifest":{...}}}`; `409 conflict` when that id and version is installed.

`DELETE /api/v1/plugins/{id}` – remove every version. `204`; `404` when not installed; `409`
while an instance of the plugin exists (stop it first).

## Web panels

`GET /api/v1/plugin-panels` – `{"ok":true,"panels":[{"plugin_id","name","version","title","placement":"inspector","entry":"index.html","reads":[plugin ids],"tune":bool}]}` for every installed plugin with a `[ui]` section (never its runtime, install or config sections). `entry` is the page below the UI root.

`GET /api/v1/plugin-ui/{plugin_id}/{path}` – one file of the plugin's panel, asked from the plugin host (`asset`). Public on purpose (a sandboxed frame has no session cookie; the files are plugin code, not secrets) and answered with the locked-down headers of `docs/plugins-ui-panels.md` (CSP with `sandbox allow-scripts`, `connect-src 'none'`, `nosniff`). `400` for an invalid plugin id or path (anything but plain `[A-Za-z0-9._-]` segments, so `..`, `%2e%2e`, backslashes and hidden files never reach the host), `404` for an unknown plugin, no panel, a file type that is not served or a missing file, `503` while the plugin host is down.

## Instances

Per-device access (ADR-0023): instance lists (`/plugin-instances`, `/plugin-streams`) leave out instances on devices the caller may not see; `GET` of one instance and its `status`/`media` need view access to the instance's device, starting an instance with a `device` and stop / restart / reconfigure / control need change access (`403 device_forbidden` / `device_read_only`). Instances without a device are not device-bound.

`GET /api/v1/plugin-streams` – listening view for listeners (and for guests while the guest policy shows decoder output): `{"ok":true,"instances":[...]}` with only `id`, `plugin_id`, `device`, `vfo`, `freq_hz`, `exclusive`, `state`, `audio_vfo` and `updated_unix_ms` of every instance that is not stopped. Never the configuration, process id, error text or counters. The plugin's audio is the pseudo VFO `audio_vfo` on `/api/v1/ws/audio`, open to every role; the call log and "now talking" come from `/status` and the decoder history. Starting, stopping, reconfiguring and the full records below stay `operator`.

`GET /api/v1/plugin-instances` – `{"instances":[InstanceInfo]}`;
`GET /api/v1/plugin-instances/{id}` – `{"instance":InstanceInfo}` (`404` for unknown ids).
`InstanceInfo`: `id`, `plugin_id`, `device`, `vfo`, `freq_hz`, `config`, `exclusive`, `state`
(`starting|running|backoff|error|stopped`), `pid`, `restarts`, `crashes_in_window`, `retry_in_ms`,
`last_error`, `events_ok`, `events_invalid`, `input_dropped`, `input_error`, `updated_unix_ms`
and the liveness counters `input_bytes` (sample bytes fed to the plugin), `input_level_db`
(smoothed input level, dBFS, `null` before the first chunk), `last_input_unix_ms`,
`last_event_unix_ms` (`null` until the first event), `created_unix_ms` and `reconfigures`.
The same documents stream on the bus subject `sh.v1.plugin.state` (no WebSocket yet: poll).

`POST /api/v1/plugin-instances` `{"plugin_id", "device"?, "vfo"?, "freq_hz"?, "config"?}` – start
an instance, `201` with `{"instance":InstanceInfo}`. Unknown fields are `400`.
- `device` + `vfo`: the plugin is fed with what that VFO demodulates (audio plugins, converted to
  the rate and format of the manifest) or with its baseband (IQ plugins). The VFO must exist; it
  can be any VFO of the device (also other users' VFOs: operators see all).
- exclusive plugin: `device` and, unless the manifest fixes it, `freq_hz` (the centre the device
  is tuned to while the instance runs; it must lie inside the manifest's range). The device is
  claimed, other VFOs outside the window are paused, the previous tuning returns on stop. `409`
  when another exclusive instance or a user lock holds the device.
- `device` only: informational binding, no input. `vfo` without `device`: `400`.
- The instance is stored and starts again after a plugin host restart.
- A shared instance lives as long as its VFO. Once the VFO is deleted (by a user, the guest
  cleanup, a profile load), the host stops and forgets the instance within about 10 s, also one
  restored at start-up, and records `plugin.orphan_removed`. A paused VFO or a device that is
  offline keeps its decoder; exclusive instances are bound to the device, not to a VFO.

`POST /api/v1/plugin-instances/{id}/stop` – stops the process (stdin closed, killed after 5 s,
whole process group), forgets the instance. `200` with the final `InstanceInfo` (`stopped`).
`POST /api/v1/plugin-instances/{id}/restart` – only for state `error`; clears the crash history
and starts again (`409` otherwise).
`POST /api/v1/plugin-instances/{id}/reconfigure` `{"config": {...}}` – replace the configuration
(the complete new one, `null` or `{}` for the plugin's defaults) and restart the process with it.
`200` with the `InstanceInfo`. The instance keeps its id, binding, counters and history; the
decoder is down for the moment the process needs to restart, and the restart is not counted as a
crash. A plugin whose manifest names a `[config] schema` (draft 2020-12) has the new config checked
against it first: a violation is `400` `invalid` with `error` `invalid configuration: baud.1: 700 is
not one of [512, 1200, 2400]` and `field` (`baud.1`, a dotted path, absent when the document as a
whole is wrong; unknown keys are named too); nothing is applied and the instance keeps running with
the old config. For plugins without a schema, and for rules a schema cannot express, a config the
plugin refuses shows up as `last_error` (the plugin validates at start); reconfigure again to fix
it, also from `error` or `backoff`. Other fields than `config` are `400`, unknown ids `404`.

`InstanceInfo` has one more field for plugins with audio output: `audio_vfo`, the pseudo VFO id of the instance's audio stream on the audio WebSocket (`docs/protocol-audio.md`).

## Framed plugins: status, media, control

`GET /api/v1/plugin-instances/{id}/status` – `{"v":1,"ok":true,"plugin_id","device","state","freq_hz","audio_vfo","status":{...}|null,"updated_unix_ms","media":[{"key","mime","size","revision"}]}`. `status` is the document the plugin last reported (its shape is the plugin's, DAB: `docs/plugins-dab.md`), `null` before the first one. Everybody who sees decoder output may read it, which is also how a listener finds out that DAB holds the device without being allowed to list instances.

`GET /api/v1/plugin-instances/{id}/media/{key}` – the latest binary object the plugin stored under `key` (a DAB slide `slide.<sid>`). Only `image/jpeg|png|gif|webp` are labelled as images, everything else is `application/octet-stream`; `X-Content-Type-Options: nosniff`, `ETag` is the revision, `Cache-Control: private, no-cache`. `404` for an unknown key.

`POST /api/v1/plugin-instances/{id}/control` `{...}` – the body (a JSON object, at most 16 KiB) is sent to the plugin as a control message (`docs/plugins-dab.md` lists the DAB commands). `409` while the plugin has no session.

## Audit

`plugin.install` (target: plugin id, details: path, version), `plugin.remove` (plugin id,
versions), `plugin.start` (instance id; plugin id, device, vfo, freq_hz), `plugin.stop`, `plugin.restart` and
`plugin.reconfigure` (instance id; plugin id) and `plugin.control` (instance id; details: the message). Refusals by the host (conflict, not found, invalid) are recorded
with outcome `denied`, other failures with `error`. Role refusals (403) are not recorded by the
route (like the other routes). Plugin crashes and removed orphans (`plugin.orphan_removed`: instance id; plugin id, device, vfo, reason) are the host's to report (`sh.v1.audit.>`).

## Events

What instances emit lands in the decoder history (`docs/api-decoder-events.md`): `source` is the
plugin id, `kind` the event type; filter with `source=` and `kind=`. The live feed
`/api/v1/ws/events?dev=` carries them too. The web UI for all of this is described in
`docs/plugins-ui.md`.

## ADS-B aircraft database and range statistics

Added by ADR-0026 (`docs/plugins-adsb.md`). Errors use the usual `{"v":1,"ok":false,"code","error"}`.

| Route | Access | Purpose |
|---|---|---|
| `GET /api/v1/adsb/aircraft-db` | everybody who sees decoders | `database` (source, licence, version, counts, `imported_ms`, or `null`), `offer` (what the admin button fetches, `file` = `SUPERHET_AIRCRAFT_DB_FILE`, `archive` = a downloaded archive exists) and `job` (`state` idle / downloading / importing / done / failed, `message`) |
| `GET /api/v1/adsb/lookup?icao=3c6444,..&operator=DLH,..` | same | Up to 400 six-digit hex addresses and airline designators; answers `aircraft` (`reg`, `type`, `type_desc`, `class`, `wake`, `military`, only known ones) and `operators` (`name`, `country`, `callsign`). A local query. `400` for malformed values |
| `GET /api/v1/adsb/history?icao=3c6444` | same | When the decoder history first and last heard the aircraft: `{"v":1,"seen":false}` or `seen: true` with `events`, `days`, `first_ms`, `last_ms` and `callsigns` (`callsign`, `events`, `last_ms`, newest first, at most 8). A local query over the devices the caller may view; `400` for a malformed address (ADR-0033) |
| `GET /api/v1/ais/history?mmsi=244670316` | same | When the decoder history first and last heard an AIS vessel: `{"v":1,"seen":false}` or `seen: true` with `events`, `days`, `first_ms`, `last_ms` and `names` (`name`, `events`, `last_ms`, newest first, at most 8). A local query over the devices the caller may view; `400` unless the MMSI is up to nine digits (ADR-0039) |
| `GET /api/v1/adsb/online?icao=3c6444&callsign=DLH400` | same | Online details from the sources an admin enabled (ADR-0033). Always `enabled`, `locked` (the environment decides), `sources` (`adsbdb`, `planespotters`: `off`, `ok`, `not_found`, `unavailable` or `rate_limited`) and, when found, `aircraft` (`registration`, `type`, `icao_type`, `manufacturer`, `owner`, `owner_country`, `owner_country_iso`), `route` (`origin`, `destination`, optional `midpoint`: `name`, `icao`, `iata`, `city`, `country`, `country_iso`, `lat`, `lon`, `elevation_ft`; `callsign`, `callsign_iata`, `airline`) and `photo` (`src`, `link`, `photographer`, `width`, `height`: the photo service's URLs, unchanged, for the viewer's browser). `callsign` is optional (2 to 8 letters or digits). While everything is off no request leaves the server. `400` for malformed values |
| `GET /api/v1/admin/adsb/online` | admin | `settings` (the stored switches `enabled`, `adsbdb`, `planespotters`), `effective` (what is in force), `locked` (`SUPERHET_ADSB_ONLINE` is set), `env` and `sources` (name, URL, what it provides and what is sent) |
| `PUT /api/v1/admin/adsb/online` `{"enabled":bool,"adsbdb":bool,"planespotters":bool}` | admin | Replace the switches; audited as `settings.change` (`adsb_online`); the page's CSP follows at once |
| `GET /api/v1/adsb/range?device=dev0&hours=24` | same, plus view access to the device (`device_forbidden` otherwise) | `receiver`, `since_ms`, `sector_deg` (5), `cells` (`[sector, band, km, icao]`), `bucket_s` and `series` (`[ts_ms, msgs_per_s, aircraft, with_position]`); `hours` 1 to 720 |
| `DELETE /api/v1/adsb/range?device=dev0` | operator, plus change access to the device | Forget cells, receiver position and activity; `{"removed_cells": n}`; audited |
| `POST /api/v1/admin/adsb/aircraft-db` `{"source":"download"\|"file"}` | admin | Start the import in the background (`202`; `409` while one runs; `400` when `file` has nothing to read); audited as `adsb.aircraft_db.update` |
| `DELETE /api/v1/admin/adsb/aircraft-db` | admin | Remove the imported database; audited |
