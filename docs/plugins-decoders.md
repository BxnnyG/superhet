# First-party decoder plugins

Three plugins ship with the image and are installed on first start (`plugins/pocsag`,
`plugins/aprs`, `plugins/rtl433`). Each is a manifest plus a call of the `superhet-plugin-adapter`
binary, which starts the real tool as a child process, lets it read the plugin's `stdin` (the samples
the host feeds, `docs/plugin-contract.md`) and turns what the tool prints into contract events
(JSON Lines). The tools are separate programs with their own licences (`docs/third-party.md`).

| Plugin id | Tool | Input | Events |
|---|---|---|---|
| `org.superhet.decoder.pocsag` | multimon-ng | `discriminator`, `s16le` 22 050 Hz (bind to an NFM VFO, 12.5 kHz) | `pocsag.message`, `flex.message` |
| `org.superhet.decoder.aprs` | direwolf | `discriminator`, `s16le` 22 050 Hz (NFM VFO) | `aprs.packet` |
| `org.superhet.decoder.rtl433` | rtl_433 | `iq`, `cu8` 250 kHz (VFO bandwidth about 250 kHz) | `rtl433.reading` |
| `org.superhet.decoder.adsb` | readsb | exclusive, `iq` `cu8` 2.4 MS/s at 1090 MHz, framed transport, live map | `adsb.aircraft`, `adsb.error` (own page: `docs/plugins-adsb.md`) |
| `org.superhet.decoder.dab` | welle-cli | exclusive, `iq` `cu8` 2.048 MS/s, framed transport, audio out | `dab.ensemble`, `dab.dls`, `dab.play`, `dab.scan`, `dab.error` (own page: `docs/plugins-dab.md`) |
| `org.superhet.decoder.ais` | AIS-catcher | `iq`, `cu8` 192 kHz (VFO at 162.000 MHz, bandwidth about 150 kHz), vessels on a map | `ais.vessel` (own page: `docs/plugins-ais.md`) |
| `org.superhet.decoder.acars` | acarsdec | `iq`, `cu8` 240 kHz (VFO on an ACARS channel, bandwidth about 200 kHz) | `acars.message` (own page: `docs/plugins-acars.md`) |
| `org.superhet.decoder.vdl2` | dumpvdl2 | `iq`, `cu8` 420 kHz (VFO on a VDL2 channel, bandwidth about 300 kHz) | `vdl2.message` (own page: `docs/plugins-acars.md`) |
| `org.superhet.decoder.ft8` | jt9, wsprd (WSJT-X) | `audio`, `s16le` 12 kHz (USB VFO on the dial frequency), UTC time slots cut by the adapter | `ft8.message`, `wspr.spot` (own page: `docs/plugins-ft8.md`) |

All events land in the decoder history (`source` = plugin id, `kind` = event type, `value` = the
`summary` field; `docs/api-decoder-events.md`). Event schemas: `plugins/<name>/schema/events.json`.

## Use

In the web UI: Decoders tab, "Decoders on VFO n" (`docs/plugins-ui.md`). Over the API:

```
# an NFM VFO (id 1) on the paging channel, then
POST /api/v1/plugin-instances  {"plugin_id":"org.superhet.decoder.pocsag","device":"dev0","vfo":1}
```

The VFO's mode must be NFM for the audio plugins: the host passes on what the VFO demodulates, so
a WFM or AM VFO gives the decoder the wrong signal. Squelch is applied before the tap; open it
(or set it low) for data channels, otherwise bursts that start below the squelch threshold are cut.

## POCSAG / FLEX

Config (all optional): `baud` (array of 512 / 1200 / 2400, default all), `flex` (bool, default
true), `invert` (`"auto"` (default), `false` or `true`), `charset` (`US FR DE DK SE SI`, for
umlauts in alphanumeric pages). Unknown keys make the instance fail at start (visible as
`last_error`). Everything runs at once by default: all three baud rates plus FLEX in one
multimon-ng process (several `-a`), and because multimon-ng does not detect the polarity of the
audio (it needs `-i` for inverted audio), `invert: "auto"` starts a second, inverted process on the
same input; the wrong polarity never finds a sync word, so nothing is reported twice. The adapter
copies its stdin to both and ends if one of them dies. `false` / `true` run one process only.

