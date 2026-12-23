// Fixtures of the AIS tests: a fixed "now" and `ais.vessel` events as the decoder history serves them.

import { parseEvent, type DecoderEvent } from "../decoders/events";
import { AIS_VESSEL } from "./model";

export const NOW = 1_790_000_000_000;

let nextId = 1;

/** An `ais.vessel` event `agoMs` before `NOW`; `data` overrides the defaults (class A). */
export const report = (agoMs: number, data: Record<string, unknown>): DecoderEvent => {
  const e = parseEvent({
    id: nextId++,
    ts_ms: NOW - agoMs,
    device: "dev0",
    vfo: 1,
    freq_hz: 162_000_000,
    mode: null,
    kind: AIS_VESSEL,
    source: "org.superhet.decoder.ais",
    value: "",
    meta: { instance: "i-1", data: { class: "A", summary: "x", ...data } },
  });
  if (!e) throw new Error("fixture");
  return e;
};

/** A well-described class A ship (the Ever Given, as the decoder would report it). */
export const EVER_GIVEN: Record<string, unknown> = {
  mmsi: 244670316,
  name: "EVER GIVEN",
  callsign: "PH1234",
  imo: 9321483,
  ship_type: 71,
  ship_type_text: "Cargo",
  status_text: "Under way using engine",
  lat: 52.0123,
  lon: 4.1234,
  sog_kn: 12.3,
  cog_deg: 270.4,
  heading_deg: 268,
  rot_deg_min: -3.2,
  destination: "NLRTM",
  eta: "11-24 18:30",
  draught_m: 14.5,
  length_m: 400,
  beam_m: 58,
  dim_bow_m: 300,
  dim_stern_m: 100,
  dim_port_m: 20,
  dim_starboard_m: 38,
  msg_types: [1, 5],
  messages: 17,
};
