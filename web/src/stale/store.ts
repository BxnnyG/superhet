// Whether this tab still runs the web UI the server ships. An open tab keeps its old code over an
// update; the notice (UpdateNotice) says so and offers a reload. Nothing reloads on its own,
// somebody may be listening or recording.

import { sameVersion } from "../admin/updatesApi";

/** The web bundle's own version (set by the image build; empty for a local build). */
const WEB_VERSION: string = import.meta.env.VITE_SUPERHET_VERSION ?? "";

export interface StaleNotice {
  /** `version`: the server reports another release; `chunk`: a part of the UI is gone. */
  reason: "version" | "chunk";
  /** The server's version for `version`. */
  version: string | null;
}

export class StaleStore {
  private notice: StaleNotice | null = null;
  private dismissed: string | null = null;
  private baseline: string;
  private readonly listeners = new Set<() => void>();

  /** `own` is this bundle's version; without one the first answer of the server stands in. */
  constructor(private readonly own: string = WEB_VERSION) {
    this.baseline = own;
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  readonly getSnapshot = (): StaleNotice | null => this.notice;

  /** The server answered with its version. True if it is not the one this tab runs. */
  serverVersion(version: string): boolean {
    if (this.baseline === "") this.baseline = version;
    const differs = !sameVersion(this.baseline, version);
    // A missing part stays missing whatever the server says.
    if (this.notice?.reason !== "chunk") {
      if (!differs) this.set(null);
      else if (this.dismissed !== version && this.notice?.version !== version)
        this.set({ reason: "version", version });
    }
    return differs;
  }

  /** A lazily loaded part of the UI could not be loaded. */
  chunkMissing(): void {
    if (this.notice?.reason !== "chunk") this.set({ reason: "chunk", version: null });
  }

  dismiss(): void {
    this.dismissed = this.notice?.version ?? this.dismissed;
    this.set(null);
  }

  reset(): void {
    this.baseline = this.own;
    this.dismissed = null;
    this.set(null);
  }

  private set(notice: StaleNotice | null): void {
    if (this.notice === notice) return;
    this.notice = notice;
    for (const l of [...this.listeners]) l();
  }
}

export const staleStore = new StaleStore();
