# AIS ship tracking plugin

`org.superhet.decoder.ais` (`plugins/ais`), decision record ADR-0031. A non-exclusive,
simple-transport decoder around AIS-catcher (GPL-3.0, a separate process) for the Automatic
Identification System of ships on the two marine VHF channels, 161.975 MHz (AIS 1, "channel A")
and 162.025 MHz (AIS 2, "channel B"). It decodes position reports of class A and class B
transponders, the static data of ships (name, callsign, IMO number, type, size, destination, ETA,
draught), shore base stations, aids to navigation (buoys, lights, beacons) and search-and-rescue
aircraft, binary messages (weather and water, inland ship data, persons on board) and safety
related texts, and shows them on the same map the ADS-B and APRS views use.

Alternatives (not used): `rtl_ais` (a plain two-channel decoder, no longer developed),
OpenCPN with an AIS plugin (a chart plotter, not a web receiver), a hardware receiver such as
the dAISy. AIS-catcher is the actively developed SDR decoder and reads IQ from stdin.

## What it does

- **Taps a VFO.** Put a receiver on **162.000 MHz** and set its bandwidth to about 150 kHz: both
  channels are inside (`input.kind = iq`, `cu8`, 192 kS/s). The receiver's own audio is noise; the
  decoder takes the complex baseband.
- **Vessel events.** One `ais.vessel` event per vessel at most every `event_interval_s` (default
  60) while it sends positions, plus one when a vessel is heard first, when it first has a position
  and when its static data arrives or changes. Every event carries everything known about the
  vessel (the adapter merges position reports and static data by MMSI), so the newest event per
  MMSI is the picture and the older ones are the track. The events are in the decoder history like
  every plugin event (`docs/api-decoder-events.md`); the schema is `plugins/ais/schema/events.json`.
  Fields: `mmsi`, `class` (`A`, `B`, `base`, `aton`, `sar`), `name`, `callsign`, `imo`,
  `ship_type` and `ship_type_text` (or `aton_type`, `aton_type_text`), `status`, `status_text`,
  `lat`, `lon`, `sog_kn` and `sog_kmh`, `cog_deg`, `heading_deg`, `altitude_m` (SAR aircraft),
  `destination`, `eta` (UTC, `MM-DD HH:MM`), `draught_m`, `length_m`, `beam_m`, the antenna's
  place in the hull `dim_bow_m`, `dim_stern_m`, `dim_port_m`, `dim_starboard_m` (AIS dimensions A,
  B, C, D), `rot_deg_min` (rate of turn, positive to starboard), `msg_types` (AIS message types
  heard since the decoder started), `messages` (messages decoded), `mothership_mmsi` (auxiliary
  craft, MMSI 98xxxxxxx, instead of dimensions), `accuracy_high`, `raim`, `epfd` (position
  device), `ais_version`, `maneuver` (special manoeuvre), `utc` (base station time),
  `virtual_aton`, `off_position`, `signal_db` and `ppm` (level relative to full scale and
  frequency offset of the last message) and `summary`.
- **Messages.** Types 6, 8, 12 and 14 make `ais.message` events: `safety` with `text` (12, 14;
  `dest_mmsi` when addressed), or `dac`, `fid` with a decoded `app`: meteorological and hydrological
  data (`met`; DAC 1, FI 31 of IMO SN.1/Circ.289 and the older FI 11), inland ship static data
  (`inland`; DAC 200, FI 10) or persons on board (`persons`; DAC 1, FI 16, addressed). Every other
  payload stays visible as `data` (hex) with `data_bits`. A safety text repeats at most once a
  minute, an unchanged or raw payload at most every `event_interval_s`. Weather is kept per
  measuring position: a sender that reports from elsewhere keeps its own place, the site is a
  small ring on the map and the panel names its position. A sender with nothing but reports
  from one position is put there. Inland load status follows the Inland AIS standard (EU
  2019/838: 1 loaded, 2 unloaded), not gpsd's table.
