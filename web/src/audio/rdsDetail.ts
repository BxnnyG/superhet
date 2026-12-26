// The extended RDS state (`rds_detail`, docs/protocol-audio.md, "RDS state"): alternative
// frequencies, other networks, RadioText Plus, clock and statistics. Every field is optional on
// the wire, parsed defensively.

export interface RdsPin {
  day: number;
  hour: number;
  minute: number;
}

export interface RdsAf {
  khz: number;
  regional: boolean;
}

export interface RdsAfList {
  tunedKhz: number | null;
  methodB: boolean;
  entries: RdsAf[];
}

export interface RdsOtherNetwork {
  pi: string;
  ps: string | null;
  pty: number | null;
  tp: boolean | null;
  ta: boolean | null;
  pin: RdsPin | null;
  linkage: number | null;
  afKhz: number[];
  /** [this network's kHz, the other network's kHz]. */
  mappedKhz: [number, number][];
}

export interface RdsDetail {
  di: {
    stereo: boolean | null;
    artificialHead: boolean | null;
    compressed: boolean | null;
    dynamicPty: boolean | null;
  };
  ecc: string | null;
  language: number | null;
  pin: RdsPin | null;
  ptyn: string | null;
  clock: { unixS: number; offsetMin: number; ageS: number } | null;
  af: RdsAfList[];
  eon: RdsOtherNetwork[];
  rtPlus: { running: boolean; tags: { content: number; text: string }[] } | null;
  oda: { group: string; aid: string }[];
  groups: { group: string; count: number }[];
  blocks: { good: number; bad: number; corrected: number };
}

type Rec = Record<string, unknown>;
const rec = (v: unknown): v is Rec => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const bool = (v: unknown): boolean | null => (typeof v === "boolean" ? v : null);
const recs = (v: unknown): Rec[] => (Array.isArray(v) ? v.filter(rec) : []);
const nums = (v: unknown): number[] =>
  Array.isArray(v) ? v.filter((n): n is number => num(n) !== null) : [];

function parsePin(v: unknown): RdsPin | null {
  if (!rec(v)) return null;
  const [day, hour, minute] = [num(v.day), num(v.hour), num(v.minute)];
  return day === null || hour === null || minute === null ? null : { day, hour, minute };
}

/** Validate a decoded JSON message; null if it is not an extended RDS message. */
export function parseRdsDetail(msg: unknown): { vfo: number; detail: RdsDetail } | null {
  if (!rec(msg) || msg.type !== "rds_detail" || msg.v !== 1) return null;
  const vfo = num(msg.vfo);
  if (vfo === null || !Number.isInteger(vfo) || vfo < 1) return null;
  const di = rec(msg.di) ? msg.di : {};
  const clock = rec(msg.clock) ? msg.clock : {};
  const unixS = num(clock.unix_s);
  const offsetMin = num(clock.offset_min);
  const plus = rec(msg.rt_plus) ? msg.rt_plus : null;
  const blocks = rec(msg.blocks) ? msg.blocks : {};
  return {
    vfo,
    detail: {
      di: {
        stereo: bool(di.stereo),
        artificialHead: bool(di.artificial_head),
        compressed: bool(di.compressed),
        dynamicPty: bool(di.dynamic_pty),
      },
      ecc: str(msg.ecc),
      language: num(msg.language),
      pin: parsePin(msg.pin),
      ptyn: str(msg.ptyn),
      clock:
        unixS === null || offsetMin === null
          ? null
          : { unixS, offsetMin, ageS: num(clock.age_s) ?? 0 },
      af: recs(msg.af).map((l) => ({
        tunedKhz: num(l.tuned_khz),
        methodB: l.method_b === true,
        entries: recs(l.entries).flatMap((e) => {
          const khz = num(e.khz);
          return khz === null ? [] : [{ khz, regional: e.regional === true }];
        }),
      })),
      eon: recs(msg.eon).flatMap((n) => {
        const pi = str(n.pi);
        if (pi === null) return [];
        const mapped = Array.isArray(n.mapped_khz) ? n.mapped_khz.map(nums) : [];
        return [
          {
            pi,
            ps: str(n.ps),
            pty: num(n.pty),
            tp: bool(n.tp),
            ta: bool(n.ta),
            pin: parsePin(n.pin),
            linkage: num(n.linkage),
            afKhz: nums(n.af_khz),
            mappedKhz: mapped.filter((m): m is [number, number] => m.length === 2),
          },
        ];
      }),
      rtPlus: plus
        ? {
            running: plus.running === true,
            tags: recs(plus.tags).flatMap((t) => {
              const content = num(t.content);
              const text = str(t.text);
              return content === null || text === null ? [] : [{ content, text }];
            }),
          }
        : null,
      oda: recs(msg.oda).flatMap((o) => {
        const group = str(o.group);
        const aid = str(o.aid);
        return group === null || aid === null ? [] : [{ group, aid }];
      }),
      groups: recs(msg.groups).flatMap((g) => {
        const group = str(g.group);
        const count = num(g.count);
        return group === null || count === null ? [] : [{ group, count }];
      }),
      blocks: {
        good: num(blocks.good) ?? 0,
        bad: num(blocks.bad) ?? 0,
        corrected: num(blocks.corrected) ?? 0,
      },
    },
  };
}