`pocsag.message` data: `baud`, `address` (RIC, `null` for continuation words), `function` (0-3),
`kind` (`alpha`, `numeric`, `skyper`), `message`, `summary`. `flex.message`: `baud`, `levels`,
`cycle`, `frame`, `phase`, `capcode` (+ `capcodes` for group calls), `kind`
(`alpha`, `numeric`, `tone`, `binary`), `message`, `summary`, and when multimon-ng prints them
`fragment` (`complete`, `more`, `last`), `fragment_number` and `message_number` (newer multimon-ng
only). Fragments are shown as received, not reassembled. FLEX is decoded with multimon-ng's
`FLEX_NEXT` (the legacy `FLEX` stamps wall-clock time into its lines and has no fragment
handling). Trailing padding (`<EOT>`, spaces) is stripped.

In the web UI the pager output has an **Addresses** view (default) and the **Log**. Addresses lists
one row per RIC / capcode: page count, last heard, function codes, baud rates and the last message;
a click shows the latest 20 messages, and a filter searches addresses and these messages. A FLEX
group page counts for each capcode. At most 500 addresses are listed (newest first). The view is
only there where the log is (roles that may use plugins).

Privacy and law: pager traffic is private communication in many countries. Receiving or storing
the content of pages not addressed to you can be restricted or forbidden (Germany, for example,
protects the secrecy of telecommunications). The install dialog carries this notice; decoded
messages stay in the decoder history until `SUPERHET_EVENT_RETENTION_DAYS`.

Real-hardware hints (Germany; verify the frequencies and your rights before use): the amateur
radio paging network DAPNET (POCSAG, 1200 baud, around 439.9875 MHz, NFM) is meant to be received
by licensed amateurs; commercial public paging services in Germany have been shut down, so most
other pagers you find are company or hospital systems on private frequencies. There is no public
FLEX service in Germany (FLEX is mostly North American, 929/931 MHz); the FLEX path is therefore
tested with a generated recording only.

The aggregated views (Sensors, Addresses, and the FT8 / FT4 / WSPR Stations and Map) are built in
the browser from the stored history of the decoder on this device (all its instances) plus the live
feed, up to the newest 2000 events; older ones are in the log and its export.

## APRS

No config. The plugin runs direwolf receive-only with `plugins/aprs/direwolf.conf` (audio from
stdin, `AGWPORT 0`, `KISSPORT 0`: no network ports, no transmit). `aprs.packet` data: `source`,
`dest`, `path` (digipeaters, `*` marks the one that repeated it), `info` (raw information field,
non-printable bytes as `<0x1c>`), `summary`, and by `type` (decoded after the APRS 1.0.1
protocol reference; the schema is `plugins/aprs/schema/events.json`):

- `position` (plain and compressed, with or without timestamp), `mic-e`, `object`, `item`: `lat`,
  `lon` (decimal degrees, 5 decimals), `symbol` (table + code), `comment`, optional `course`,
  `speed_kn`, `altitude_m`, `ambiguity` (blanked digits), `phg` (power, antenna height, gain,
  direction, computed range), `range_km`, `telemetry` (base-91 `|...|` in the comment),
  `weather` (only with the weather station symbol, whose course/speed field is the wind);
  objects and items also `name`, `live`; Mic-E also `mice_status`, `device` and the altitude
- `message`: `addressee`, `message`, optional `message_id`, `message_kind` (`ack`, `rej`,
  `bulletin`, `weather alert`), `telemetry_def` (`PARM.`, `UNIT.`, `EQNS.`, `BITS.`)
- `status`: `status`, `report_time` or `grid` and `symbol`
- `weather` (positionless): `weather`, `report_time`
- `telemetry` (`T#`): `telemetry` (`seq`, `analog`, `bits`)
- `nmea` (`RMC`, `GGA` with a fix): `lat`, `lon`, `speed_kn`, `course`, `altitude_m`
- `other`: the raw `info` only

`emergency: true` marks the Mic-E emergency code and the text `!EMERGENCY!`. `device` comes from
the Mic-E type bytes or an unambiguous destination address (aprs-deviceid database, a small
subset); it is left out otherwise. Base-91 telemetry is read only at the end of a comment, and a
pressure outside 500 to 1100 hPa (stations without a sensor send zeros) is left out. A third-party frame (`}SRC>DEST:...`, usually gated from the
internet) is decoded as its inner packet and names the original sender in `third_party`.
Weather values are metric (`temperature_c`, `wind_kmh`, `gust_kmh`, `wind_dir_deg`,
`humidity_pct`, `pressure_hpa`, `rain_*_mm`, `snow_24h_mm`, `luminosity_wm2`); values a station
sends as dots are absent. Not decoded: the `!DAO!` precision extension, frequency objects, queries,
`DFS` and area objects, raw weather-station formats (`$ULTW`, `!!`).

