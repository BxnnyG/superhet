import { RecordReplay } from "../recordings/RecordReplay";
import type { ReactNode } from "react";
import { usePermissions } from "../auth/context";
import type { DeviceState } from "../spectrum/api";
import { canModifyVfo, notEditableReason } from "../auth/permissions";
import type { AudioController, AudioSnapshot } from "../audio/controller";
import { DigitalModeControl } from "../digital/DigitalModeControl";
import { claimBadge, claimHint, type ClaimOwner } from "../plugins/claim";
import type { PluginStore } from "../plugins/store";
import { Badge, Button, EmptyState, PauseIcon, TrashIcon, cn } from "../ui";
import type { Vfo, VfoPatch } from "./api";
import type { AutoSquelch } from "./autoSquelch";
import {
  BandwidthSelect,
  CwPitchControl,
  ModeSelect,
  SquelchControl,
  VolumeControl,
} from "./controls";
import { ComfortPanel } from "./ComfortPanel";
import { MODE_LABEL, VFO_PAUSED_FREE_HINT, VFO_PAUSED_HINT, vfoColor } from "./model";
import { RdsPanel } from "./RdsPanel";
import { tuneBlockReason } from "./tuneBlock";
import { SMeter } from "./SMeter";
import { StereoControl } from "./StereoControl";
import { TonesPanel } from "./TonesPanel";

type Update = (id: number, patch: VfoPatch) => void;

interface Props {
  /** The selected VFO; null shows the empty state. */
  vfo: Vfo | null;
  loaded: boolean;
  audio: AudioController;
  audioSnap: AudioSnapshot;
  autoSquelch: AutoSquelch;
  locked: boolean;
  /** The plugin that owns the device while it runs; a paused VFO then says so. */
  claim?: ClaimOwner | null;
  /** Device centre, for the claim's tooltip. */
  centreHz?: number | null;
  /** Also show mode, bandwidth and squelch (phones: the tuning strip only has the frequency). */
  showDemodulator: boolean;
  /** Device sample rate, bounds the custom bandwidth. */
  sampleRateHz?: number | null;
  /** Digital-mode picker (POCSAG, APRS, ISM, ...) in the demodulator block; omitted = no picker. */
  digital?: { device: string; plugins: PluginStore };
  /** Device id; enables the record and instant replay block (accounts only). */
  device?: string;
  /** Window and locks of the device, so that tune buttons know what is not possible. */
  deviceState?: DeviceState | null;
  onUpdate: Update;
  onRemove: (id: number) => void;
}

