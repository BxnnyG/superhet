import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

// Backend for the dev proxy; override to run next to another stack on :8073.
const apiTarget = process.env.SUPERHET_DEV_API ?? "http://127.0.0.1:8073";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    proxy: {
      "/healthz": apiTarget,
      "/readyz": apiTarget,
      "/api": { target: apiTarget, ws: true },
    },
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test-setup.ts"],
    // A test takes 0.1-1.5 s on a quiet machine, but every file boots its own jsdom and a CI
    // runner (or a developer machine with a build running next to it) stretches that several
    // times over; the 5 s default turned a starved first render into a failure.
    testTimeout: 20_000,
    hookTimeout: 20_000,
  },
});
