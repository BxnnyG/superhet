import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Card, LoadState, useNow } from "../admin/common";
import { useLoad } from "../admin/useLoad";
import { Select, TextField } from "../ui";
import type { SurveyApi } from "./api";
import { formatMhz, heatColor, rasterise } from "./model";

const COLS = 600;
const HOUR_OPTIONS = [
  { value: "24", label: "Last 24 hours" },
  { value: "72", label: "Last 3 days" },
  { value: "168", label: "Last 7 days" },
];

function parseMhz(text: string): number | null {
  const v = Number.parseFloat(text.replace(",", "."));
  return Number.isFinite(v) && v > 0 ? v * 1e6 : null;
}

/** Frequency x time heat map: one column per slice of the range, one row per hour. */
export function HeatmapCard({
  api,
  device,
  initialFromHz = 430e6,
  initialToHz = 470e6,
}: {
  api: SurveyApi;
  device: string;
  initialFromHz?: number;
  initialToHz?: number;
}) {
  const [from, setFrom] = useState(String(initialFromHz / 1e6));
  const [to, setTo] = useState(String(initialToHz / 1e6));
  const [hours, setHours] = useState("24");
  const now = useNow(60_000);
  const a = parseMhz(from);
  const b = parseMhz(to);
  const range = useMemo(
    () => (a !== null && b !== null && b > a && b - a <= 2_000e6 ? { fromHz: a, toHz: b } : null),
    [a, b],
  );
  const load = useCallback(
    (signal: AbortSignal) =>
      range
        ? api.heatmap(device, range.fromHz, range.toHz, Number(hours), signal)
        : Promise.reject(new Error("Enter a valid range in MHz.")),
    [api, device, range, hours],
  );
  const { data, error, loading, reload } = useLoad(load, 60_000);
  const raster = useMemo(
    () =>
      data && range ? rasterise(data, range.fromHz, range.toHz, Number(hours), now, COLS) : null,
    [data, range, hours, now],
  );
  const canvas = useRef<HTMLCanvasElement>(null);
  const [hover, setHover] = useState<string | null>(null);

  useEffect(() => {
    const el = canvas.current;
    const ctx = el?.getContext("2d");
    if (!el || !ctx || !raster) return;
    const cell = 6;
    el.width = raster.cols;
    el.height = raster.rows * cell;
    ctx.clearRect(0, 0, el.width, el.height);
    for (let r = 0; r < raster.rows; r++) {
      for (let c = 0; c < raster.cols; c++) {
        const v = raster.values[r * raster.cols + c];
        if (v === undefined || Number.isNaN(v)) continue;
        ctx.fillStyle = heatColor(v);
        ctx.fillRect(c, r * cell, 1, cell - 1);
      }
    }
  }, [raster]);

  const onMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!raster || !range) return;
    const box = e.currentTarget.getBoundingClientRect();
    const col = Math.floor(((e.clientX - box.left) / box.width) * raster.cols);
    const row = Math.floor(((e.clientY - box.top) / box.height) * raster.rows);
    const v = raster.values[row * raster.cols + col];
    const hz = range.fromHz + ((col + 0.5) / raster.cols) * (range.toHz - range.fromHz);
    const when = new Date(raster.firstHourMs + row * 3_600_000).toLocaleString();
    setHover(
      `${formatMhz(hz)}, ${when}: ${v === undefined || Number.isNaN(v) ? "not observed" : `${Math.round(v * 100)} % active`}`,
    );
  };

  return (
    <Card
      title="Activity heat map"
      description="Share of the observed time something transmitted, per hour (rows, oldest at the top) and frequency. Dark cells were observed quiet, empty ones not observed."
    >
      <div className="grid gap-3 p-4">
        <div className="grid grid-cols-2 items-end gap-3 sm:grid-cols-3">
          <TextField
            label="From (MHz)"
            inputMode="decimal"
            value={from}
            onChange={(e) => setFrom(e.target.value)}
          />
          <TextField
            label="To (MHz)"
            inputMode="decimal"
            value={to}
            onChange={(e) => setTo(e.target.value)}
          />
          <Select label="Window" options={HOUR_OPTIONS} value={hours} onChange={setHours} />
        </div>
        <LoadState loading={loading && !data} error={error} onRetry={reload} />
        {raster && (
          <>
            <canvas
              ref={canvas}
              role="img"
              aria-label="Frequency by time activity heat map"
              className="w-full rounded-md border border-border bg-surface-0"
              style={{ imageRendering: "pixelated" }}
              onPointerMove={onMove}
              onPointerLeave={() => setHover(null)}
            />
            <div className="flex justify-between text-xs text-fg-muted">
              <span>{range ? formatMhz(range.fromHz) : ""}</span>
              <span aria-live="polite" className="truncate px-2">
                {hover ?? "Hover for details"}
              </span>
              <span>{range ? formatMhz(range.toHz) : ""}</span>
            </div>
            {data && data.cells.length === 0 && (
              <p className="text-sm text-fg-muted">
                Nothing recorded for this range and window yet. Long surveys fill the map; hops that
                were never visited stay empty.
              </p>
            )}
          </>
        )}
      </div>
    </Card>
  );
}
