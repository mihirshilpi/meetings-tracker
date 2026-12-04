import { afterEach, expect, it, vi } from "vitest";
import { appearanceFromMedia, applyAppearance, watchMediaAppearance } from "./appearance";

afterEach(() => vi.unstubAllGlobals());

it("mirrors appearance onto <html>", () => {
  applyAppearance({ accent: "#FF9500", accent_text: "#000000", dark: true, reduce_motion: true, reduce_transparency: false, increase_contrast: false });
  const html = document.documentElement;
  expect(html.dataset["theme"]).toBe("dark");
  expect(html.dataset["reduceMotion"]).toBe("true");
  expect(html.dataset["reduceTransparency"]).toBe("false");
  expect(html.style.getPropertyValue("--accent")).toBe("#FF9500");
  applyAppearance({ accent: "#007AFF", accent_text: "#FFFFFF", dark: false, reduce_motion: false, reduce_transparency: false, increase_contrast: true });
  expect(html.dataset["theme"]).toBe("light");
  expect(html.dataset["increaseContrast"]).toBe("true");
});

it("reads the webview's media queries and follows changes until unsubscribed", () => {
  const listeners = new Map<string, (e: { matches: boolean }) => void>();
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("dark"),
    addEventListener: (_: string, fn: (e: { matches: boolean }) => void) => listeners.set(query, fn),
    removeEventListener: () => listeners.delete(query),
  }));
  expect(appearanceFromMedia()).toMatchObject({ dark: true, reduce_motion: false, accent: "#007AFF" });
  const patches: object[] = [];
  const off = watchMediaAppearance((p) => patches.push(p));
  expect(listeners.size).toBe(4);
  listeners.get("(prefers-reduced-motion: reduce)")?.({ matches: true });
  expect(patches).toEqual([{ reduce_motion: true }]);
  off();
  expect(listeners.size).toBe(0);
});

it("falls back to light defaults where matchMedia is missing", () => {
  vi.stubGlobal("matchMedia", undefined);
  expect(appearanceFromMedia().dark).toBe(false);
  expect(watchMediaAppearance(() => undefined)()).toBeUndefined();
});
