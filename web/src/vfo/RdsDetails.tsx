import type { ReactNode } from "react";
import { ptyName, type RdsState } from "../audio/rds";
import type { RdsAfList, RdsDetail, RdsOtherNetwork, RdsPin } from "../audio/rdsDetail";
import { broadcastCountry } from "../broadcast/country";
import { Facts } from "../broadcast/Facts";
import { Badge, Button } from "../ui";
import { applicationName, contentName, languageName } from "./rdsNames";

interface Props {
  rds: RdsState;
  /** Frequency of the VFO, to pick its alternative frequency list. */
  freqHz: number;
  deemphasis: string | null;
  /** Retune this VFO; absent when the user may not. */
  onTune?: ((freqHz: number) => void) | undefined;
  /** Why tuning there is not possible (guest range, tuning lock), or null. */
  blocked?: ((freqHz: number) => string | null) | undefined;
}

const mhz = (khz: number): string =>
  khz < 30_000 ? `${khz} kHz` : `${(khz / 1000).toFixed(1)} MHz`;

const pad = (n: number): string => String(n).padStart(2, "0");

const pinLabel = (p: RdsPin): string => `day ${p.day}, ${pad(p.hour)}:${pad(p.minute)}`;

/** The station's clock in its own local time, as last received. */
export function clockLabel(clock: { unixS: number; offsetMin: number }): string {
  const local = new Date((clock.unixS + clock.offsetMin * 60) * 1000).toISOString();
  const off = Math.abs(clock.offsetMin);
  const sign = clock.offsetMin < 0 ? "-" : "+";
  return `${local.slice(0, 10)} ${local.slice(11, 16)} (UTC${sign}${pad(Math.floor(off / 60))}:${pad(off % 60)})`;
}

/** "12 s" or "3 min": how old the last clock group is. */
const ageLabel = (s: number): string => (s < 90 ? `${s} s` : `${Math.round(s / 60)} min`);

/**
 * Everything RDS carries beyond station name and RadioText: the current item, station facts,
 * alternative frequencies and other networks (tunable), reception statistics.
 */
export function RdsDetails({ rds, freqHz, deemphasis, onTune, blocked }: Props) {
  const d = rds.detail;
  const flags = [
    rds.tp === true ? "Traffic programme" : null,
    rds.ta === true ? "Traffic announcement" : null,
    rds.ms === null ? null : rds.ms ? "Music" : "Speech",
    d?.di.stereo === true ? "Stereo" : d?.di.stereo === false ? "Mono" : null,
    d?.di.artificialHead === true ? "Artificial head" : null,
    d?.di.compressed === true ? "Compressed" : null,
    d?.di.dynamicPty === true ? "Dynamic programme type" : null,
  ].filter((f) => f !== null);
  const facts: [string, string | null | undefined][] = [
    ["PI", rds.pi],
    ["Country", broadcastCountry(d?.ecc ?? null, rds.pi)],
    ["ECC", d?.ecc],
    ["Language", d?.language != null ? languageName(d.language) : null],
    ["Programme type", rds.pty !== null ? `${ptyName(rds.pty, deemphasis)} (${rds.pty})` : null],
    ["Type name", d?.ptyn],
    ["Flags", flags.join(", ") || null],
    [
      "Station clock",
      d?.clock ? `${clockLabel(d.clock)}, received ${ageLabel(d.clock.ageS)} ago` : null,
    ],
    ["Programme item", d?.pin ? pinLabel(d.pin) : null],
  ];
  return (
    <div className="flex min-w-0 flex-col gap-3 text-xs" data-testid="rds-details">
      {d?.rtPlus && (
        <Part title={d.rtPlus.running ? "Now on air (RT+)" : "RadioText Plus"}>
          <Facts rows={d.rtPlus.tags.map((t) => [contentName(t.content), t.text])} />
        </Part>
      )}
      <Part title="Station">
        <Facts rows={facts} />
      </Part>
      {d && d.af.length > 0 && (
        <Frequencies lists={d.af} freqHz={freqHz} onTune={onTune} blocked={blocked} />
      )}
      {d && d.eon.length > 0 && (
        <Part title="Other networks (EON)">
          <ul className="flex flex-col gap-2" aria-label="Other networks">
            {d.eon.map((n) => (
              <Network
                key={n.pi}
                network={n}
                freqHz={freqHz}
                deemphasis={deemphasis}
                onTune={onTune}
                blocked={blocked}
              />
            ))}
          </ul>
        </Part>
      )}
      <Reception rds={rds} detail={d} />
    </div>
  );
}

function Part({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="flex min-w-0 flex-col gap-1" aria-label={title}>
      <h4 className="text-[11px] font-semibold tracking-wider text-fg-subtle uppercase">{title}</h4>
      {children}
    </section>
  );
}

function Frequency({
  khz,
  note,
  onTune,
  blocked,
}: {
  khz: number;
  note?: string;
  onTune?: Props["onTune"];
  blocked?: Props["blocked"];
}) {
  // LF / MF alternatives are AM transmitters: listed, but not tunable on this WFM receiver.
  const tunable = onTune !== undefined && khz >= 30_000;
  const reason = tunable ? (blocked?.(khz * 1000) ?? null) : null;
  const text = (
    <>
      <span className="num">{mhz(khz)}</span>
      {note && <span className="text-fg-subtle">{note}</span>}
    </>
  );
  return (
    <li>
      {tunable ? (
        <Button
          size="sm"
          variant="secondary"
          aria-label={`Tune ${mhz(khz)}`}
          title={reason ?? `Tune this receiver to ${mhz(khz)}`}
          disabled={reason !== null}
          onClick={() => onTune(khz * 1000)}
        >
          {text}
        </Button>
      ) : (
        <span className="inline-flex h-8 items-center gap-1.5 rounded-md border border-border px-2.5">
          {text}
        </span>
      )}
    </li>
  );
}

