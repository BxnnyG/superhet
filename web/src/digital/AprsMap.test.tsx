import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { DEFAULT_MAP } from "../map/mapConfig";
import { AprsMap } from "./AprsMap";
import { NO_DEF } from "./aprsText";
import type { AprsStation } from "./aprsStations";

const HOSTILE = "<STYLE>*{DISPLAY:NONE}";

describe("AprsMap", () => {
  it("shows a hostile station id and symbol code as text", () => {
    const station: AprsStation = {
      id: HOSTILE,
      via: null,
      lat: 52,
      lon: 13,
      symbol: "/<",
      comment: null,
      course: null,
      speedKn: null,
      altitudeM: null,
      path: [],
      live: true,
      lastHeardMs: 1000,
      packets: 1,
      track: [],
      status: null,
      grid: null,
      weather: null,
      telemetry: null,
      telemetryDef: NO_DEF,
      messages: [],
      device: null,
      phg: null,
      rangeKm: null,
      ambiguity: null,
      miceStatus: null,
      emergencyMs: null,
      gateway: null,
    };
    const { container } = render(
      <AprsMap
        stations={[station]}
        selected={null}
        onSelect={() => {}}
        fitSignal={0}
        nowMs={1000}
        tiles={DEFAULT_MAP}
      />,
    );
    expect(container.querySelector(".leaflet-tooltip")?.textContent).toBe(HOSTILE);
    expect(container.querySelector("style")).toBeNull();
    expect(container.querySelector(".aprs-badge")?.textContent).toBe("<");
  });
});
