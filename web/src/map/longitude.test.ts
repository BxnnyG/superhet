import { describe, expect, it } from "vitest";
import { centreLon, nearLon, unwrapTrack } from "./longitude";

describe("longitudes around the antimeridian", () => {
  it("moves a longitude next to a reference", () => {
    expect(nearLon(-179, 179)).toBe(181);
    expect(nearLon(179, -179)).toBe(-181);
    expect(nearLon(8, 10)).toBe(8);
  });

  it("finds the middle of the shortest arc", () => {
    expect(nearLon(centreLon([179, -179, 178]), 180)).toBeCloseTo(179.5);
    expect(centreLon([8, 10])).toBe(9);
    expect(centreLon([])).toBe(0);
  });

  it("keeps a track continuous, ending next to the anchor", () => {
    const track = [179.5, 179.9, -179.8].map((lon) => ({ lat: 0, lon }));
    const lons = unwrapTrack(track, -179.8).map(([, lon]) => lon);
    expect(lons[2]).toBeCloseTo(-179.8);
    expect(lons[1]).toBeCloseTo(-180.1);
    expect(lons[0]).toBeCloseTo(-180.5);
  });
});
