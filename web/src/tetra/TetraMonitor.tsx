// The TETRA monitor: the cell in one line, what is heard and why, four timeslot lanes with their
// recent past (direct mode: one lane), and tabs with everything else. It knows nothing about
// where it is placed; its layout follows the width it is given.

import { useEffect, useMemo, useState, useSyncExternalStore, type ReactNode } from "react";
import { usePermissions } from "../auth/context";
import { DEVICE_READ_ONLY, NEEDS_OPERATOR } from "../auth/permissions";
import type { DecoderEvent } from "../decoders/events";
import { DecoderEventStore } from "../decoders/store";
import { describeHttpError } from "../http";
import { Alert, Badge, Button, SegmentedControl, cn } from "../ui";
import { sendTetraControl, type SendControl } from "./control";
import {
  TETRA_CALL_END,
  TETRA_PLUGIN_ID,
  TETRA_SDS,
  TETRA_STATUS,
  cellEncryptionLabel,
  loadLabel,
  routeLabel,
  voiceMessage,
  type TetraStatus,
  type TetraVoiceSelection,
} from "./model";
import {
  followCalls,
  heardText,
  isDirectMode,
  partyName,
  reception,
  sameSelection,
  talkerOf,
  toggleHold,
  unplacedCalls,
} from "./monitor";
import { TetraLanes } from "./TetraLanes";
import {
  CallsTab,
  CellTab,
  GroupsTab,
  MessagesTab,
  NeighboursTab,
  type TetraTuning,
} from "./TetraViews";
import { useRetunePhase } from "./useRetunePhase";
import { useTetraStatus } from "./useTetraStatus";

export type { TetraTuning } from "./TetraViews";

export type TetraTab = "calls" | "neighbours" | "groups" | "cell" | "messages";

/** How long the decoder may take to report a change of the selection. */
export const CONFIRM_MS = 4000;
const CODEC_NOTICE_KEY = "superhet.tetra.codec-notice";
const WINDOW_KEY = "superhet.tetra.window";
export const CODEC_STEPS_URL =
  "https://github.com/BxnnyG/superhet/blob/main/docs/plugins-tetra.md#installing-the-etsi-codec-you-do-this-for-voice";

export interface TetraPollState {
  status: TetraStatus;
  stale: boolean;
  offsetMs?: number;
  asOfMs?: number | null;
  refresh?: () => void;
}

export interface TetraMonitorProps {
  instanceId: string;
  poll: TetraPollState;
  /** The decoder runs and gets input. */
  running: boolean;
  /** Its finished calls, short messages and status values, newest first. */
  events: readonly DecoderEvent[];
  /** Tuning to a neighbour cell; null when there is no receiver to tune. */
  tuning: TetraTuning | null;
  /** Where the receiver is, for viewers who cannot tune; defaults to `tuning.freqHz`. */
  tunedHz?: number | null;
  /** Take the height of the container; the tabs get what the lanes leave. */
  fill?: boolean;
  send?: SendControl;
}

function readStored(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function store(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Private mode: the choice lasts until the page is left.
  }
}

/**
 * The monitor of one running instance that fetches its own status and history: what a panel or a
 * window of its own mounts.
 */
export function TetraMonitorPanel({
  instanceId,
  device,
  running,
  tuning,
  tunedHz,
  fill = true,
  createEvents,
}: {
  instanceId: string;
  device: string;
  running: boolean;
  tuning: TetraTuning | null;
  tunedHz?: number | null;
  fill?: boolean;
  createEvents?: (device: string) => DecoderEventStore;
}) {
  const poll = useTetraStatus(instanceId);
  const history = useMemo(
    () => createEvents?.(device) ?? new DecoderEventStore({ device }),
    [device, createEvents],
  );
  useEffect(() => {
    history.start();
    history.setFilter({ kinds: [], source: TETRA_PLUGIN_ID, q: "" });
    return () => history.stop();
  }, [history]);
  const snap = useSyncExternalStore(history.subscribe, history.getSnapshot);
  const events = snap.events.filter(
    (e) =>
      e.meta.instance === instanceId &&
      (e.kind === TETRA_CALL_END || e.kind === TETRA_SDS || e.kind === TETRA_STATUS),
  );
  return (
    <TetraMonitor
      instanceId={instanceId}
      poll={poll}
      running={running}
      events={events}
      tuning={tuning}
      tunedHz={tunedHz}
      fill={fill}
    />
  );
}

