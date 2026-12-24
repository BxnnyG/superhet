import "@testing-library/jest-dom/vitest";
import { cleanup, configure } from "@testing-library/react";
import { afterEach, vi } from "vitest";
import { resetSession } from "./auth/session";

// How long findBy… and waitFor wait at most. The default of one second is too short on a busy
// machine; a test goes on as soon as the thing it waits for is there.
configure({ asyncUtilTimeout: 5_000 });

afterEach(() => {
  cleanup();
  resetSession();
});

// jsdom lacks these browser APIs; the spectrum view degrades gracefully without WebGL.
class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}
vi.stubGlobal("ResizeObserver", ResizeObserverStub);

class WebSocketStub {
  static OPEN = 1;
  readyState = 0;
  binaryType = "blob";
  onopen = null;
  onclose = null;
  onmessage = null;
  onerror = null;
  send() {}
  close() {}
}
vi.stubGlobal("WebSocket", WebSocketStub);

HTMLCanvasElement.prototype.getContext = (() =>
  null) as typeof HTMLCanvasElement.prototype.getContext;
