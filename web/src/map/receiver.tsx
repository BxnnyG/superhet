// Where the receiver stands, for distance and bearing in the APRS and AIS views: what the ADS-B
// plugin reports when it runs, else the position this browser remembers from the ADS-B start form
// (adsb/receiver.ts). It can be entered here too; it is kept in the same place.

import { useState, useSyncExternalStore } from "react";
import { bearingDeg, compassName, distanceKm, type Point } from "../adsb/geo";
import { loadReceiverText, parseReceiver, saveReceiverText } from "../adsb/receiver";
import type { AdsbStore } from "../adsb/store";
import { Button, PlainButton } from "../ui";

const noSubscribe = () => () => {};
const noSnapshot = () => null;

export function useReceiverPosition(adsb?: AdsbStore): [Point | null, (position: Point) => void] {
  const snap = useSyncExternalStore(
    adsb?.subscribe ?? noSubscribe,
    adsb?.getSnapshot ?? noSnapshot,
  );
  const [stored, setStored] = useState<Point | null>(
    () => parseReceiver(loadReceiverText()).receiver,
  );
  return [snap?.reply?.status?.receiver ?? stored, setStored];
}

/** "12.3 km NE (45°)" from the receiver; null without a receiver position. */
export function fromReceiver(receiver: Point | null, to: Point): string | null {
  if (receiver === null) return null;
  const km = distanceKm(receiver, to);
  const deg = bearingDeg(receiver, to);
  return `${km < 100 ? km.toFixed(1) : Math.round(km)} km ${compassName(deg)} (${Math.round(deg)}°)`;
}

/** A small "set receiver position" control, shown while none is known. */
export function ReceiverPrompt({
  receiver,
  onSave,
}: {
  receiver: Point | null;
  onSave: (position: Point) => void;
}) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState({ lat: "", lon: "" });
  const [error, setError] = useState<string | null>(null);
  if (receiver !== null) return null;
  if (!open) {
    return (
      <PlainButton
        onClick={() => setOpen(true)}
        className="focus-ring self-start px-3 py-1 text-left text-xs text-accent hover:underline max-phone:min-h-11"
      >
        Set receiver position for distances
      </PlainButton>
    );
  }
  return (
    <form
      aria-label="Receiver position"
      className="flex flex-wrap items-center gap-1.5 px-3 py-1.5 text-xs"
      onSubmit={(e) => {
        e.preventDefault();
        const parsed = parseReceiver(text);
        if (parsed.receiver === null) {
          setError(parsed.error ?? "Enter latitude and longitude.");
          return;
        }
        saveReceiverText(text);
        onSave(parsed.receiver);
      }}
    >
      {(["lat", "lon"] as const).map((key) => (
        <input
          key={key}
          aria-label={key === "lat" ? "Receiver latitude" : "Receiver longitude"}
          placeholder={key === "lat" ? "Latitude" : "Longitude"}
          inputMode="decimal"
          value={text[key]}
          onChange={(e) => setText({ ...text, [key]: e.target.value })}
          className="focus-ring h-7 w-24 rounded-md border border-border bg-surface-0 px-2 max-phone:h-11 max-phone:text-base"
        />
      ))}
      <Button size="sm" type="submit" variant="secondary">
        Save
      </Button>
      {error !== null && (
        <span role="alert" className="text-danger">
          {error}
        </span>
      )}
    </form>
  );
}