/** The voice selection: what is asked for until the decoder reports it, and whether it did. */
function useSelection(
  instanceId: string,
  reported: TetraVoiceSelection | null,
  send: SendControl,
  refresh: (() => void) | undefined,
) {
  const [pending, setPending] = useState<TetraVoiceSelection | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  if (pending !== null && reported !== null && sameSelection(reported, pending)) setPending(null);
  useEffect(() => {
    if (pending === null) return;
    const timer = setTimeout(() => {
      setPending(null);
      setProblem("The decoder did not take the change over. Shown is what it reports.");
    }, CONFIRM_MS);
    return () => clearTimeout(timer);
  }, [pending]);
  const change = (next: (base: TetraVoiceSelection) => TetraVoiceSelection) => {
    // A second click builds on the first, not on what was reported before it.
    const base = pending ?? reported;
    if (base === null) return;
    const selection = next(base);
    setPending(selection);
    setProblem(null);
    send(instanceId, voiceMessage(selection)).then(
      () => refresh?.(),
      (e: unknown) => {
        setPending(null);
        setProblem(`The change was not accepted: ${describeHttpError(e)}`);
      },
    );
  };
  return { change, pending: pending !== null, problem };
}

export function TetraMonitor({
  instanceId,
  poll,
  running,
  events,
  tuning,
  tunedHz,
  fill = false,
  send = sendTetraControl,
}: TetraMonitorProps) {
  const { status, stale, offsetMs = 0, asOfMs = null, refresh } = poll;
  const perms = usePermissions();
  const [tab, setTab] = useState<TetraTab>("calls");
  const [windowS, setWindowS] = useState<"60" | "120">(() =>
    readStored(WINDOW_KEY) === "120" ? "120" : "60",
  );
  const [noticeSeen, setNoticeSeen] = useState(() => readStored(CODEC_NOTICE_KEY) === "dismissed");
  const retuned = useRetunePhase(tunedHz ?? tuning?.freqHz ?? null, status, offsetMs);
  const codecNotice = !stale && !retuned && !noticeSeen && status.codec.state === "missing";
  const audio = status.audio;
  const reported = audio?.selection ?? null;
  const selection = useSelection(instanceId, reported, send, refresh);
  const direct = isDirectMode(status);
  const frozenMs = stale || !running ? asOfMs : null;
  const noRights = perms.deviceReadOnly
    ? DEVICE_READ_ONLY
    : !perms.canUsePlugins
      ? NEEDS_OPERATOR
      : null;
  const blocked =
    noRights ??
    (stale
      ? "Status unavailable"
      : !running
        ? "The decoder is not running"
        : reported === null
          ? "This decoder does not report a voice selection"
          : null);
  // Direct mode does not need tetra-rx, so what it receives is shown without it.
  const directSeen =
    status.dmoSync || status.presence !== null || status.now.some((c) => c.dmo !== null);
  const toolProblem =
    !stale && !directSeen && (status.tool.state === "missing" || status.tool.state === "failed");
  const unplaced = stale || direct ? [] : unplacedCalls(status);
  const tabProps = { status, stale, offsetMs, frozenMs };
  const count = (label: string, n: number) => (n > 0 ? `${label} ${n}` : label);
  return (
    <div
      data-testid="tetra-monitor"
      className={cn("@container/tetra flex min-w-0 flex-col", fill && "h-full overflow-y-auto")}
    >
      <CellLine status={status} stale={stale} running={running} />
      {toolProblem && (
        <div className="px-3 pt-2">
          <ToolProblem status={status} />
        </div>
      )}
      {!stale && status.codec.state === "failed" && (
        <div className="px-3 pt-2" data-testid="tetra-needs-codec">
          <Alert tone="danger">
            The ETSI codec stopped: {status.codec.detail ?? "restart this decoder."}
          </Alert>
        </div>
      )}
      {!toolProblem && (
        <div className="flex flex-col gap-1.5 px-3 py-2">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
            {codecNotice && (
              <CodecNotice
                onDismiss={() => {
                  store(CODEC_NOTICE_KEY, "dismissed");
                  setNoticeSeen(true);
                }}
              />
            )}
            <p
              role="status"
              hidden={codecNotice}
              data-testid="tetra-heard"
              className="min-w-0 flex-1 basis-56 text-sm text-fg"
            >
              {stale
                ? "Status unavailable: this is the last picture received."
                : retuned
                  ? "Retuned, waiting for the cell."
                  : audio === null
                    ? "Which call is heard is not reported yet."
                    : heardText(status, audio)}
              {selection.pending && <span className="text-fg-muted"> Changing…</span>}
            </p>
            <span className="ml-auto flex items-center gap-2">
              <SegmentedControl<"60" | "120">
                size="sm"
                className="whitespace-nowrap"
                aria-label="Time shown"
                value={windowS}
                onChange={(v) => {
                  setWindowS(v);
                  store(WINDOW_KEY, v);
                }}
                options={[
                  { value: "60", label: "60 s" },
                  { value: "120", label: "120 s" },
                ]}
              />
              <Button
                size="sm"
                variant={reported?.mode === "auto" ? "primary" : "secondary"}
                aria-pressed={reported?.mode === "auto"}
                disabled={blocked !== null}
                title={blocked ?? "Follow the calls: one after the other, preferred groups first"}
                onClick={() => selection.change(followCalls)}
              >
                Auto
              </Button>
            </span>
          </div>
          {noRights !== null && (
            <p className="text-xs text-fg-muted" data-testid="tetra-no-rights">
              You can watch, but not choose what is heard. {noRights}.
            </p>
          )}
          {selection.problem !== null && <Alert tone="warn">{selection.problem}</Alert>}
          <TetraLanes
            status={status}
            direct={direct}
            stale={stale}
            offsetMs={offsetMs}
            frozenMs={frozenMs}
            windowMs={Number(windowS) * 1000}
            selection={reported}
            blocked={blocked}
            onToggle={(slot) => selection.change((s) => toggleHold(s, slot))}
          />
          {unplaced.length > 0 && (
            <p className="text-xs text-fg-muted" data-testid="tetra-unplaced">
              On the air, timeslot not announced:{" "}
              {unplaced
                .map((c) => {
                  const who = c.dst === null ? "a call" : partyName(status, c.dst, c.callType);
                  const talker = talkerOf(c);
                  return talker === null ? who : `${who} (radio ${talker})`;
                })
                .join(", ")}
            </p>
          )}
        </div>
      )}
      <div className="shrink-0 overflow-x-auto border-y border-border px-3 py-1.5">
        <SegmentedControl<TetraTab>
          size="sm"
          aria-label="TETRA view"
          value={tab}
          onChange={setTab}
          className="whitespace-nowrap"
          options={[
            { value: "calls", label: "Calls" },
            { value: "neighbours", label: count("Neighbours", status.neighbours.length) },
            { value: "groups", label: count("Groups", status.ssis.length) },
            { value: "cell", label: "Cell" },
            { value: "messages", label: "Messages" },
          ]}
        />
      </div>
      {/* One height for every tab, so nothing around the monitor moves when it changes. */}
      <div
        role="region"
        aria-label="TETRA details"
        tabIndex={0}
        data-testid={`tetra-view-${tab}`}
        className={cn(
          "focus-ring overflow-auto",
          fill ? "min-h-48 flex-1 basis-0" : "h-56 shrink-0",
        )}
      >
        {stale && (
          <p className="px-3 pt-2 text-xs text-warn">
            Status unavailable: this is the last picture received.
          </p>
        )}
        {tab === "calls" && (
          <CallsTab {...tabProps} events={events} running={running} toolProblem={toolProblem} />
        )}
        {tab === "neighbours" && (
          <NeighboursTab {...tabProps} tuning={tuning} noRights={noRights} />
        )}
        {tab === "groups" && (
          <GroupsTab
            {...tabProps}
            selection={reported}
            blocked={blocked}
            onChange={selection.change}
          />
        )}
        {tab === "cell" && <CellTab {...tabProps} />}
        {tab === "messages" && <MessagesTab events={events} />}
      </div>
    </div>
  );
}

