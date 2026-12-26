import { useSyncExternalStore } from "react";
import { Button } from "../ui";
import { staleStore, type StaleStore } from "./store";

/** "This tab is out of date", for every role. Bottom centre, clear of the menus and toasts. */
export function UpdateNotice({
  store = staleStore,
  reload = () => window.location.reload(),
}: {
  store?: StaleStore;
  reload?: () => void;
}) {
  const notice = useSyncExternalStore(store.subscribe, store.getSnapshot);
  if (notice === null) return null;
  return (
    <div className="pointer-events-none fixed inset-x-3 bottom-24 z-[75] flex justify-center sm:bottom-10">
      <div
        role="status"
        data-testid="update-notice"
        className="pointer-events-auto flex max-w-lg flex-wrap items-center justify-end gap-3 rounded-lg border border-border-strong bg-surface-raised px-4 py-3 text-sm shadow-lg"
      >
        <p className="min-w-0 flex-1 basis-56">
          {notice.reason === "version"
            ? `Superhet was updated to ${notice.version ?? ""}. Reload to use the new interface.`
            : "A part of Superhet could not be loaded, probably because it was updated. Reload to continue."}
        </p>
        <Button size="sm" variant="ghost" onClick={() => store.dismiss()}>
          Dismiss
        </Button>
        <Button size="sm" variant="primary" onClick={reload}>
          Reload
        </Button>
      </div>
    </div>
  );
}
