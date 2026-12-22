import { useState } from "react";
import { Card } from "../admin/common";
import { Button, PlusIcon, Select, TextField, Toggle, TrashIcon } from "../ui";
import { Chip } from "../ui/Chip";
import type { Schedule, ScheduleWindow, SurveyRange, SurveySettings } from "./api";
import { ALL_DAYS, DAY_NAMES, daysText, minutesText, parseMinutes } from "./model";

const SCHEDULES = [
  { value: "continuous", label: "Continuously, whenever the device is free" },
  { value: "nightly", label: "Only at night (time window)" },
  { value: "windows", label: "Weekly time windows" },
  { value: "manual", label: "Only when started by hand" },
];

const MODES = [
  { value: "idle", label: "Only when nobody uses the device" },
  { value: "dedicated", label: "Dedicated device (viewers and decoders do not matter)" },
];

const mhz = (hz: number) => String(hz / 1e6);
const toHz = (text: string) => Math.round(Number.parseFloat(text.replace(",", ".")) * 1e6);

function RangeRows({
  title,
  rows,
  withDwell,
  onChange,
}: {
  title: string;
  rows: SurveyRange[];
  withDwell: boolean;
  onChange: (rows: SurveyRange[]) => void;
}) {
  const set = (i: number, patch: Partial<SurveyRange>) =>
    onChange(rows.map((r, k) => (k === i ? { ...r, ...patch } : r)));
  return (
    <div className="grid gap-2">
      <div className="flex items-center justify-between">
        <h3 className="text-sm font-medium">{title}</h3>
        <Button
          size="sm"
          icon={<PlusIcon size={14} />}
          onClick={() =>
            onChange([...rows, { startHz: 430e6, endHz: 440e6, label: "", watchDwellS: null }])
          }
        >
          Add
        </Button>
      </div>
      {rows.length === 0 && <p className="text-xs text-fg-muted">None.</p>}
      {rows.map((r, i) => (
        <div
          key={i}
          className="grid grid-cols-2 items-end gap-2 rounded-lg border border-border p-2 sm:grid-cols-[1fr_1fr_1.4fr_1fr_auto]"
        >
          <TextField
            label="From (MHz)"
            inputMode="decimal"
            defaultValue={mhz(r.startHz)}
            onBlur={(e) => set(i, { startHz: toHz(e.target.value) })}
          />
          <TextField
            label="To (MHz)"
            inputMode="decimal"
            defaultValue={mhz(r.endHz)}
            onBlur={(e) => set(i, { endHz: toHz(e.target.value) })}
          />
          <TextField
            label="Name"
            value={r.label}
            maxLength={64}
            onChange={(e) => set(i, { label: e.target.value })}
          />
          {withDwell ? (
            <TextField
              label="Long dwell (s)"
              hint="Empty = default"
              inputMode="numeric"
              defaultValue={r.watchDwellS === null ? "" : String(r.watchDwellS)}
              onBlur={(e) => {
                const v = Number.parseInt(e.target.value, 10);
                set(i, { watchDwellS: Number.isFinite(v) ? v : null });
              }}
            />
          ) : (
            <span />
          )}
          <Button
            size="sm"
            variant="ghost"
            aria-label={`Remove range ${i + 1}`}
            icon={<TrashIcon size={14} />}
            onClick={() => onChange(rows.filter((_, k) => k !== i))}
          />
        </div>
      ))}
    </div>
  );
}

function scheduleOf(kind: string, old: Schedule): Schedule {
  if (kind === "nightly") {
    return old.kind === "nightly"
      ? old
      : {
          kind: "nightly",
          startHour: 22,
          endHour: 6,
          utcOffsetMin: -new Date().getTimezoneOffset(),
        };
  }
  if (kind === "windows") {
    return old.kind === "windows"
      ? old
      : {
          kind: "windows",
          windows: [{ days: ALL_DAYS, startMin: 22 * 60, endMin: 6 * 60 }],
          utcOffsetMin: -new Date().getTimezoneOffset(),
        };
  }
  return kind === "manual" ? { kind: "manual" } : { kind: "continuous" };
}

