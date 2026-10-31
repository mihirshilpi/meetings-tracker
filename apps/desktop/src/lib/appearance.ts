/**
 * Appearance plumbing shared by every window (UI-SPEC §7): the backend's
 * `Appearance` (accent from NSColor.controlAccentColor, dark, reduce-*) is
 * mirrored onto <html>, and the webview's own media queries are honoured too,
 * so the theme follows whichever changed last (system://appearance or
 * prefers-color-scheme / prefers-reduced-motion / prefers-reduced-transparency).
 */
import type { Appearance, Unsubscribe } from "../ipc";

const queries = {
  dark: "(prefers-color-scheme: dark)",
  reduce_motion: "(prefers-reduced-motion: reduce)",
  reduce_transparency: "(prefers-reduced-transparency: reduce)",
  increase_contrast: "(prefers-contrast: more)",
} as const;

type MediaKey = keyof typeof queries;

function matches(query: string): boolean {
  return typeof matchMedia === "function" && matchMedia(query).matches;
}

/** What the webview itself reports; the accent stays the system blue until the backend says otherwise. */
export function appearanceFromMedia(): Appearance {
  return {
    accent: "#007AFF",
    accent_text: "#FFFFFF",
    dark: matches(queries.dark),
    reduce_motion: matches(queries.reduce_motion),
    reduce_transparency: matches(queries.reduce_transparency),
    increase_contrast: matches(queries.increase_contrast),
  };
}

/** Mirrors `Appearance` onto <html>: data-theme, data-reduce-*, data-increase-contrast, --accent / --accent-text. */
export function applyAppearance(a: Appearance): void {
  if (typeof document === "undefined") return;
  const html = document.documentElement;
  html.dataset["theme"] = a.dark ? "dark" : "light";
  html.dataset["reduceMotion"] = a.reduce_motion ? "true" : "false";
  html.dataset["reduceTransparency"] = a.reduce_transparency ? "true" : "false";
  html.dataset["increaseContrast"] = a.increase_contrast ? "true" : "false";
  html.style.setProperty("--accent", a.accent);
  html.style.setProperty("--accent-text", a.accent_text);
}

/** Calls `onPatch` with the changed field whenever one of the webview's appearance media queries flips. */
export function watchMediaAppearance(onPatch: (patch: Partial<Appearance>) => void): Unsubscribe {
  if (typeof matchMedia !== "function") return () => undefined;
  const offs = (Object.keys(queries) as MediaKey[]).map((key) => {
    const mq = matchMedia(queries[key]);
    const onChange = (e: MediaQueryListEvent) => onPatch({ [key]: e.matches });
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  });
  return () => {
    for (const off of offs) off();
  };
}