/** Receiver tab of the inspector: everything about the selected VFO that the strip does not show. */
export function ReceiverPanel({
  vfo,
  loaded,
  audio,
  audioSnap,
  autoSquelch,
  locked,
  claim,
  centreHz,
  showDemodulator,
  sampleRateHz,
  digital,
  device,
  deviceState = null,
  onUpdate,
  onRemove,
}: Props) {
  const perms = usePermissions();
  // Somebody else's receiver: visible and audible, but not editable (the server says 403).
  const readOnly = vfo !== null && !canModifyVfo(perms, vfo);
  if (vfo === null) {
    return (
      <div className="flex flex-col gap-3 p-4">
        <EmptyState title="No receiver yet">
          {loaded ? "Click the spectrum or press N to add a VFO" : "Loading…"}
        </EmptyState>
      </div>
    );
  }
  return (
    <div className="flex flex-col" role="group" aria-label="Selected receiver">
      <Block>
        <div className="flex items-center gap-2">
          <span
            aria-hidden="true"
            className="size-2.5 shrink-0 rounded-full"
            style={{ background: vfoColor(vfo.id) }}
          />
          <span className="text-sm font-medium">VFO {vfo.id}</span>
          <Badge tone="accent">{MODE_LABEL[vfo.mode]}</Badge>
          {readOnly && <Badge title={notEditableReason(perms)}>read-only</Badge>}
          {vfo.status === "paused" &&
            (claim != null ? (
              <Badge tone="warn" title={claimHint(claim, centreHz ?? null, vfo.freqHz)}>
                <PauseIcon size={10} />
                {claimBadge(claim)}
              </Badge>
            ) : (
              <Badge tone="warn" title={locked ? VFO_PAUSED_HINT : VFO_PAUSED_FREE_HINT}>
                <PauseIcon size={10} />
                paused
              </Badge>
            ))}
        </div>
      </Block>
      {showDemodulator && (
        <Block title="Demodulator" readOnly={readOnly}>
          <ModeSelect vfo={vfo} onUpdate={onUpdate} />
          {digital !== undefined && (
            <DigitalModeControl
              vfo={vfo}
              device={digital.device}
              plugins={digital.plugins}
              onUpdate={onUpdate}
              fill
            />
          )}
          <BandwidthSelect
            vfo={vfo}
            onUpdate={onUpdate}
            sampleRateHz={sampleRateHz}
            className="w-full"
          />
          <div className="flex flex-col gap-1">
            <SquelchControl vfo={vfo} audio={audio} autoSquelch={autoSquelch} onUpdate={onUpdate} />
            <SMeter audio={audio} vfoId={vfo.id} compact />
          </div>
        </Block>
      )}
      {vfo.mode === "wfm" && (
        <Block title="Stereo and de-emphasis" readOnly={readOnly}>
          <StereoControl vfo={vfo} audio={audio} onUpdate={onUpdate} />
          <p className="text-xs text-fg-muted">
            De-emphasis <span className="font-mono text-fg">{vfo.deemphasis ?? "default"}</span>
          </p>
        </Block>
      )}
      {vfo.mode === "cw" && (
        <Block title="CW" readOnly={readOnly}>
          <CwPitchControl vfo={vfo} onUpdate={onUpdate} />
        </Block>
      )}
      {vfo.mode !== "wfm" && (
        <Block title="Noise and notch" readOnly={readOnly}>
          <ComfortPanel vfo={vfo} onUpdate={onUpdate} />
        </Block>
      )}
      <Block title="Output">
        <VolumeControl vfo={vfo} audio={audio} audioSnap={audioSnap} />
      </Block>
      {device !== undefined && !perms.isGuest && (
        <Block title="Record and replay">
          <RecordReplay
            key={vfo.id}
            device={device}
            vfoId={vfo.id}
            canRecord={perms.isOperator && !perms.deviceReadOnly}
          />
        </Block>
      )}
      <Decoders
        vfo={vfo}
        audio={audio}
        audioSnap={audioSnap}
        onUpdate={onUpdate}
        readOnly={readOnly}
        blocked={(freqHz) => tuneBlockReason(perms, vfo, deviceState, freqHz)}
      />
      <Block readOnly={readOnly}>
        <Button
          variant="danger"
          icon={<TrashIcon size={14} />}
          className="self-start"
          onClick={() => onRemove(vfo.id)}
        >
          Remove VFO
        </Button>
      </Block>
    </div>
  );
}

/** RDS (WFM) or CTCSS / DTMF (NFM, AM) of the selected VFO; used by the Receiver and Decoders tabs. */
export function Decoders({
  vfo,
  audio,
  audioSnap,
  onUpdate,
  readOnly = false,
  blocked,
}: {
  vfo: Vfo;
  audio: AudioController;
  audioSnap: AudioSnapshot;
  onUpdate: Update;
  /** The VFO belongs to somebody else: the tone switches stay visible but disabled. */
  readOnly?: boolean;
  blocked?: (freqHz: number) => string | null;
}) {
  if (vfo.mode === "wfm") {
    return (
      <Block flush>
        <RdsPanel
          rds={audioSnap.rds[vfo.id]}
          deemphasis={vfo.deemphasis}
          freqHz={vfo.freqHz}
          onTune={readOnly ? undefined : (freqHz) => onUpdate(vfo.id, { freqHz })}
          blocked={blocked}
        />
      </Block>
    );
  }
  if (vfo.mode === "nfm" || vfo.mode === "am") {
    return (
      <Block flush readOnly={readOnly}>
        <TonesPanel vfo={vfo} tones={audioSnap.tones[vfo.id]} audio={audio} onUpdate={onUpdate} />
      </Block>
    );
  }
  return null;
}

function Block({
  title,
  flush,
  readOnly,
  children,
}: {
  title?: string;
  /** No own padding (the content brings its own). */
  flush?: boolean;
  /** Disable every control inside (somebody else's receiver). */
  readOnly?: boolean;
  children: ReactNode;
}) {
  const cls = cn("flex flex-col gap-3 border-b border-border", !flush && "px-4 py-3");
  const body = (
    <>
      {title && (
        <h3 className="text-xs font-semibold tracking-wider text-fg-muted uppercase">{title}</h3>
      )}
      {children}
    </>
  );
  if (readOnly) {
    return (
      <fieldset disabled className={cn(cls, "m-0 min-w-0 border-x-0 border-t-0")}>
        {body}
      </fieldset>
    );
  }
  return <section className={cls}>{body}</section>;
}