/** Weekly windows: the survey runs while any of them is open (local time of this browser). */
function WindowRows({
  windows,
  onChange,
}: {
  windows: ScheduleWindow[];
  onChange: (rows: ScheduleWindow[]) => void;
}) {
  const set = (i: number, patch: Partial<ScheduleWindow>) =>
    onChange(windows.map((w, k) => (k === i ? { ...w, ...patch } : w)));
  return (
    <div className="grid gap-2 sm:col-span-2">
      <div className="flex items-center justify-between">
        <h3 className="text-sm font-medium">Windows (local time)</h3>
        <Button
          size="sm"
          icon={<PlusIcon size={14} />}
          disabled={windows.length >= 14}
          onClick={() => onChange([...windows, { days: ALL_DAYS, startMin: 0, endMin: 6 * 60 }])}
        >
          Add window
        </Button>
      </div>
      {windows.map((w, i) => (
        <div
          key={i}
          className="grid items-end gap-2 rounded-lg border border-border p-2 sm:grid-cols-[1fr_8rem_8rem_auto]"
        >
          <div className="flex flex-wrap gap-1" role="group" aria-label={`Days of window ${i + 1}`}>
            {DAY_NAMES.map((name, d) => (
              <Chip
                key={name}
                selected={(w.days & (1 << d)) !== 0}
                onClick={() => set(i, { days: w.days ^ (1 << d) })}
                aria-label={name}
              >
                {name}
              </Chip>
            ))}
          </div>
          <TextField
            label="From"
            type="time"
            defaultValue={minutesText(w.startMin)}
            onBlur={(e) => {
              const v = parseMinutes(e.target.value);
              if (v !== null && v < 1440) set(i, { startMin: v });
            }}
          />
          <TextField
            label="Until"
            type="time"
            defaultValue={minutesText(w.endMin === 1440 ? 0 : w.endMin)}
            onBlur={(e) => {
              const v = parseMinutes(e.target.value);
              if (v !== null) set(i, { endMin: v });
            }}
          />
          <Button
            size="sm"
            aria-label={`Remove window ${i + 1}`}
            icon={<TrashIcon size={14} />}
            disabled={windows.length <= 1}
            onClick={() => onChange(windows.filter((_, k) => k !== i))}
          />
          <p className="text-xs text-fg-muted sm:col-span-4">
            {daysText(w.days)}, {minutesText(w.startMin)} to {minutesText(w.endMin)}
            {w.endMin <= w.startMin ? " (runs past midnight into the next day)" : ""}
          </p>
        </div>
      ))}
    </div>
  );
}

