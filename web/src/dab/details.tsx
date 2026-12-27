// What the ensemble and a service carry beyond name and bit rate (docs/plugins-dab.md).

import { broadcastCountry } from "../broadcast/country";
import { Facts } from "../broadcast/Facts";
import type { DabComponent, DabService, DabStatus } from "./model";

/** Peak sample value to dB below full scale. */
export const dbfs = (peak: number): string =>
  // `|| 0`: a full-scale peak rounds to -0.
  peak > 0 ? `${Math.round(20 * Math.log10(peak / 32_768)) || 0} dBFS` : "silent";

/** Mono or stereo as welle's mode text says (its channel count is always 2). */
const soundMode = (mode: string | null): string => {
  const found = /\b(mono|stereo)\b/i.exec(mode ?? "")?.[1];
  return found ? `, ${found.toLowerCase()}` : "";
};

const clockTime = (unixS: number): string => new Date(unixS * 1000).toISOString().slice(11, 16);

function ensembleTime(utc: string, offsetH: number | null): string {
  const base = `${utc.replace("T", " ")} UTC`;
  return offsetH === null ? base : `${base} (local ${offsetH >= 0 ? "+" : ""}${offsetH} h)`;
}

export function EnsembleDetails({ status }: { status: DabStatus }) {
  const e = status.ensemble;
  return (
    <details className="text-xs" data-testid="dab-ensemble-details">
      <summary className="focus-ring cursor-pointer text-fg-muted">Ensemble details</summary>
      <div className="pt-1">
        <Facts
          rows={[
            ["EId", e?.eid],
            ["ECC", e?.ecc],
            ["Country", e ? broadcastCountry(e.ecc, e.eid) : null],
            ["Short label", e?.shortLabel],
            ["Ensemble time", e?.timeUtc ? ensembleTime(e.timeUtc, e.timeOffsetH) : null],
            ["SNR", status.snr !== null ? `${status.snr.toFixed(1)} dB` : null],
            [
              "FIC CRC errors",
              status.ficCrcErrors !== null ? `${status.ficCrcErrors} since tuning` : null,
            ],
            [
              "Frequency correction",
              status.freqCorrectionHz !== null ? `${status.freqCorrectionHz.toFixed(0)} Hz` : null,
            ],
            [
              "Transmitters (TII) heard since tuning",
              status.tii
                .map((t) => {
                  const delay = t.delayKm !== null ? `, delay ${t.delayKm.toFixed(1)} km` : "";
                  return `main ${t.main} sub ${t.sub}${delay}`;
                })
                .join("; "),
            ],
          ]}
        />
      </div>
    </details>
  );
}

function componentLine(c: DabComponent): string {
  return [
    c.primary ? "primary" : "secondary",
    c.type || c.transport,
    c.type ? c.transport : "",
    c.label,
    c.subchannel !== null ? `sub-channel ${c.subchannel}` : "",
    c.scid !== null ? `SCId ${c.scid}` : "",
    c.bitrate !== null ? `${c.bitrate} kbit/s` : "",
    c.protection,
    c.cu !== null ? `${c.cu} CU${c.startCu !== null ? ` from ${c.startCu}` : ""}` : "",
    c.ca ? "scrambled" : "",
  ]
    .filter((x) => x !== "")
    .join(" · ");
}

export function ServiceDetails({ service: s, ecc }: { service: DabService; ecc: string | null }) {
  const errors = s.errors
    ? `frame ${s.errors.frame}, Reed-Solomon ${s.errors.rs}, AAC ${s.errors.aac}`
    : null;
  return (
    <div className="flex flex-col gap-1 text-xs" data-testid="dab-service-details">
      <Facts
        rows={[
          ["SId", s.sid],
          // A data service has a 32 bit id that starts with its own country code.
          [
            "Country",
            s.sid.length === 8
              ? broadcastCountry(s.sid.slice(0, 2), s.sid.slice(2))
              : broadcastCountry(ecc, s.sid),
          ],
          ["Short label", s.shortLabel],
          ["Programme type", s.pty],
          ["Language", s.language],
          ["Protection", s.protection],
          ["Access", s.ca ? "scrambled (conditional access)" : "free"],
          ["Audio format", s.audioMode],
          [
            "Decoded",
            s.sampleRate !== null ? `${s.sampleRate / 1000} kHz${soundMode(s.audioMode)}` : null,
          ],
          ["Peak level", s.level ? `L ${dbfs(s.level[0])}, R ${dbfs(s.level[1])}` : null],
          ["Errors", errors],
          ["X-PAD", s.xpadError ? "length mismatch: text and slides may be lost" : null],
          [
            "Station text",
            s.dls ? `${s.dls}${s.dlsTime !== null ? ` (${clockTime(s.dlsTime)} UTC)` : ""}` : null,
          ],
        ]}
      />
      {s.components.length > 0 && (
        <ul aria-label="Components" className="flex flex-col gap-0.5 text-fg-muted">
          {s.components.map((c, i) => (
            <li key={i}>{componentLine(c)}</li>
          ))}
        </ul>
      )}
    </div>
  );
}
