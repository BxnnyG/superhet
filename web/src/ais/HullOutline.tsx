// The hull of a vessel drawn from its AIS dimensions: a plan view, bow to the right, with the
// antenna (the position reference point) marked. Drawn to scale, so a tug and a container ship
// look different; a hull that is only known as length and beam is dashed (the antenna is assumed
// amidships).

import { hullOutline } from "./info";
import type { HullDims } from "./model";

export function HullOutline({ dims, color }: { dims: HullDims; color: string }) {
  const length = dims.bow + dims.stern;
  const beam = dims.port + dims.starboard;
  // Plan view turned so the bow points right: screen x = towards the bow, screen y = starboard.
  const points = hullOutline(dims).map(([x, y]) => [-y, x] as const);
  const xs = points.map(([x]) => x);
  const ys = points.map(([, y]) => y);
  const minX = Math.min(...xs);
  const maxX = Math.max(...xs);
  const minY = Math.min(...ys);
  const maxY = Math.max(...ys);
  const pad = Math.max(maxX - minX, maxY - minY) * 0.06;
  const label = `Hull to scale: ${Math.round(length)} m long, ${Math.round(beam)} m wide${
    dims.exact ? "" : ", antenna position assumed amidships"
  }`;
  const mark = Math.max(length, beam) * 0.018;
  return (
    <svg
      role="img"
      aria-label={label}
      data-testid="ais-hull"
      viewBox={`${minX - pad} ${minY - pad} ${maxX - minX + 2 * pad} ${maxY - minY + 2 * pad}`}
      preserveAspectRatio="xMidYMid meet"
      className="h-20 w-full"
    >
      <title>{label}</title>
      <polygon
        points={points.map(([x, y]) => `${x},${y}`).join(" ")}
        fill={color}
        fillOpacity={0.25}
        stroke={color}
        strokeWidth={Math.max(length, beam) * 0.012}
        strokeLinejoin="round"
        strokeDasharray={dims.exact ? undefined : `${mark * 3} ${mark * 2}`}
      />
      {/* The antenna: where every reported position is. */}
      <circle cx={0} cy={0} r={mark * 1.6} fill="none" stroke={color} strokeWidth={mark * 0.7} />
      <circle cx={0} cy={0} r={mark * 0.6} fill={color} />
    </svg>
  );
}
