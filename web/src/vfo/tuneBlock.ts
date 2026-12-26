// Whether the viewer can tune the selected receiver to a carrier, with the same rules as every
// other tuning control: VFO ownership, the operator role for moving the centre, and the tuning
// lock. The server enforces all of it.

import {
  NEEDS_OPERATOR,
  canModifyVfo,
  frequencyAllowed,
  notEditableReason,
  type Permissions,
} from "../auth/permissions";
import type { DeviceState } from "../spectrum/api";
import { lockedBy } from "../state/locks";
import type { Vfo } from "../vfo/api";

/** Null when tuning there is possible, else why not. */
export function tuneBlockReason(
  perms: Permissions,
  vfo: Vfo,
  device: DeviceState | null,
  freqHz: number,
): string | null {
  if (!canModifyVfo(perms, vfo)) return notEditableReason(perms);
  if (!frequencyAllowed(perms, freqHz)) return "This frequency is outside the range open to guests";
  // Unknown device state: let the server decide.
  if (device === null) return null;
  const { startHz, endHz } = device.window;
  // Inside the usable window only the receiver moves, not the device.
  if (freqHz >= startHz && freqHz <= endHz) return null;
  if (!perms.canTune) return `${NEEDS_OPERATOR} can move the centre frequency there`;
  if (device.locks.length > 0) return `${lockedBy(device.locks)}: outside the tuned window`;
  return null;
}