function AfChips({
  list,
  onTune,
  blocked,
}: {
  list: RdsAfList;
  onTune?: Props["onTune"];
  blocked?: Props["blocked"];
}) {
  return (
    <ul className="flex flex-wrap gap-1" aria-label="Alternative frequencies">
      {list.entries.map((e) => (
        <Frequency
          key={e.khz}
          khz={e.khz}
          {...(e.regional ? { note: "regional" } : {})}
          onTune={onTune}
          blocked={blocked}
        />
      ))}
    </ul>
  );
}

const near = (khz: number | null, freqHz: number): boolean =>
  khz !== null && Math.abs(khz * 1000 - freqHz) <= 50_000;

function Frequencies({
  lists,
  freqHz,
  onTune,
  blocked,
}: {
  lists: RdsAfList[];
  freqHz: number;
  onTune?: Props["onTune"];
  blocked?: Props["blocked"];
}) {
  // Method B networks send one list per transmitter: the one of the tuned frequency counts.
  // A method A list belongs to the station as a whole and carries no such label.
  const own = lists.filter((l) => l.methodB && near(l.tunedKhz, freqHz));
  const others = lists.filter((l) => !own.includes(l));
  const labelled = (l: RdsAfList) => (
    <div key={l.tunedKhz} className="flex flex-col gap-1">
      {l.methodB && l.tunedKhz !== null && (
        <p className="text-fg-subtle">For the transmitter on {mhz(l.tunedKhz)}</p>
      )}
      <AfChips list={l} onTune={onTune} blocked={blocked} />
    </div>
  );
  return (
    <Part title="Alternative frequencies">
      {own.length > 0 ? (
        <>
          {own.map((l) => (
            <AfChips key={l.tunedKhz} list={l} onTune={onTune} blocked={blocked} />
          ))}
          {others.length > 0 && (
            <details>
              <summary className="focus-ring cursor-pointer text-fg-subtle">
                Lists of other transmitters ({others.length})
              </summary>
              <div className="mt-1 flex flex-col gap-2">{others.map(labelled)}</div>
            </details>
          )}
        </>
      ) : (
        others.map(labelled)
      )}
    </Part>
  );
}

function Network({
  network: n,
  freqHz,
  deemphasis,
  onTune,
  blocked,
}: {
  network: RdsOtherNetwork;
  freqHz: number;
  deemphasis: string | null;
  onTune?: Props["onTune"];
  blocked?: Props["blocked"];
}) {
  // A mapped pair for the tuned frequency says exactly where to go; otherwise list everything.
  const here = n.mappedKhz.filter(([tuned]) => near(tuned, freqHz));
  const all = here.length > 0 ? here : n.mappedKhz;
  const freqs = [...new Set([...all.map(([, other]) => other), ...n.afKhz])];
  return (
    <li className="flex min-w-0 flex-col gap-1 rounded-md border border-border px-2 py-1.5">
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="font-mono text-sm font-semibold whitespace-pre text-fg">
          {n.ps ?? "········"}
        </span>
        <span className="font-mono text-fg-subtle">PI {n.pi}</span>
        {n.pty !== null && n.pty > 0 && <Badge>{ptyName(n.pty, deemphasis)}</Badge>}
        {n.tp === true && <Badge title="Traffic programme">TP</Badge>}
        {n.ta === true && (
          <Badge tone="warn" title="Traffic announcement in progress">
            TA
          </Badge>
        )}
        {n.pin && <span className="text-fg-subtle">item {pinLabel(n.pin)}</span>}
        {n.linkage !== null && (
          <span className="text-fg-subtle">
            linkage {n.linkage.toString(16).toUpperCase().padStart(4, "0")}
          </span>
        )}
      </div>
      {freqs.length > 0 && (
        <ul className="flex flex-wrap gap-1" aria-label={`Frequencies of ${n.ps?.trim() || n.pi}`}>
          {freqs.map((khz) => (
            <Frequency key={khz} khz={khz} onTune={onTune} blocked={blocked} />
          ))}
        </ul>
      )}
    </li>
  );
}

function Reception({ rds, detail }: { rds: RdsState; detail: RdsDetail | undefined }) {
  const blocks = detail?.blocks;
  const total = blocks ? blocks.good + blocks.bad : 0;
  const share = (n: number): string => `${((100 * n) / total).toFixed(1)} %`;
  const groupTotal = detail?.groups.reduce((sum, g) => sum + g.count, 0) ?? 0;
  return (
    <Part title="Reception">
      <Facts
        rows={[
          ["Block errors", rds.bler === null ? null : `${rds.bler} % (last 10 s)`],
          [
            "Blocks",
            blocks && total > 0
              ? `${total} since tuning, ${share(blocks.bad)} failed, ${share(blocks.corrected)} corrected`
              : null,
          ],
          [
            "Groups",
            groupTotal > 0
              ? (detail?.groups ?? [])
                  .map((g) => `${g.group} ${((100 * g.count) / groupTotal).toFixed(0)} %`)
                  .join(" · ")
              : null,
          ],
          [
            "Applications",
            detail?.oda
              .map((o) => {
                const where = o.group === "0A" ? "" : ` in ${o.group}`;
                return `${applicationName(o.aid)} (${o.aid}${where})`;
              })
              .join(", "),
          ],
        ]}
      />
    </Part>
  );
}
