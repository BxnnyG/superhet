import { useEffect, useState } from "react";
import { usePermissions } from "../auth/context";
import { MoreIcon, PlainButton, StarIcon, cn } from "../ui";
import { BAR_SLOTS, barTabs, loadPins, savePins, togglePin } from "./barTabs";
import { INSPECTOR_LABEL, visibleTabs, type InspectorState, type InspectorTab } from "./inspector";
import { tabIcon } from "./tabIcons";
import { PHONE_QUERY, useMediaQuery } from "./useMediaQuery";

/** Height of the bar including the home indicator inset; the inspector sheet sits on top of it. */
export const BAR_HEIGHT = "calc(3.5rem + env(safe-area-inset-bottom))";

/**
 * Bottom tab bar below 600 px: the pinned tabs plus "More". A pinned tab opens (or closes) the
 * inspector sheet on it; "More" lists every panel in a sheet where each can be pinned to the bar.
 * Icon above a small label; the buttons share the width equally.
 */
export function MobileTabBar({
  inspector,
  hasPanels = false,
}: {
  inspector: InspectorState;
  /** A plugin ships a panel, so the plugins tab is offered. */
  hasPanels?: boolean;
}) {
  const phoneUp = useMediaQuery(PHONE_QUERY);
  const visible = visibleTabs(usePermissions(), hasPanels);
  const [pins, setPins] = useState(loadPins);
  const [moreOpen, setMoreOpen] = useState(false);
  const onBar = barTabs(pins, visible);
  if (phoneUp) return null;

  const showTab = (t: InspectorTab) => {
    setMoreOpen(false);
    inspector.show(t);
  };
  const pin = (t: InspectorTab) => {
    const next = togglePin(pins, t);
    setPins(next);
    savePins(next);
  };
  // An open tab that is not on the bar lights up "More".
  const moreActive = moreOpen || (inspector.open && !onBar.includes(inspector.tab));

  return (
    <>
      <nav
        aria-label="Panels"
        style={{ height: BAR_HEIGHT }}
        className="relative z-50 flex shrink-0 items-stretch border-t border-border bg-surface-1 pb-[env(safe-area-inset-bottom)]"
      >
        {onBar.map((t) => {
          const active = !moreOpen && inspector.open && inspector.tab === t;
          return (
            <PlainButton
              key={t}
              aria-pressed={active}
              aria-controls="inspector"
              onClick={() => {
                setMoreOpen(false);
                if (active) inspector.close();
                else inspector.show(t);
              }}
              className={barButton(active)}
            >
              {tabIcon(t, 20)}
              <span className="max-w-full truncate">{INSPECTOR_LABEL[t]}</span>
            </PlainButton>
          );
        })}
        <PlainButton
          aria-haspopup="dialog"
          aria-expanded={moreOpen}
          onClick={() => {
            if (!moreOpen) inspector.close();
            setMoreOpen(!moreOpen);
          }}
          className={barButton(moreActive)}
        >
          <MoreIcon size={20} />
          <span className="max-w-full truncate">More</span>
        </PlainButton>
      </nav>
      {moreOpen && (
        <MoreSheet
          tabs={visible}
          pins={onBar}
          current={inspector.open ? inspector.tab : null}
          onShow={showTab}
          onPin={pin}
          onClose={() => setMoreOpen(false)}
        />
      )}
    </>
  );
}

function barButton(active: boolean): string {
  return cn(
    "flex min-h-11 min-w-0 flex-1 flex-col items-center justify-center gap-1 px-0.5",
    "text-[0.6875rem] leading-none font-medium transition-colors duration-150",
    active ? "bg-accent-soft text-accent" : "text-fg-muted hover:text-fg",
  );
}

/** Every panel as a row (open it) with a star to pin it to the bar. */
function MoreSheet({
  tabs,
  pins,
  current,
  onShow,
  onPin,
  onClose,
}: {
  tabs: readonly InspectorTab[];
  pins: readonly InspectorTab[];
  current: InspectorTab | null;
  onShow: (t: InspectorTab) => void;
  onPin: (t: InspectorTab) => void;
  onClose: () => void;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <>
      <div aria-hidden="true" onClick={onClose} className="fixed inset-0 z-40 bg-overlay" />
      <div
        role="dialog"
        aria-label="More panels"
        style={{ bottom: BAR_HEIGHT }}
        className="fixed inset-x-0 z-[45] flex max-h-[calc(100dvh-5rem)] flex-col rounded-t-xl border-t border-border bg-surface-1 shadow-pop"
      >
        <div className="flex h-11 shrink-0 items-center justify-between px-4">
          <h2 className="text-sm font-semibold">All panels</h2>
          <span className="text-xs text-fg-subtle">Star up to {BAR_SLOTS} for the bar</span>
        </div>
        <ul className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-2 pb-2">
          {tabs.map((t) => {
            const pinned = pins.includes(t);
            return (
              <li key={t} className="flex items-stretch">
                <PlainButton
                  aria-current={current === t ? "true" : undefined}
                  onClick={() => onShow(t)}
                  className={cn(
                    "flex min-h-12 min-w-0 flex-1 items-center gap-3 rounded-lg px-3 text-left text-sm font-medium",
                    current === t ? "bg-accent-soft text-accent" : "text-fg hover:bg-surface-2",
                  )}
                >
                  <span className="text-fg-muted">{tabIcon(t, 20)}</span>
                  <span className="truncate">{INSPECTOR_LABEL[t]}</span>
                </PlainButton>
                <PlainButton
                  aria-label={
                    pinned
                      ? `Unpin ${INSPECTOR_LABEL[t]} from the bar`
                      : `Pin ${INSPECTOR_LABEL[t]} to the bar`
                  }
                  aria-pressed={pinned}
                  onClick={() => onPin(t)}
                  className={cn(
                    "flex size-12 shrink-0 items-center justify-center rounded-lg",
                    pinned ? "text-accent" : "text-fg-subtle hover:text-fg",
                  )}
                >
                  <StarIcon size={18} fill={pinned ? "currentColor" : "none"} />
                </PlainButton>
              </li>
            );
          })}
        </ul>
      </div>
    </>
  );
}