- **Map and list.** In the output dock of the receiver, **List / Map**. The map has one symbol per
  vessel: an arrow in the heading (else the course) for vessels under way, a dot for vessels at
  rest, a diamond for aids to navigation, a square for base stations, a small aircraft for SAR
  aircraft; the colour is the ship type (cargo, tanker, passenger, fishing, sailing, pleasure,
  tug, high-speed, special, other). Each vessel has a track of its last positions, a label with
  its name from zoom level 10 on, and fades after 10 minutes without a report. Vessels not heard
  for 3 hours leave the view. **Map** opens the view full screen like the ADS-B view (the dock is too small for the panel); Escape or the close button folds it into the dock's small map, **Expand** opens it again.
- **Vessel list.** Search by name, MMSI, callsign, IMO number or destination; filter by type
  (cargo, tanker, ...; the counts are in the select) and by **under way** or **moored or
  anchored** (a status of "at anchor" or "moored" counts as moored whatever the speed); sort by
  last heard, name or speed. Every row shows the flag, name, type, destination, speed and age. The
  map draws what the list shows.
- **Alerts, distance.** Distress (navigational status 14, or a SART, MOB or EPIRB
  beacon that sends no status; status 15 is shown as a beacon test) and safety texts of the last half hour are listed above the map. With a receiver position
  (the one of the ADS-B view, or entered here) every row and the panel show distance and bearing,
  and the list can be sorted by distance.
- **Vessel panel.** Pick a vessel in the list or on the map; the panel replaces the list until
  you close it. Everything in it comes from the receiver and from tables in the web bundle, nothing
  is fetched from a third party:
  - *Identity:* name, callsign, IMO, MMSI, the **flag** (the country digits of the MMSI, ITU-R
    M.585; the registry of the transponder, a hint rather than proof), the station kind the MMSI
    structure says (ship, coast station, SAR aircraft, aid to navigation, craft tied to a parent
    ship, AIS-SART, man-overboard device, EPIRB), the ship type and the **cargo class** (hazard
    category X, Y, Z or OS from the second digit of the type).
  - *Hull:* the **dimensions drawn to scale** (bow right) with the antenna marked, the length and
    beam, and the antenna's distance from bow and stern. From zoom 15 the map draws the selected
    vessel's hull to scale at its position and heading. Old events only have length and beam: the
    hull is then dashed and the antenna is assumed amidships.
  - *Voyage:* destination, ETA ("24 Nov 18:30 UTC"), draught, navigational status.
  - *Movement:* speed over ground in **knots or km/h** (switch on the map and in the panel, kept
    in this browser; the other unit is the tooltip), course and heading with the compass point,
    rate of turn in words ("Turning to port at 3°/min"), altitude for SAR aircraft.
  - *Position and track:* coordinates, how old the last position is, the track's length, and the
    **track coloured by speed** on the map (grey under 0.5 kn, then blue, green, yellow, orange,
    red above 20 kn; the legend is in the panel).
  - *Reception:* when it was last heard, the first event this view has loaded, the number of
    events and decoded messages, and the **message types** heard (type 1 position report, type 5
    static data, 18/19/24 class B, 21 aid to navigation ...; the tooltip names each).
  - *Seen before:* from the decoder history: when the receiver first and last heard the vessel,
    on how many days, and under which names (`GET /api/v1/ais/history`, a local query).
  - *Elsewhere:* links to OpenStreetMap, MarineTraffic, VesselFinder (by IMO number when known)
    and MyShipTracking. They are plain links the user opens by choice; Superhet sends nothing there.
  - Other stations are shown for what they are: aids to navigation (type, size, no movement or
    voyage), base stations, SAR aircraft (altitude, speed) and class B craft (no voyage data).
- **No online photos.** Unlike the ADS-B panel this one has no opt-in online source: none of the
  vessel data services has free terms for photos or registry details (the paid APIs forbid
  scraping, Equasis forbids automated queries), and Wikidata/Commons covers only a few thousand
  notable ships. ADR-0039 has the list and why.
- **Map tiles** come through the server's caching tile proxy like the ADS-B map
  (`docs/plugins-adsb.md`, `SUPERHET_MAP_TILE_URL`).

## Using it

Web UI: pick **AIS** in the **Digital** select of the tuning strip (operators and admins); the
receiver is set to 150 kHz bandwidth, squelch off, the plugin starts on it. Tune it to
162.000 MHz first (the select suggests AIS on 161.9 to 162.1 MHz). API: start with
`POST /api/v1/plugin-instances` (`plugin_id`, `device`, `vfo`, `freq_hz`).

