# ADS-B plugin

`org.superhet.decoder.adsb` (`plugins/adsb`), decision record ADR-0017. An exclusive,
framed-transport plugin around `readsb` (wiedehopf's dump1090 fork, a separate GPL-3.0-or-later
process): aircraft on 1090 MHz with callsign, altitude, speed, track, position and signal level,
as a live map and table in the web UI and as events in the decoder history.

## What it does

- **Takes the whole device.** One instance claims the device at 1090 MHz and 2.4 MS/s (`cu8`;
  readsb decodes at exactly this rate). VFOs outside the window are paused while it runs, nobody
  can retune, stopping gives the previous tuning back (ARCHITECTURE 3.4, ADR-0015). Only one
  exclusive plugin (ADS-B or DAB) can run per device.
- **Live picture.** Every aircraft heard in the last 60 seconds, refreshed about once a second:
  ICAO address, callsign, barometric altitude (or "ground"), ground speed, track, climb rate,
  position, squawk, emitter category, signal level and message count. It is the plugin's `status`
  document; nothing of it is stored.
- **History.** `adsb.aircraft` events in the decoder history (`docs/api-decoder-events.md`):
  when an aircraft first shows a callsign or a position, when one of them first appears later,
  and then at most once per `event_interval_s` per aircraft. Sparse on purpose: a track log of
  every aircraft would be millions of rows a day.
- **Aircraft database and range statistics** (ADR-0026): registration, type, airline and country
  from an openly licensed database the admin imports, and the receiver's range per direction and
  altitude (sections below).
- **Online details** (ADR-0033, off by default): photo, route, airline and full type name from
  adsbdb.com and Planespotters.net once an admin switches them on (section below).
- **Not done:** no flight-plan data of your own (a route comes only from the opt-in online source),
  no MLAT, no UAT (978 MHz), no recording of tracks.

## Using it

Web UI: the **ADS-B** tab (`docs/plugins-ui.md`). Operators press **Start ADS-B...**, confirm the
takeover (optionally entering the receiver position) and the map and table overlay opens.
Listeners and guests (per policy) see the same view read-only. API:

```
POST /api/v1/plugin-instances  {"plugin_id":"org.superhet.decoder.adsb","device":"dev0"}
GET  /api/v1/plugin-instances/{id}/status
```

No `freq_hz`: the manifest fixes the centre. Instance config (all optional, unknown keys refuse
to start):

| Key | Meaning |
|---|---|
| `lat`, `lon` | Receiver position in degrees (both or neither). Passed to readsb (`--lat/--lon`, lets it decode positions from a single message) and shown as the station on the map. It is part of the status document: everybody who may see decoders sees it. |
| `event_interval_s` | Shortest time between two history events of one aircraft, 5 to 86400, default 60. |

### The overlay

- **Map:** Leaflet on OpenStreetMap tiles (attribution in the corner). One symbol per aircraft
  with a position, rotated to its track and coloured by altitude (legend at the bottom left,
  in the chosen unit), the receiver as a circle. Click an aircraft to select it. **Fit map** frames
  everything; the first picture is framed automatically, afterwards the view is yours. Markers are
  plain DOM elements that are created once and then only touched where something changed, trails
  are drawn on one canvas: 200+ aircraft cost a few attribute writes per second and no React
  render per aircraft.
- **Symbols by type:** original silhouettes (no third-party artwork) for light propeller aircraft,
  twin propeller or turboprop, business jet, narrow-body, wide-body, four-engine, helicopter,
  glider or ultralight, balloon or airship, drone, military fast jet, ground vehicle, tower or
  obstacle, and a neutral arrow when nothing is known. The kind comes from the aircraft database
  (ICAO type designator such as `A359`, ICAO type description such as `L2J`/`H1T`, wake category,
  military flag), else from the emitter category the aircraft sends (`A1`..`A7`, `B1`, `B2`,
  `B6`, `C1`..`C3`). Bigger aircraft get bigger symbols. Without an imported database only
  aircraft that send an emitter category get a specific symbol, the rest show the arrow.
- **Colours and contrast:** altitude bands (ground, below 5,000, 15,000, 25,000, 35,000 ft, higher)
  for symbols and trails; the outline is dark on the light map and gets a light halo on the dark
  map.
- **Trails:** the browser keeps each aircraft's positions (one per 2 s at most, up to 30 minutes)
  and draws them coloured by altitude, fading with age. Length: off, 1, 5 (default), 15 or 30
  minutes (Map menu).
