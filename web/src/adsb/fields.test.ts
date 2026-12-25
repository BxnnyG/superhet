import { describe, expect, it } from "vitest";
import { describeEvent } from "../decoders/render";
import { extraGroups, headingFields } from "./fields";
import {
  emergencyBadge,
  emergencyCode,
  emergencyOf,
  emergencyText,
  parseStatus,
  sourceName,
  type Aircraft,
} from "./model";
import { adsbStatusRaw, aircraftRaw } from "./testing";

function aircraft(over: Record<string, unknown>): Aircraft {
  const a = parseStatus(adsbStatusRaw({ aircraft: [aircraftRaw(over)] }))?.aircraft[0];
  if (a === undefined) throw new Error("fixture");
  return a;
}

const values = (a: Aircraft): Record<string, string> =>
  Object.fromEntries(
    extraGroups(a, "aviation").flatMap((g) => g.fields.map((f) => [f.name, f.value])),
  );

const EVERYTHING = {
  source: "mlat",
  emergency: "lifeguard",
  true_heading_deg: 124.8,
  mag_heading_deg: 126.1,
  geom_rate_fpm: -32,
  roll_deg: -3.6,
  track_rate_dps: 0.13,
  nav_qnh_hpa: 1013.2,
  nav_heading_deg: 180,
  nav_altitude_mcp_ft: 36000,
  nav_altitude_fms_ft: 36016,
  nav_modes: ["autopilot", "vnav", "tcas"],
  wind_dir_deg: 270,
  wind_speed_kt: 42,
  oat_c: -54,
  tat_c: -27,
  nic: 8,
  rc_m: 186,
  nac_p: 9,
  nac_v: 2,
  nic_baro: 1,
  sil: 3,
  sil_type: "perhour",
  gva: 2,
  sda: 2,
  adsb_version: 2,
  alert: true,
  spi: true,
};

describe("the further readsb fields", () => {
  it("lists every received value, with derived ones labelled", () => {
    expect(values(aircraft(EVERYTHING))).toEqual({
      "Selected altitude (MCP/FCU)": "36,000 ft",
      "Selected altitude (FMS)": "36,016 ft",
      "Selected heading": "180°",
      "Altimeter setting (QNH)": "1013.2 hPa",
      "Autopilot modes": "Autopilot, VNAV, TCAS",
      "Wind (derived)": "270° at 42 kt",
      "Outside air temp. (derived)": "-54 °C",
      "Total air temp. (derived)": "-27 °C",
      Roll: "-3.6° left",
      "Turn rate": "+0.13 °/s",
      "Vertical rate (GNSS)": "\u221232 ft/min",
      Source: "MLAT (mlat)",
      "ADS-B version": "2",
      NIC: "8",
      "Containment radius (Rc)": "186 m",
      NACp: "9",
      NACv: "2",
      "NIC baro": "1",
      SIL: "3 (perhour)",
      GVA: "2",
      SDA: "2",
      Alert: "set (squawk changed)",
      "Ident (SPI)": "active",
    });
    expect(headingFields(aircraft(EVERYTHING)).map((f) => f.value)).toEqual(["125°", "126°"]);
  });

  it("shows no group for an aircraft that sent none of them", () => {
    const bare = aircraft({});
    expect(extraGroups(bare, "metric")).toEqual([]);
    expect(bare).toMatchObject({ source: null, emergency: null, navModes: [], alert: false });
    expect(headingFields(bare)).toEqual([{ name: "Heading", value: "–" }]);
  });

  it("still reads the single heading of earlier versions", () => {
    expect(headingFields(aircraft({ heading_deg: 90 }))).toEqual([
      { name: "Heading", value: "90°" },
    ]);
    expect(aircraft({ mag_heading_deg: 91 }).headingDeg).toBe(91);
  });

  it("treats an emergency state like an emergency squawk", () => {
    const lifeguard = aircraft({ emergency: "lifeguard" });
    expect(emergencyOf(lifeguard)).toBe("Lifeguard");
    expect(emergencyCode(lifeguard)).toBe("lifeguard");
    const both = aircraft({ emergency: "general", squawk: "7700" });
    expect(emergencyCode(both)).toBe("7700");
    expect(emergencyOf(aircraft({ emergency: "none" }))).toBeNull();
  });

  it("words states for badges and names both sources only when they differ", () => {
    const fuel = { squawk: "1000", emergency: "minfuel" };
    expect(emergencyBadge(fuel)).toBe("Minimum fuel");
    expect(emergencyText(fuel)).toBe("Reported state: Minimum fuel");
    expect(emergencyText({ squawk: "7700", emergency: "general" })).toBe(
      "Squawk 7700: General emergency",
    );
    expect(emergencyText({ squawk: "7600", emergency: "nordo" })).toBe(
      "Squawk 7600: Radio failure",
    );
    expect(emergencyText({ squawk: "7700", emergency: "lifeguard" })).toBe(
      "Squawk 7700: General emergency. Reported state: Lifeguard",
    );
    expect(emergencyText({ squawk: "1000", emergency: null })).toBeNull();
  });

  it("keeps showing the heading of a stored event of an earlier version", () => {
    const view = describeEvent({
      id: 1,
      tsMs: 0,
      device: "dev0",
      vfo: null,
      freqHz: null,
      mode: null,
      kind: "adsb.aircraft",
      source: "org.superhet.decoder.adsb",
      value: "DLH123",
      meta: { data: { icao: "3c6444", heading_deg: 124.8 } },
    });
    expect(view.fields).toContainEqual(
      expect.objectContaining({ label: "heading_deg", value: "124.8" }),
    );
  });

  it("names the message sources", () => {
    expect(["adsb_icao", "tisb_other", "mode_s", "what", null].map(sourceName)).toEqual([
      "ADS-B",
      "TIS-B",
      "Mode S",
      "Other",
      null,
    ]);
  });
});
