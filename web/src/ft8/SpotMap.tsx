// The stations that sent a locator, on the shared base map. Lazy (digital/Overview.tsx) so
// Leaflet only loads when the map is opened.

import L from "leaflet";
import { useEffect, useRef, useState } from "react";
import type { Point } from "../adsb/geo";
import { MapCanvas, useBaseMap } from "../map/BaseMap";
import { useMapConfig, type MapConfig } from "../map/mapConfig";
import { textNode } from "../map/safeHtml";
import { Button } from "../ui";
import { distanceText, signed } from "./StationView";
import { STATION_STALE_MS, type Station } from "./stations";
import { gridCentre } from "./model";

interface Props {
  stations: readonly Station[];
  receiver: Point | null;
  nowMs: number;
}

export function SpotMap(props: Props) {
  const tiles = useMapConfig();
  return (
    <div className="flex h-[22rem] max-h-full min-h-48 flex-1 flex-col" data-testid="spot-map">
      {tiles !== null && <Canvas {...props} tiles={tiles} />}
    </div>
  );
}

const popup = (s: Station): string =>
  [s.callsign, s.grid, s.band, s.snr === null ? null : `${signed(s.snr)} dB`, distanceText(s)]
    .filter(Boolean)
    .join(" · ");

function Canvas({ stations, receiver, nowMs, tiles }: Props & { tiles: MapConfig }) {
  const { hostRef, mapRef, tileProblem } = useBaseMap(tiles);
  const layerRef = useRef<L.LayerGroup | null>(null);
  const fitted = useRef(false);
  const [fitSignal, setFitSignal] = useState(0);
  const located = stations.flatMap((s) => {
    const at = s.grid === null ? null : gridCentre(s.grid);
    return at === null ? [] : [{ s, at }];
  });

  useEffect(() => {
    const m = mapRef.current;
    if (m === null) return;
    const layer = L.layerGroup().addTo(m);
    layerRef.current = layer;
    return () => {
      layer.remove();
      fitted.current = false;
    };
  }, [mapRef]);

  useEffect(() => {
    const m = mapRef.current;
    const layer = layerRef.current;
    if (m === null || layer === null) return;
    layer.clearLayers();
    for (const { s, at } of located) {
      const opacity = nowMs - s.lastMs > STATION_STALE_MS ? 0.4 : 0.9;
      L.circleMarker(at, {
        radius: 6,
        weight: 2,
        color: s.cq ? "#16a34a" : "#6366f1",
        opacity,
        fillOpacity: opacity * 0.5,
      })
        .bindTooltip(textNode(popup(s)))
        .addTo(layer);
    }
    if (receiver !== null) {
      L.circleMarker([receiver.lat, receiver.lon], {
        radius: 5,
        color: "#dc2626",
        fillOpacity: 1,
      })
        .bindTooltip(textNode("Receiver"))
        .addTo(layer);
    }
    if (!fitted.current && located.length > 0) {
      fit(m, located, receiver);
      fitted.current = true;
    }
  });

  useEffect(() => {
    const m = mapRef.current;
    if (m !== null && fitSignal > 0) fit(m, located, receiver);
    // Only the button fits, not every new picture.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fitSignal]);

  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      <MapCanvas
        hostRef={hostRef}
        tileProblem={tileProblem}
        tiles={tiles}
        label="Heard stations map"
        stillShown="Stations are still shown."
      />
      <div className="absolute top-2 right-2 z-[1000]">
        <Button size="sm" variant="secondary" onClick={() => setFitSignal((n) => n + 1)}>
          Fit
        </Button>
      </div>
      {located.length === 0 && (
        <p
          role="status"
          className="pointer-events-none absolute inset-x-0 bottom-6 z-[1000] mx-auto w-fit rounded-md border border-border bg-surface-1/90 px-3 py-1.5 text-sm text-fg-muted"
        >
          No station with a locator heard yet.
        </p>
      )}
    </div>
  );
}

function fit(m: L.Map, located: readonly { at: [number, number] }[], receiver: Point | null): void {
  const points: L.LatLngTuple[] = located.map((p) => p.at);
  if (receiver !== null) points.push([receiver.lat, receiver.lon]);
  if (points.length > 0) m.fitBounds(L.latLngBounds(points), { padding: [30, 30], maxZoom: 7 });
}
