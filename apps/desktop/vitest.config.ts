import { defineConfig } from "vitest/config";

// Unit tests for the pure helpers, the store and the IPC layer (against the mock backend). No Tauri, no browser.
export default defineConfig({
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.ts", "src/**/*.test.tsx"],
    restoreMocks: true,
    env: { TZ: "UTC" },
  },
  css: { modules: { localsConvention: "camelCaseOnly" } },
});
