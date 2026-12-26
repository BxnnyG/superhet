// The receiver position for distance and bearing: the one entered in this browser (the same field
// ADS-B uses), else the one ADS-B stored on the server for this device.

import { useEffect, useMemo, useState } from "react";
import { createAdsbApi } from "../adsb/api";
import type { Point } from "../adsb/geo";
import {
  loadReceiverText,
  parseReceiver,
  saveReceiverText,
  type ReceiverText,
} from "../adsb/receiver";

export function useReceiver(device: string) {
  const [text, setText] = useState(loadReceiverText);
  const [stored, setStored] = useState<Point | null>(null);
  const own = useMemo(() => parseReceiver(text).receiver, [text]);
  useEffect(() => {
    if (own !== null) return;
    const abort = new AbortController();
    createAdsbApi()
      .range(device, 1, abort.signal)
      .then((r) => setStored(r.receiver))
      // Without it the view just has no distances; the position can be entered by hand.
      .catch(() => undefined);
    return () => abort.abort();
  }, [device, own]);
  const save = (next: ReceiverText) => {
    saveReceiverText(next);
    setText(next);
  };
  return { receiver: own ?? stored, save };
}
