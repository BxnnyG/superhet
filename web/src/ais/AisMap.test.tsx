import { render } from "@testing-library/react";
import L from "leaflet";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_MAP } from "../map/mapConfig";
import { AisMap } from "./AisMap";
import { vessels as buildVessels } from "./model";
import { NOW, report } from "./testing";

const HOSTILE = "<STYLE>*{DISPLAY:NONE}";

const draw = (vessels: ReturnType<typeof buildVessels>, selected: number | null = null) => (
  <AisMap
    vessels={vessels}
    selected={selected}
    onSelect={() => {}}
    fitSignal={0}
    nowMs={NOW}
    tiles={DEFAULT_MAP}
  />
);

afterEach(() => vi.restoreAllMocks());

describe("AisMap", () => {
  it("shows a hostile vessel name as text, when bound and when updated", () => {
    const at = { lat: 54, lon: 8 };
    const first = buildVessels([report(2000, { mmsi: 211000001, name: HOSTILE, ...at })], NOW);
    const view = render(draw(first, 211000001));
    const label = () => view.container.querySelector(".leaflet-tooltip");
    expect(label()?.textContent).toBe(HOSTILE);
    expect(view.container.querySelector("style")).toBeNull();
    const next = "<img src=x>";
    view.rerender(
      draw(buildVessels([report(1000, { mmsi: 211000001, name: next, ...at })], NOW), 211000001),
    );
    expect(label()?.textContent).toBe(next);
    expect(label()?.querySelector("img")).toBeNull();
  });

  it("draws and frames across the antimeridian the short way", () => {
    const line = vi.spyOn(L, "polyline");
    const bounds = vi.spyOn(L, "latLngBounds");
    const vessels = buildVessels(
      [
        report(3000, { mmsi: 211000001, lat: 0, lon: 179.9, sog_kn: 10 }),
        report(2000, { mmsi: 211000001, lat: 0, lon: -179.9, sog_kn: 10 }),
        report(1000, { mmsi: 211000002, lat: 1, lon: 179.5 }),
      ],
      NOW,
    );
    render(draw(vessels, 211000001));
    const paths = line.mock.calls.map((c) => c[0] as [number, number][]);
    expect(paths.some((p) => p.length === 2)).toBe(true);
    for (const path of paths) {
      for (let i = 1; i < path.length; i++) {
        expect(Math.abs((path[i]?.[1] ?? 0) - (path[i - 1]?.[1] ?? 0))).toBeLessThan(1);
      }
    }
    const framed = (bounds.mock.calls[0]?.[0] as [number, number][]).map(([, lon]) => lon);
    expect(Math.max(...framed) - Math.min(...framed)).toBeLessThan(1);
  });
});
