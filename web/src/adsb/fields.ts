// The panel's fields for what readsb reports beyond position and speed: autopilot settings, air
// data and wind, attitude, message source and quality figures. Only received values are listed,
// and a group without any is left out.

import { formatTrack, sourceName, type Aircraft } from "./model";
import { formatAltFt, formatSpeedKt, formatVrateFpm, type UnitSystem } from "./units";

export interface Field {
  name: string;
  value: string;
  /** Tooltip: the value in the other unit, or what a figure means. */
  title?: string;
  /** Emphasised (emergency squawk). */
  alert?: boolean;
}

export interface FieldGroup {
  title: string;
  note?: string;
  fields: Field[];
}

const NAV_MODES: Record<string, string> = {
  autopilot: "Autopilot",
  vnav: "VNAV",
  althold: "Altitude hold",
  approach: "Approach",
  lnav: "LNAV",
  tcas: "TCAS",
};

/** True and magnetic heading apart; a single "Heading" for events that did not say which. */
export function headingFields(a: Aircraft): Field[] {
  if (a.trueHeadingDeg === null && a.magHeadingDeg === null) {
    return [{ name: "Heading", value: formatTrack(a.headingDeg) }];
  }
  return [
    { name: "Heading (true)", value: formatTrack(a.trueHeadingDeg) },
    { name: "Heading (magnetic)", value: formatTrack(a.magHeadingDeg) },
  ];
}

function add(out: Field[], name: string, value: string | null, title?: string) {
  if (value !== null) out.push({ name, value, title: title === "" ? undefined : title });
}

const map = <T>(v: T | null, f: (v: T) => string): string | null => (v === null ? null : f(v));
const signed = (v: number, digits: number): string => `${v > 0 ? "+" : ""}${v.toFixed(digits)}`;

export function extraGroups(a: Aircraft, units: UnitSystem): FieldGroup[] {
  const selected: Field[] = [];
  const altitude = (name: string, ft: number | null) => {
    if (ft === null) return;
    const m = formatAltFt(ft, units);
    add(selected, name, m.text, m.other);
  };
  altitude("Selected altitude (MCP/FCU)", a.navAltMcpFt);
  altitude("Selected altitude (FMS)", a.navAltFmsFt);
  add(selected, "Selected heading", map(a.navHeadingDeg, formatTrack));
  add(
    selected,
    "Altimeter setting (QNH)",
    map(a.navQnhHpa, (v) => `${v.toFixed(1)} hPa`),
  );
  add(
    selected,
    "Autopilot modes",
    a.navModes.length === 0 ? null : a.navModes.map((m) => NAV_MODES[m] ?? m).join(", "),
  );

  const air: Field[] = [];
  if (a.windDirDeg !== null || a.windSpeedKt !== null) {
    const speed = a.windSpeedKt === null ? null : formatSpeedKt(a.windSpeedKt, units);
    add(
      air,
      "Wind (derived)",
      [map(a.windDirDeg, formatTrack), speed?.text].filter(Boolean).join(" at "),
      speed?.other,
    );
  }
  add(
    air,
    "Outside air temp. (derived)",
    map(a.oatC, (v) => `${v} °C`),
  );
  add(
    air,
    "Total air temp. (derived)",
    map(a.tatC, (v) => `${v} °C`),
  );

  const attitude: Field[] = [];
  add(
    attitude,
    "Roll",
    map(a.rollDeg, (v) => `${signed(v, 1)}°${v === 0 ? "" : v < 0 ? " left" : " right"}`),
  );
  add(
    attitude,
    "Turn rate",
    map(a.trackRateDps, (v) => `${signed(v, 2)} °/s`),
  );
  if (a.geomRateFpm !== null) {
    const m = formatVrateFpm(a.geomRateFpm, units);
    add(attitude, "Vertical rate (GNSS)", m.text, m.other);
  }

  const quality: Field[] = [];
  add(
    quality,
    "Source",
    map(a.source, (s) => `${sourceName(s) ?? s} (${s})`),
  );
  add(quality, "ADS-B version", map(a.adsbVersion, String));
  add(quality, "NIC", map(a.nic, String), "Navigation integrity category");
  add(
    quality,
    "Containment radius (Rc)",
    map(a.rcM, (v) => `${v} m`),
  );
  add(quality, "NACp", map(a.nacP, String), "Navigation accuracy: position");
  add(quality, "NACv", map(a.nacV, String), "Navigation accuracy: velocity");
  add(quality, "NIC baro", map(a.nicBaro, String), "Barometric altitude integrity");
  add(
    quality,
    "SIL",
    map(a.sil, (v) => `${v}${a.silType === null ? "" : ` (${a.silType})`}`),
    "Source integrity level",
  );
  add(quality, "GVA", map(a.gva, String), "Geometric vertical accuracy");
  add(quality, "SDA", map(a.sda, String), "System design assurance");
  add(quality, "Alert", a.alert ? "set (squawk changed)" : null);
  add(quality, "Ident (SPI)", a.spi ? "active" : null);

  return [
    { title: "Autopilot and altimeter", fields: selected },
    {
      title: "Air data",
      note: "Wind and temperatures are derived by the decoder from speeds and headings; they are estimates.",
      fields: air,
    },
    { title: "Attitude", fields: attitude },
    { title: "Source and quality", fields: quality },
  ].filter((g) => g.fields.length > 0);
}