| Config key | Default | Effect |
|---|---|---|
| `event_interval_s` | `60` | shortest time between two history events of one vessel (5 to 3600) |

## Limits you will notice

- **Line of sight.** AIS is VHF at about 12.5 W (class A) or 2 W (class B): a good antenna with
  a view of the water matters far more than gain. Typical range with a simple antenna at a window
  is 10 to 30 km; from a roof or a hill 50 km and more.
- **An RTL-SDR with an uncorrected clock** is a few kHz off at 162 MHz. That is fine for AIS (the
  channels are 25 kHz apart and the decoder tracks the offset), but make sure the receiver is
  centred on 162.000 MHz.
- **The map is built from the decoder history**, not from a live status: the newest ~2000 events
  of the instance are loaded into the browser. In a busy harbour that can be the last 10 to 20
  minutes only; raise `event_interval_s` to cover a longer time. The event rate is rationed
  per vessel (ADR-0031), so the history is "who passed where", not every message.
- **Not decoded:** most application payloads of binary messages (timetables, route plans, inland
  water levels and others are shown as hex), acknowledgements (7, 13), type 20 and other channel
  management. Messages with a bad checksum are dropped.
- **Do not use it for navigation.** AIS-catcher's own disclaimer applies, and the position of a
  vessel can be minutes old when it is shown.
- **Bookmarks** save and restore the AIS mode like the other digital modes (migration 0021).

## Privacy and law

AIS is a broadcast for everybody and receiving it is legal in most countries; check the rules where
you live. The decoder history keeps vessel identities and positions until the retention period ends
(`SUPERHET_EVENT_RETENTION_DAYS`), and the map is visible to everybody who may see decoders (guests
if the guest policy allows). The install dialog says so.

## How it is built

`superhet-plugin-adapter ais` starts `AIS-catcher -r cu8 . -s 192000 -o 1` (`.` is AIS-catcher's
name for standard input, `-o 2 -M D` prints NMEA `!AIVDM` sentences followed by
`( MSG: .., signalpower: .., ppm: .. )`). `src/ais/payload.rs`
checks the NMEA checksum, joins multi-sentence messages and decodes the 6-bit payload (ITU-R
M.1371-5: types 1, 2, 3, 4, 5, 6, 8, 9, 11, 12, 14, 18, 19, 21, 24, 27), `src/ais/binary.rs`
the application payloads (layouts as tabulated in gpsd's AIVDM description), `src/ais/tracker.rs` merges by MMSI and
rations the events. The image builds AIS-catcher from a pinned upstream commit (Dockerfile stage
`ais`, tag v0.71) without any SDR library, web viewer, database or TLS; the build stage decodes a
synthetic GMSK frame made by `scripts/gen-ais-iq.py` as a self-test, and
`scripts/check-plugin-image.sh` repeats that on the finished image.

## Tests

- Unit tests: the decoder against gpsd's published sentences (position, safety, weather, inland,
  persons; expected values are gpsd's decoding) and against sentences built field by
  field, multi-sentence reassembly, the tracker's rationing and merging (`cargo test -p
  superhet-plugin-adapters`).
- `tests/datalink_plugins.rs`: the real adapter binary with a stand-in `AIS-catcher`
  (`tests/ais/`): command line, samples reach stdin, events satisfy the manifest's schema.
- `ais_fleet_of_the_vessel_panel` in the same file: a stand-in `AIS-catcher` that sends a fleet
  (`tests/ais-fleet/fleet.py`: a cargo ship under way, a moored tanker, a class B yacht, a buoy, a
  base station, a SAR aircraft) with dimensions, rate of turn and message types.
- Web: `web/src/ais/` (`ais.test.tsx` model and rows, `ais.view.test.tsx` list, filters and panel,
  `info.test.ts` flags, hull, texts, units) and the browser test `web/e2e/zz-ais.e2e.ts` (the
  fleet through the real adapter and history: panel, speed-coloured track, filters, expand, phone
  width; `scripts/e2e.sh`).

## Not verified on air

Everything above is tested with synthetic data. Reception quality on a real antenna, with real
traffic, and the behaviour of AIS-catcher on a long live stream are not yet checked.
