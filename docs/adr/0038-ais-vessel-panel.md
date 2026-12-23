# ADR-0038: AIS vessel panel

**Status:** accepted (2026-12-22)

## Context

The AIS map (ADR-0031) showed a symbol, a track and a short list of fields. Users still left for
MarineTraffic or VesselFinder to see what a vessel is: its flag, its size and shape, where it is
going, how it has moved and whether this receiver has heard it before. The ADS-B aircraft panel
(ADR-0033) closed the same gap for aircraft. Most of what a vessel panel shows is already in the
AIS messages or can be derived from the MMSI with tables that fit in the bundle; a photo and the
registry details are what only a third party has.

## Decision

1. **Everything the receiver and the MMSI tell is shown in the app, offline.**
   - *Flag.* The three country digits (MID) of an MMSI name the administration that issued the
     identity (ITU-R M.585). The table (`web/src/ais/mid.ts`, about 300 MIDs) is part of the bundle.
     It is the registry of the transponder, not proof of the flag a ship sails under, and the panel
     says "from the MMSI" in the tooltip. The structure of the MMSI also tells the station kind
     (ship, coast station, SAR aircraft, aid to navigation, craft tied to a parent ship, AIS-SART,
     man-overboard device, EPIRB).
   - *Hull.* The adapter now sends the four reference-point distances (AIS dimensions A to D) as
     `dim_bow_m`, `dim_stern_m`, `dim_port_m`, `dim_starboard_m` next to `length_m` and `beam_m`.
     The panel draws the hull to scale with the antenna marked; the map draws it to scale for the
     selected vessel from zoom 15. Events written before this change only have length and beam: the
     hull is then dashed and the antenna assumed amidships.
   - *Movement.* `rot_deg_min` (rate of turn, message types 1 to 3; the transponder's value is
     mapped back through ITU-R M.1371's formula, the saturated value means "faster than 5 degrees
     per 30 seconds"), `msg_types` (message types heard since the adapter started) and `messages`
     (decoded messages). Cargo class (hazard category X/Y/Z/OS) comes from the second digit of the
     ship type, nothing is stored for it.
   - *Track.* Each track point keeps its speed; the selected vessel's track is drawn in speed
     bands, with a legend in the chosen unit.
   - *Speed unit.* Knots or km/h, kept in `localStorage` like the ADS-B units; the other unit is
     in the tooltip. The decoder history rows keep showing both (they are text).
2. **"Seen before" is a local query.** `GET /api/v1/ais/history?mmsi=` (`crates/superhet-api/src/ais.rs`)
   counts the history events of one MMSI, its first and last time, the days and the names it
   was heard under, for the devices the caller may view. Migration 0025 adds a partial expression
   index on `meta->'data'->>'mmsi'` like migration 0022 does for ADS-B. The panel shows it after a
   short settling time so clicking through the list sends no request per row (the loader is the
   one of the ADS-B panel).
3. **Vessel list with filters.** Search (name, MMSI, callsign, IMO, destination), type group,
   moving / moored (a status of "at anchor" or "moored" counts as moored whatever the speed) and
   a sort order. The map draws exactly what the list shows. The Map button of the dock opens the view full
   screen like the ADS-B view (the dock is too small for the panel; it folds back into a small map); on a phone the panel sits below the map and the rows are touch-sized.
4. **No online photo or registry details.** The ADS-B panel has opt-in online sources because a
   photo API with clear terms exists (Planespotters, ADR-0033). For vessels none fits, checked on
   2026-12-22 against what each publishes:
   - MarineTraffic, VesselFinder, MyShipTracking and FleetMon sell their data through paid APIs and
     forbid scraping and redistribution; there is no free tier for photos or registry data.
   - Equasis (the free registry of ship particulars) allows manual look-ups only; its conditions
     forbid automated queries and copying.
   - ITU's MARS database has no API, and no photos.
   - ShipSpotting.com photos belong to their photographers, with no API.
   - Wikidata (CC0, free API with a user-agent policy) has IMO numbers and Commons photos (each
     with its own licence and credit line), but only for the few thousand notable ships. A typical
     harbour or coastal feed would show nothing for almost every vessel, which does not justify
     the machinery (an admin switch, rate limiting, a CSP exception for the image host,
     attribution). It stays a possible follow-up.
   The panel therefore links MarineTraffic, VesselFinder and MyShipTracking (plain links the user
   opens by choice, `rel="noopener noreferrer"`; nothing is sent from Superhet) next to the
   OpenStreetMap link, and the docs say so.

## Consequences

- The `ais.vessel` event grows by seven optional fields (`dim_*`, `rot_deg_min`, `msg_types`,
  `messages`); the schema allows them, old events stay valid and old rows keep working in the
  panel with what they have.
- One more partial index on `decoder_events` (small: AIS events only).
- The MID table is data in the bundle: a new MID needs a code change (ITU assigns a few per year).
- The tracker links go to sites that may change their URL schemes; they are links, not
  integrations, and a dead one is a documentation fix.
- Not verified on air: the panel is tested with synthetic and stand-in data (a stand-in
  AIS-catcher through the real adapter, host and history in the browser test).
