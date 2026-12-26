import { afterEach, describe, expect, it, vi } from "vitest";
import { staleStore } from "../stale/store";
import { AudioEngine } from "./engine";

afterEach(() => {
  staleStore.reset();
  vi.unstubAllGlobals();
});

function stubAudio(status: number) {
  vi.stubGlobal(
    "AudioContext",
    class {
      audioWorklet = { addModule: () => Promise.reject(new Error("The user aborted a request.")) };
      resume = () => Promise.resolve();
      close = () => Promise.resolve();
    },
  );
  vi.stubGlobal("AudioWorkletNode", class {});
  vi.stubGlobal(
    "AudioDecoder",
    class {
      static isConfigSupported = () => Promise.resolve({ supported: true });
    },
  );
  vi.stubGlobal("EncodedAudioChunk", class {});
  vi.stubGlobal("fetch", () => Promise.resolve(new Response(null, { status })));
}

describe("a worklet that cannot be loaded", () => {
  it("asks for a reload when the server no longer has it", async () => {
    stubAudio(404);
    await expect(new AudioEngine().enable()).rejects.toThrow(/reload the page/);
    expect(staleStore.getSnapshot()?.reason).toBe("chunk");
  });

  it("keeps the browser's error otherwise", async () => {
    stubAudio(200);
    await expect(new AudioEngine().enable()).rejects.toThrow(/aborted/);
    expect(staleStore.getSnapshot()).toBeNull();
  });
});
