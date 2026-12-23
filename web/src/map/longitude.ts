// Longitudes around the antimeridian. Leaflet draws 179 and -179 a whole world apart, so what
// belongs together is shifted by full turns until it is.

/** `lon` moved by full turns to within 180 degrees of `ref`. */
export function nearLon(lon: number, ref: number): number {
  return lon + 360 * Math.round((ref - lon) / 360);
}

/** The middle of the shortest arc that holds all of `lons` (0 when there are none). */
export function centreLon(lons: readonly number[]): number {
  const sorted = [...lons].sort((a, b) => a - b);
  const first = sorted[0];
  const last = sorted[sorted.length - 1];
  if (first === undefined || last === undefined) return 0;
  // The largest gap between neighbours is the part of the circle left out.
  let gap = first + 360 - last;
  let start = first;
  for (let i = 1; i < sorted.length; i++) {
    const a = sorted[i - 1] ?? first;
    const b = sorted[i] ?? first;
    if (b - a > gap) {
      gap = b - a;
      start = b;
    }
  }
  return start + (360 - gap) / 2;
}

/** A track as continuous coordinates, its newest (last) point next to `anchorLon`. */
export function unwrapTrack(
  points: readonly { lat: number; lon: number }[],
  anchorLon: number,
): [number, number][] {
  const out: [number, number][] = [];
  let ref = anchorLon;
  for (let i = points.length - 1; i >= 0; i--) {
    const p = points[i];
    if (p === undefined) continue;
    ref = nearLon(p.lon, ref);
    out.push([p.lat, ref]);
  }
  return out.reverse();
}
