// The server's clock for drawing: a few updates a second, none while the tab is hidden, and only
// as often as the data when the user asks for reduced motion.

import { useEffect, useState } from "react";

const reducedMotion = (): boolean =>
  typeof window.matchMedia === "function" &&
  window.matchMedia("(prefers-reduced-motion: reduce)").matches;

/** `frozenMs` stops the clock there (status unavailable, decoder not running). */
export function useServerNow(offsetMs: number, frozenMs: number | null, everyMs = 500): number {
  const [now, setNow] = useState(() => Date.now());
  const live = frozenMs === null;
  useEffect(() => {
    if (!live) return;
    const tick = () => {
      if (!document.hidden) setNow(Date.now());
    };
    const timer = setInterval(tick, reducedMotion() ? Math.max(everyMs, 1000) : everyMs);
    document.addEventListener("visibilitychange", tick);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [live, everyMs]);
  return frozenMs ?? now + offsetMs;
}