/** The editable survey configuration of one device. */
export function SettingsCard({
  settings,
  saving,
  onSave,
}: {
  settings: SurveySettings;
  saving: boolean;
  onSave: (s: SurveySettings) => void;
}) {
  const [draft, setDraft] = useState(settings);
  const [rev, setRev] = useState(0);
  const c = draft.config;
  const patch = (p: Partial<SurveySettings["config"]>) =>
    setDraft({ ...draft, config: { ...c, ...p } });
  const num = (text: string, fallback: number) => {
    const v = Number.parseFloat(text);
    return Number.isFinite(v) ? v : fallback;
  };
  const dirty = JSON.stringify(draft) !== JSON.stringify(settings);
  return (
    <Card
      title="Settings"
      description="What is swept, how long each hop is watched and when the survey may run."
    >
      <div key={rev} className="grid gap-5 p-4">
        <Toggle
          label="Run by schedule"
          checked={draft.enabled}
          onChange={(enabled) => setDraft({ ...draft, enabled })}
        />
        <div className="grid gap-3 sm:grid-cols-2">
          <Select
            label="Schedule"
            options={SCHEDULES}
            value={draft.schedule.kind}
            onChange={(k) => setDraft({ ...draft, schedule: scheduleOf(k, draft.schedule) })}
          />
          <Select
            label="Device sharing"
            options={MODES}
            value={c.mode}
            onChange={(m) => patch({ mode: m === "dedicated" ? "dedicated" : "idle" })}
          />
          {draft.schedule.kind === "windows" && (
            <WindowRows
              windows={draft.schedule.windows}
              onChange={(windows) =>
                draft.schedule.kind === "windows" &&
                setDraft({ ...draft, schedule: { ...draft.schedule, windows } })
              }
            />
          )}
          {draft.schedule.kind === "nightly" && (
            <>
              <TextField
                label="From hour (local)"
                inputMode="numeric"
                defaultValue={String(draft.schedule.startHour)}
                onBlur={(e) =>
                  draft.schedule.kind === "nightly" &&
                  setDraft({
                    ...draft,
                    schedule: { ...draft.schedule, startHour: num(e.target.value, 22) },
                  })
                }
              />
              <TextField
                label="Until hour (local)"
                inputMode="numeric"
                defaultValue={String(draft.schedule.endHour)}
                onBlur={(e) =>
                  draft.schedule.kind === "nightly" &&
                  setDraft({
                    ...draft,
                    schedule: { ...draft.schedule, endHour: num(e.target.value, 6) },
                  })
                }
              />
            </>
          )}
        </div>
        <Toggle
          label="Confirm protocols with short decoder probes"
          checked={c.probes}
          onChange={(probes) => patch({ probes })}
        />
        <p className="-mt-3 text-xs text-fg-muted">
          During long dwells, a signal that looks like POCSAG, APRS, TETRA, AIS or DMR is handed to
          the matching decoder for up to 20 seconds, one at a time. Only the protocol and the number
          of frames are kept, never the content.
        </p>
        <div className="grid gap-3 sm:grid-cols-3">
          <TextField
            label="Discovery dwell (ms per hop)"
            inputMode="numeric"
            defaultValue={String(c.discoveryDwellMs)}
            onBlur={(e) => patch({ discoveryDwellMs: num(e.target.value, c.discoveryDwellMs) })}
          />
          <TextField
            label="Long dwell (s per hop)"
            hint="Default; ranges can override it"
            inputMode="numeric"
            defaultValue={String(c.watchDwellS)}
            onBlur={(e) => patch({ watchDwellS: num(e.target.value, c.watchDwellS) })}
          />
          <TextField
            label="Quiet time before resuming (s)"
            inputMode="numeric"
            defaultValue={String(c.resumeAfterS)}
            onBlur={(e) => patch({ resumeAfterS: num(e.target.value, c.resumeAfterS) })}
          />
          <TextField
            label="Detection threshold (dB over noise)"
            inputMode="decimal"
            defaultValue={String(c.thresholdDb)}
            onBlur={(e) => patch({ thresholdDb: num(e.target.value, c.thresholdDb) })}
          />
          <TextField
            label="Revisit active hops (boost)"
            hint="0 = pure round robin"
            inputMode="decimal"
            defaultValue={String(c.activityBoost)}
            onBlur={(e) => patch({ activityBoost: num(e.target.value, c.activityBoost) })}
          />
        </div>
        <RangeRows
          title="Ranges"
          rows={c.ranges}
          withDwell
          onChange={(ranges) => patch({ ranges })}
        />
        <RangeRows
          title="Exclusions"
          rows={c.exclusions}
          withDwell={false}
          onChange={(exclusions) => patch({ exclusions })}
        />
        <div className="flex justify-end gap-2">
          <Button
            disabled={!dirty || saving}
            onClick={() => {
              setDraft(settings);
              setRev((r) => r + 1);
            }}
          >
            Revert
          </Button>
          <Button variant="primary" disabled={!dirty || saving} onClick={() => onSave(draft)}>
            {saving ? "Saving..." : "Save settings"}
          </Button>
        </div>
      </div>
    </Card>
  );
}