function Item({ label, term, children }: { label: string; term?: string; children: ReactNode }) {
  return (
    <span className="whitespace-nowrap" title={term}>
      <span className="text-fg-subtle">{label}</span>{" "}
      <span className="num text-fg">{children}</span>
    </span>
  );
}

/** Sync, network, area, colour code, load, neighbours, signal: the cell in one line. */
function CellLine({
  status,
  stale,
  running,
}: {
  status: TetraStatus;
  stale: boolean;
  running: boolean;
}) {
  const { cell, signal, presence } = status;
  const state = stale
    ? "Status unavailable"
    : status.dmoSync
      ? "Direct mode in sync"
      : status.sync
        ? "Cell in sync"
        : running
          ? status.tool.state === "unused"
            ? "Listening for direct mode"
            : "Searching for a cell"
          : "Waiting for the decoder";
  const encryption = cell === null ? null : cellEncryptionLabel(cell);
  const load = cell === null ? null : loadLabel(cell.load);
  return (
    <div
      data-testid="tetra-cell-line"
      className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 pt-2 text-xs"
    >
      <Badge tone={!stale && status.sync ? "success" : "neutral"} dot>
        {state}
      </Badge>
      {!stale && presence !== null && (
        <span className="text-fg-muted" data-testid="tetra-presence">
          {routeLabel(presence)}: channel {presence.state}
        </span>
      )}
      {!stale && cell !== null && (
        <span className="contents" data-testid="tetra-cell">
          <Item label="Network" term="Mobile country code / mobile network code (MCC/MNC)">
            {cell.mcc}/{cell.mnc}
          </Item>
          {cell.la !== null && (
            <Item label="Area" term="Location area (LA)">
              {cell.la}
            </Item>
          )}
          <Item label="Colour code" term="Tells cells on one frequency apart (CC)">
            {cell.cc}
          </Item>
          {load !== null && (
            <Item label="Load" term="How busy the cell says it is">
              {load}
            </Item>
          )}
        </span>
      )}
      {!stale && status.neighbours.length > 0 && (
        <Item label="Neighbours" term="Neighbour cells the cell announced">
          {status.neighbours.length}
        </Item>
      )}
      {!stale && status.sync && signal.burstRate !== null && (
        <Item
          label="Signal"
          term={`${signal.burstRate} bursts per second of about 71${status.offsetHz === null ? "" : `, carrier offset ${status.offsetHz} Hz`}`}
        >
          {reception(signal.burstRate)}
        </Item>
      )}
      {!stale && status.dmoSync && signal.levelDbfs !== null && (
        <Item label="Level">{signal.levelDbfs} dBFS</Item>
      )}
      {!stale && encryption !== null && (
        <Badge tone="warn" title="Nothing is decrypted; encrypted calls are flagged only">
          {encryption}
        </Badge>
      )}
    </div>
  );
}

