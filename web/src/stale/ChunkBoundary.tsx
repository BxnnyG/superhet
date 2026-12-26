import { Component, type ReactNode } from "react";
import { Alert, Button } from "../ui";
import { isChunkError } from "./chunkError";
import { staleStore } from "./store";

/**
 * Contains the failure of a lazily loaded part: without it a missing chunk unmounts the whole
 * app, and with it audio and recording. Other errors pass through unchanged.
 */
export class ChunkBoundary extends Component<{ children: ReactNode }, { error: unknown }> {
  override state: { error: unknown } = { error: null };

  static getDerivedStateFromError(error: unknown) {
    return { error };
  }

  override componentDidCatch(error: unknown) {
    if (isChunkError(error)) staleStore.chunkMissing();
  }

  override render() {
    const { error } = this.state;
    if (error === null) return this.props.children;
    if (!isChunkError(error)) throw error;
    return (
      <div className="m-3">
        <Alert tone="warn">
          This part of Superhet could not be loaded.{" "}
          <Button size="sm" onClick={() => window.location.reload()}>
            Reload the page
          </Button>
        </Alert>
      </div>
    );
  }
}