In the web UI, the APRS output of the digital dock has a List / Map switch. The map (the shared
Leaflet map of ADS-B, `web/src/map/`, same tile source and proxy, `docs/plugins-adsb.md`) shows every
station and object that sent a position, built from the stored history plus the live feed: last
position, a track line of up to 60 distinct positions, faded after 30 minutes, dropped after six
hours without a packet. Status, weather, telemetry (scaled with the station's own equations) and
messages join their station; a click shows them with the symbol name, device, PHG or range, and
distance and bearing from the receiver (the position of the ADS-B view, or one entered there).
Stations in an emergency are flagged above the list and on the map.

Real hardware: 144.800 MHz (Europe, NFM, 12.5 kHz) or 144.390 MHz (North America); dense city
areas give several packets per minute. A packet that direwolf cannot repair (CRC) is not reported.

## rtl_433

Config: `protocols` (array of rtl_433 protocol numbers, `rtl_433 -R help`); default is rtl_433's
standard set. Bind to a VFO with a bandwidth of about 250 kHz centred on the sensor band (433.92
MHz; 868.3 MHz is common for European weather stations). The IQ tap is the VFO's channel filtered
baseband, so a narrow VFO misses wideband FSK sensors and OOK edges.

`rtl433.reading` data is rtl_433's JSON object (`model`, `id`, `channel`, `battery_ok`,
`temperature_C`, `humidity`, ... depending on the model) without `time`, plus `summary`. The
adapter runs rtl_433 with `-M level -M protocol`, so events also carry `rssi`, `snr`, `noise` (dB,
relative to full scale of the VFO's samples), `mod`, `protocol` and `freq` or `freq1` / `freq2`
(MHz). The frequencies are computed from the VFO frequency at the time the decoder was started; the
decoder is not told about later retuning, and a restart keeps that frequency, so after moving the VFO
stop the decoder and start it again. They are left out when the host names no frequency. Events stored earlier lack these fields. rtl_433 reads its input in blocks of
256 KiB, so a reading appears up to about 0.5 s after the transmission ended. Expect false
positives on noisy bands; restrict `protocols` for a quiet history.

In the web UI the output has a **Sensors** view (default) and the **Log**. Each sensor (model, id,
channel) is a card with the latest value of every quantity, battery state (a charge level where the sensor reports one; flagged
below 25 %) and last seen; a click
shows a history chart per quantity (up to 200 readings) and how it was received. Sensors that change
their id after a battery change appear as new ones; nothing is merged by guessing. A card fades
after an hour and leaves the dashboard after 7 days; at most 200 sensors are shown.

## Tests and recordings

`crates/superhet-plugin-adapters/tests/golden.rs` runs each SigMF recording in
`crates/superhet-plugin-adapters/tests/recordings/` through the plugin with the real tool and
compares the events with `<name>.expected.jsonl` (ROADMAP P2 criterion 2). The recordings are
synthetic (`scripts/gen-plugin-recordings.py`, fixed seed, invented payloads, CC0): POCSAG
512/1200/2400 baud alpha and numeric, FLEX 1600 (made with multimon-ng's public-domain `gen-ng`;
the script skips it when that tool is absent), four APRS frames (position, message, status,
Mic-E; direwolf's own decode of the Mic-E frame agrees with the adapter) and a Nexus-TH sensor
burst for rtl_433. Each file is below 2 MB.

```
cargo test -p superhet-plugin-adapters                 # parsers + golden (golden skips without the tools)
SUPERHET_REQUIRE_PLUGIN_TOOLS=1 cargo test -p superhet-plugin-adapters --test golden   # CI mode
UPDATE_GOLDEN=1 cargo test -p superhet-plugin-adapters --test golden                   # rewrite expectations
scripts/check-plugin-image.sh superhet:ci              # the same recordings through the built image
```

CI installs `multimon-ng direwolf rtl-433` on the runner for the first and checks the built image
in the `docker` job. Tool versions: Debian bookworm (the image) has multimon-ng 1.2.0, direwolf 1.6
and rtl_433 22.11; the parsers accept the newer FLEX_NEXT layout and direwolf channel tags as well.