/** Voice needs the user's ETSI codec: one line in the place of "what you hear", until dismissed. */
function CodecNotice({ onDismiss }: { onDismiss: () => void }) {
  return (
    <p
      className="flex min-w-0 flex-1 basis-56 flex-wrap items-center gap-x-2 text-sm text-fg"
      data-testid="tetra-needs-codec"
    >
      <span>Nothing heard: voice needs the ETSI codec, which you install yourself.</span>
      <a
        href={CODEC_STEPS_URL}
        target="_blank"
        rel="noopener noreferrer"
        className="text-accent underline-offset-2 hover:underline"
      >
        Show the steps
      </a>
      <Button size="sm" variant="ghost" aria-label="Dismiss the codec notice" onClick={onDismiss}>
        Dismiss
      </Button>
    </p>
  );
}

/** Shown while tetra-rx is not there (it is part of the image, so this is a broken install). */
function ToolProblem({ status }: { status: TetraStatus }) {
  const { tool } = status;
  if (tool.state === "failed") {
    return (
      <div data-testid="tetra-tool-failed">
        <Alert tone="danger">
          <p className="font-medium">tetra-rx could not be started</p>
          <p className="mt-1 text-xs break-words">{tool.message ?? tool.path}</p>
        </Alert>
      </div>
    );
  }
  return (
    <div data-testid="tetra-needs-tool">
      <Alert tone="warn">
        <p className="font-medium">tetra-rx not found</p>
        <p className="mt-1">
          {tool.message ??
            "tetra-rx (osmo-tetra) is not installed. The Superhet image contains it; outside the image install it yourself."}
        </p>
        <p className="mt-1">
          Put it on the plugin host&apos;s <code>PATH</code> or point{" "}
          <code>SUPERHET_TETRA_RX_PATH</code> at it, then restart this decoder. Details are in{" "}
          <code>docs/plugins-tetra.md</code>.
        </p>
        {tool.searched.length > 0 && (
          <p className="mt-1 text-xs break-words">Looked for: {tool.searched.join("; ")}</p>
        )}
      </Alert>
    </div>
  );
}