- **Labels:** callsign (default), altitude and speed, any combination, from zoom 6 on; labels that
  would overlap are hidden (the selected aircraft keeps its label).
- **Units** (Map menu, kept in this browser's localStorage): *metric* km/h, m, km, m/s;
  *aviation* kt, ft, NM, ft/min; *mixed* km/h, ft, km, ft/min. Applies to table, labels, details,
  legend, range rings and the Range tab; the value in the other unit is the tooltip (hover a cell
  or a symbol). Default is metric.
- **Range rings** (Map menu): rings around the receiver at round steps of the chosen distance unit,
  spaced to the zoom.
- **Filter** (button in the header): altitude window (in the chosen unit), aircraft type groups,
  military only, airborne / on ground. The badge counts active filters, the header says how many
  aircraft are hidden; table and map follow the filter.
- **Emergencies:** squawk 7500 (hijack), 7600 (radio failure) or 7700 (general emergency), or an
  ADS-B emergency / priority state (general emergency, lifeguard, minimum fuel, no radio, unlawful
  interference, downed; lifeguard and minimum fuel are priority states, not emergencies, and are
  named as such), gets a red badge in the header (click selects the aircraft), a red row, a
  pulsing red ring on the map and a highlighted squawk or state banner in the details. Sources other
  than ADS-B (MLAT, TIS-B, Mode S only) are named next to the callsign in the table.
- **Table:** callsign, ICAO, type, altitude, speed, track, distance from the receiver, signal
  (dBFS), seconds since last heard. Click a header to sort (again to reverse), type in the filter to
  match callsign, ICAO address or squawk, switch on "Only with position" to hide aircraft without a
  position. Click a row to select the aircraft: the map pans to it and the details appear above the
  table. Aircraft that are in the table but not on the map have not sent a position yet (a dot next
  to the name).
- **Details panel** (select an aircraft; see "The aircraft panel" below): callsign, registration,
  type, operator, country flag, squawk and what it means, barometric and GNSS altitude, vertical rate
  with an arrow, ground speed, indicated and true airspeed, Mach (when the aircraft sends them), track
  and heading, distance and bearing from the receiver, position and its age, signal, message count,
  charts of the last minutes, "seen by this receiver", photo and route when online details are on,
  **Follow** (keeps the aircraft centred; dragging the map ends it) and link-outs (Planespotters,
  JetPhotos, ADS-B Exchange, FlightAware, Flightradar24: plain links that open the site on click,
  nothing is loaded from them).
- **Fading:** an aircraft keeps full strength for 15 s after the last message, then fades; at
  60 s it is gone from map and table.
- **Dark theme:** the tiles are darkened with a CSS filter in the dark theme.

**Tiles come through a caching proxy.** The browser never talks to the tile server: the map loads
`GET /api/v1/map/tiles/{z}/{x}/{y}.png` from `superhet-api` (same access as the map: everybody who
may see decoders), which fetches from `https://tile.openstreetmap.org` (or the server of
`SUPERHET_MAP_TILE_URL`) with the honest User-Agent `Superhet/<version> (+https://github.com/BxnnyG/superhet)`.
Why: OSM rejects browsers on self-hosted and LAN origins (HTTP 403 "Access blocked", 400 for a
Referer such as `http://127.0.0.1:8073/`), and its
[tile usage policy](https://operations.osmfoundation.org/policies/tiles/) wants one identifiable
client, a cache and at most two connections, not every viewer's browser. The proxy therefore

- validates the address (zoom 0-19, x and y inside the pyramid, `.png` only; anything else is a 400),
- caches tiles on disk for at least seven days (longer if the server's `max-age` says so) and
  serves a stale copy when the tile server cannot be reached,
- shares one upstream fetch between concurrent requests for the same tile,
- runs at most two upstream requests at a time and leaves a tile server alone for 30 s after an
  error (2 min after a 403/429),
- evicts the least recently used tiles when the cache exceeds its cap.

Settings of `superhet-api`: `SUPERHET_MAP_TILE_CACHE_DIR` (default `/data/tiles`, a volume in
`compose.yaml`), `SUPERHET_MAP_TILE_CACHE_MAX_MB` (default 512), `SUPERHET_MAP_TILE_MODE`
(`proxy`, the default, or `direct`). The page CSP needs no extra `img-src` origin in proxy mode.
The tile server sees the address of the Superhet server, not of the viewers; viewers' browsers
only talk to Superhet. Without internet access (and an empty cache) the aircraft are drawn on an
empty background; when the tile server refuses or cannot be reached, the map says so in a banner
instead of leaving a grid of broken tiles. The server does not work around a block: if a tile
server refuses the User-Agent above, use another tile server.

**Direct mode** (`SUPERHET_MAP_TILE_MODE=direct`) restores the old behaviour: the browser fetches
tiles from the tile server itself, the CSP `img-src` names that origin, and the map sets
`referrerpolicy="strict-origin-when-cross-origin"` on its tile images (the tile server then learns
the origin of this Superhet, never a path). Every viewer's IP address reaches the tile server and
OSM may block browsers on LAN origins; use it only for a tile server you run yourself.

**Another tile server.** Set `SUPERHET_MAP_TILE_URL` on `superhet-api` to a `{z}/{x}/{y}` template
(`http(s)` with a fixed host; `{s}` subdomains are not supported), optionally
`SUPERHET_MAP_ATTRIBUTION` (plain text) and `SUPERHET_MAP_ATTRIBUTION_URL`. The proxy fetches
from that server (in direct mode the page CSP `img-src` names its origin). A bad value is logged
and the OpenStreetMap default stays. The browser reads the source from `GET /api/v1/map-config`
(everybody who may see decoders).

### Status document (`GET .../status`, `status`)

```json
{"v":1,"mode":"running","updated_ms":1790000000000,"stale_after_s":60,
 "receiver":{"lat":51.0,"lon":7.0},"messages":4821,"messages_per_s":565.0,
 "total":3,"with_position":2,"truncated":false,"error":null,
 "aircraft":[{"icao":"3c6444","callsign":"DLH123","alt_ft":35000,"speed_kt":451.3,
   "track_deg":123.5,"vrate_fpm":-64,"lat":51.12345,"lon":6.98765,"rssi":-12.3,"squawk":"1000",
   "category":"A3","alt_geom_ft":35525,"ias_kt":281,"tas_kt":468,"mach":0.812,"true_heading_deg":124.8,"source":"adsb_icao",
   "messages":812,"seen_s":0.2,"seen_pos_s":0.4}]}
```

`mode` is `starting` until readsb wrote its first file, then `running`, or `error` when readsb
died (`error` names why). Fields an aircraft has not sent are absent (`on_ground: true` replaces
the altitude on the ground). At most 400 aircraft, emergencies first and then the freshest, within the size limit are
listed (`truncated`). `seen_s`
is the age when the document was written; the browser adds the time since it arrived.

### Events (`plugins/adsb/schema/events.json`)

`adsb.aircraft`: `icao`, `summary` (e.g. `DLH123 35000 ft 451 kt 123°`), optional `callsign`,
`alt_ft`, `on_ground`, `speed_kt`, `track_deg`, `vrate_fpm`, `lat`, `lon`, `rssi`, `squawk`,
`category`, and (when received; added compatibly, older readers ignore them)
`alt_geom_ft`, `geom_rate_fpm`, `ias_kt`, `tas_kt`, `mach`, `true_heading_deg`,
`mag_heading_deg`, `roll_deg`, `track_rate_dps`, `source` (readsb's message source: `adsb_icao`,
`mlat`, `tisb_*`, `mode_s`, ...), `emergency` (absent when none), the selected values
`nav_altitude_mcp_ft`, `nav_altitude_fms_ft`, `nav_heading_deg`, `nav_qnh_hpa`, `nav_modes`,
`wind_dir_deg`, `wind_speed_kt`, `oat_c`, `tat_c` (computed by readsb from speeds and headings,
not sent by the aircraft; labelled as derived in the panel), the quality figures `nic`, `rc_m`,
`nac_p`, `nac_v`, `nic_baro`, `sil`, `sil_type`, `gva`, `sda`, `adsb_version`, and `alert` /
`spi` (present only while set). Events of earlier versions carry `heading_deg` (true heading, else
magnetic) instead of the two headings; it is still read. The status document lists emergencies
first and stops at 224 KiB (`truncated`), so a full sky stays under the protocol's limit.
`adsb.error`: `summary`, `message` when readsb exited.

`adsb.range` (once a minute) is not a history event: the worker diverts it into the range
statistics (below) instead of `decoder_events`. It carries `minute_ms`, `msgs_per_s`, `aircraft`,
`with_position`, `lat`/`lon` (when a receiver position is configured) and `sectors`, a list of
`[sector, band, km, icao]` with the farthest position of that minute per sector and band.

## Aircraft database

Superhet ships no aircraft data. Registration, type and airline need a database; the admin
console has a section **ADS-B data** (Admin, ADS-B data) that shows source and licence before
anything is fetched.

- **Source and licence:** the [Mictronics aircraft database](https://github.com/Mictronics/aircraft-database)
  (`indexedDB.zip`: about 456,000 aircraft, 2,800 types, 6,300 airlines), **ODC-By 1.0** (Open
  Data Commons Attribution License: free to use and share with credit; the ADS-B view shows the
  source and licence link under the table). Other candidates were checked and not used: tar1090-db
  has no licence and mixes in the ADSBexchange database, the OpenSky aircraft database calls itself
  "unlicensed" and out of date, ADSBexchange's file has no verifiable licence (ADR-0026).
- **Download** (admin button): the API fetches `https://raw.githubusercontent.com/Mictronics/aircraft-database/main/indexedDB.zip`
  (about 3.5 MB, size-capped, redirects not followed), keeps it under `SUPERHET_AIRCRAFT_DB_DIR`
  (default `/data/aircraft-db`) and imports it in the background. Press it again to update.
- **Automatic update** (admin, ADS-B data, "Automatic update"; ADR-0035): off, weekly or monthly.
  The Mictronics repository says "File update once per week", so there is no daily option and
  weekly is the shortest interval. **Default: weekly, but only once you have downloaded the
  database yourself;** a fresh install fetches nothing, and a database imported from a file is
  never replaced automatically. Each check is a conditional request (`If-None-Match`,
  `If-Modified-Since` with the `ETag` / `Last-Modified` the last download returned): when the
  source has no newer file the answer is `304` and nothing is imported. The next check is the
  interval plus up to 6 hours of random jitter; a failing source is retried after 1 h, 2 h, 4 h ...
  up to 1 day. A failed check (network, bad archive, database error) leaves the installed database
  and the kept archive untouched; the card shows the last result, the next check and, after
  failures, how many in a row. Runs are in the audit log (`adsb.aircraft_db.auto_update`, actor
  `system`). The schedule lives in the database, so restarts do not repeat or skip a check.
- **Offline:** copy the export (the zip, or a folder holding `aircrafts.json`, `types.json`,
  `operators.json`, `dbversion.json`, `LICENSE`) to the server, set `SUPERHET_AIRCRAFT_DB_FILE` on
  `superhet-api` and press **Import from file** (without the variable, the archive of the last
  download is re-imported). If the files do not carry the ODC-By text the import is labelled
  "unknown licence (supplied by the operator)": the licence of a file you bring is your
  responsibility. Only this export's format is read (tar1090 CSV and others are not).
- **Lookup is local.** The table asks `GET /api/v1/adsb/lookup` (a query on the imported tables,
  `docs/api-plugins.md`); nothing per aircraft goes to a third party, viewers' browsers never
  contact a data source. The airline comes from the callsign's first three letters (`DLH123` ->
  Lufthansa); aircraft without such a callsign show none.
- **In the UI:** table columns type, registration (under the ICAO address), airline (under the
  callsign) and a country flag from the ICAO address block (a fixed table from ICAO Annex 10; flags
  are emoji, Windows shows the two letters of the country code); the map draws a symbol per kind
  (see "Symbols by type" above) from the type designator and ICAO type description, or from the
  emitter category for aircraft the database does not know; the details panel
  adds type, operator, country, a military mark and **photo links** (Planespotters by ICAO
  address, JetPhotos by registration). They are plain links that open in a new tab; the page loads
  no image or script from those sites and does not use their APIs.
- **Without a database** everything still works; the table shows callsign and address and the
  note under it says an admin can import one. About 5 % of aircraft are missing from any
  crowd-sourced database.

## The aircraft panel

Select an aircraft (map or table) and the panel above the table shows, from top to bottom:

- **Header:** callsign, military and emergency badges, **Copy details** (a text summary on the
  clipboard), **Share** (the browser's share sheet, where there is one; on phones), Follow, close.
  The summary holds identity, route (if known), altitude, speed, squawk, the aircraft's position and
  an ADS-B Exchange link. It never holds distance or bearing from the receiver or anything about
  this server, because with the aircraft's position those would reveal where the receiver is.
- **Photo, airline, type, registration, country** (photo and full type name only with online
  details; the airline comes from the callsign via the local database, else from the online source).
- **Route** (online details): origin and destination with airport names, city and country, a
  progress bar along the great circle from the aircraft's position, distance flown and to go and an
  estimated time at the current ground speed. It is **from a public database, looked up by callsign,
  and can be wrong** (diversions, changed routes, reused flight numbers); the panel says so, and when
  the aircraft is far from that route it says the entry is probably for another flight and shows no
  progress.
- **Squawk:** the standing meaning where there is one (7500 hijack, 7600 radio failure and
  7700 general emergency in red; 7000, 1200, 2000, 1000, 7004, 7400, 7777 as ordinary notes).
- **Further data,** each group only when something was received: autopilot and altimeter
  settings; air data (wind and temperatures, marked as derived); attitude (roll, turn rate, GNSS
  vertical rate); source and quality figures. True and magnetic heading are listed apart.
- **Charts:** altitude, ground speed and vertical rate from what this browser has received since
  the aircraft appeared (a sample every 5 s, up to 30 minutes). A chart needs a few updates first.
- **Seen by this receiver:** now, first and last time in the decoder history, entries, days and the
  callsigns it flew under (`GET /api/v1/adsb/history`; only as far back as
  `SUPERHET_EVENT_RETENTION_DAYS`, and only devices you may view).
- **States.** Every part has words for loading, nothing found, unreachable or paused sources and
  errors (with a retry). Without online details, a database or history, the panel shows what the
  receiver itself hears. On a phone the panel is full width and scrolls above the table.

### Online details

Photo, route, airline, full type name and owner come from two public services and are **off by
default**, because each lookup tells that service which aircraft somebody looked at.

| Source | Provides | Sent | Terms we follow |
|---|---|---|---|
| [adsbdb.com](https://www.adsbdb.com) | full type name, owner, route, airline | ICAO address, callsign | No published terms. Its README forbids copying route data into other databases, so answers are kept in memory only (a few hours), never stored; credit shown: route data by David J Taylor and Jim Mason, aircraft data from PlaneBase. Its photo links are not used. |
| [Planespotters.net](https://www.planespotters.net/photo/api) | a photo | ICAO address | [Photo API terms](https://www.planespotters.net/photo/api): photographer credited next to the image, the image links to the photo page, URLs used unchanged, the image fetched by each viewer's browser from the service's image hosts (no proxy, no copy), descriptive agent with a contact URL, API answers kept at most 24 h. |

hexdb.io was checked and left out: it publishes no terms, licence or attribution rules and does not
name where its data and photos come from.

- **Switch on:** Admin, ADS-B data, card **Online details** (master switch and one switch per
  source), or the **Enable online details** button in the panel (admins only; it first lists what
  is sent). Everybody else sees a note that an admin can enable it. Changes are audited.
- **Environment override:** `SUPERHET_ADSB_ONLINE` on `superhet-api`: `off` keeps everything off
  (the console shows it locked), `adsbdb`, `planespotters` or a comma list (`all`) switches exactly
  those on. Unset: the admin's switches decide.
- **What leaves the server:** the ICAO address and callsign of the selected aircraft, the server's
  own address and `Superhet/<version> (+https://github.com/BxnnyG/superhet)` as agent. Never the
  receiver position, accounts or viewers. The browser requests only the photo from Planespotters'
  image hosts (`t.plnspttrs.net`, `cdn.planespotters.net`), without a referrer.
- **CSP:** the page's `img-src` names those two hosts only while the photo source is on; nothing
  else changes. A page that was open when the photo source was enabled must be reloaded once (the
  panel says so when the browser refuses the image).
- **Limits:** fixed hosts, validated address and callsign, no redirects, 8 s timeout, 256 KiB
  cap, two connections and 60 requests a minute per service, a pause of one minute after an error
  and five after a refusal (403/429). Answers are kept in memory (aircraft 24 h, route and photo
  6 h, misses 1 h); a restart forgets them. Nothing works around a block.
- **Offline:** switch it off (the default) and nothing is ever requested.

## Range statistics

Needs the receiver position (`lat`/`lon` in the start dialog). The plugin sees every snapshot and
builds, per minute, the farthest position per **5 degree bearing sector** and **altitude band**
(ground to 5,000 ft, 5-10, 10-20, 20-30, 30-40, above 40,000 ft); positions beyond 1000 km and
non-ICAO addresses (TIS-B relays) are ignored. It sends one `adsb.range` event a minute with those
maxima and the message rate and aircraft counts; the worker stores them in PostgreSQL
(`adsb_range_cells`, `adsb_activity`), so they survive restarts and are kept while nobody watches.

- **Range tab** of the ADS-B overlay: polar plot of the longest reception per direction (all
  altitudes or one band), the farthest reception with direction, altitude and ICAO address, the
  longest reception per altitude band, and message rate and aircraft count (heard / with
  position) over 6 hours, 24 hours, 7 or 30 days (one point per minute, coarser for long spans).
  **Coverage outline on the map** draws the polygon of the per-direction maxima around the
  receiver.
- **Reset** (operators): forgets the maxima, the stored receiver position and the history of that
  device (`DELETE /api/v1/adsb/range?device=`, audited as `adsb.range.reset`). A receiver that
  moved more than 2 km starts new statistics by itself.
- History retention follows `SUPERHET_EVENT_RETENTION_DAYS` (default 30, `0` keeps everything);
  the maxima are kept until reset. Without a receiver position only message rate and counts are
  recorded.
- Range depends on antenna, gain, location and what was in the air: compare receivers by the
  longest reception at one altitude, not by a single record.

## Reception

- Antenna: a 1090 MHz antenna makes the difference (a quarter-wave ground plane of 6.9 cm
  elements, or a collinear, outdoors); the telescopic antenna of a dongle sees only the nearest
  aircraft. A 1090 MHz bandpass filter and an LNA at the antenna help a lot.
- RTL-SDR dongles (the v5 included) tune 1090 MHz and 2.4 MS/s is within their usable bandwidth.
  A gain around 30-40 dB is a good start; the device gain comes from
  the receiver's source settings (the plugin cannot change it).
- Messages per second in the tab and the overlay tell you whether anything arrives: from tens to
  a few hundred per second with a decent antenna in a populated area, zero with the wrong gain
  or antenna.

Law: ADS-B is a public broadcast meant to be received; receiving it is legal in Germany and most
countries. The history keeps aircraft identities and positions of third parties until
`SUPERHET_EVENT_RETENTION_DAYS`; the install dialog says so.

## Development

- Adapter: `crates/superhet-plugin-adapters/src/adsb/` (`aircraft.rs` parses `aircraft.json`,
  `tracker.rs` rations events and builds the status, `mod.rs` runs readsb and the host link).
  Unit tests use the recorded files in `crates/superhet-plugin-adapters/tests/adsb/`;
  `tests/adsb_plugin.rs` runs the real adapter against a fake host and the stand-in `readsb`
  (`tests/adsb/fake-readsb`, needs `python3`).
- Image: the Dockerfile builds readsb (`READSB_COMMIT`); `scripts/check-plugin-image.sh` pipes a
  synthetic Mode S frame (`scripts/gen-adsb-iq.py`, KLM1023 / 4840D6) through it.
- Web: `web/src/adsb/` (`model.ts` parsing, ageing and sorting, `store.ts` polling,
  `AdsbPanel.tsx` the tab, `AdsbView.tsx` the overlay, `AdsbMap.tsx` Leaflet, `info.ts` database
  lookups, `icao.ts` / `icaoRanges.ts` country, airline code, symbols, photo links, `range.ts` /
  `RangePanel.tsx` / `useRange.ts` statistics; admin section `web/src/admin/AircraftDbSection.tsx`).
  Backend: `crates/superhet-api/src/{adsb,aircraft_db}.rs`, `crates/superhet-db/src/adsb.rs`,
  `crates/superhet-worker/src/adsb_range.rs`, adapter `src/adsb/range.rs`; online details `crates/superhet-api/src/online.rs`, web `online.ts`, `useExtras.ts`, `OnlineCards.tsx`, `AircraftDetails.tsx`, `MiniChart.tsx`, `series.ts`, `flightRoute.ts`. Browser scenario:
  `web/e2e/zz-adsb.e2e.ts` (tiles answered locally).
- Manual check on hardware: with a dongle and a 1090 MHz antenna, start ADS-B from the tab and
  expect messages/s within seconds and aircraft within a minute; compare with a flight tracker for
  the same area.
