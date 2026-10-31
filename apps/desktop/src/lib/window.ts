import { closeOnboarding as closeOnboardingCommand, isTauri, openOnboarding, openSettings, showMainWindow, type SettingsPaneId } from "../ipc";

/** Which page this webview hosts: `index.html?window=settings|onboarding` (Tauri windows share the bundle). */
export type WindowKind = "main" | "settings" | "onboarding";

export function windowKindFromLocation(): WindowKind {
  if (typeof window === "undefined") return "main";
  const w = new URLSearchParams(window.location.search).get("window");
  return w === "settings" || w === "onboarding" ? w : "main";
}

/**
 * Opens (or focuses) the Settings window, optionally on a pane. In Tauri this is
 * the `open_settings` command (Rust owns the window); in a plain browser a
 * 720×520 popup loads `?window=settings[&pane=…]`.
 */
export function openSettingsWindow(pane?: SettingsPaneId): void {
  if (isTauri()) {
    void openSettings(pane).catch((err: unknown) => console.warn("open_settings failed", err));
    return;
  }
  const query = pane ? `?window=settings&pane=${pane}` : "?window=settings";
  window.open(`${window.location.pathname}${query}`, "mt-settings", "width=720,height=520");
}

/** Opens the onboarding window ("Set Up Again…"; Rust also shows it on first run). */
export function openOnboardingWindow(): void {
  if (isTauri()) {
    void openOnboarding().catch((err: unknown) => console.warn("open_onboarding failed", err));
    return;
  }
  window.open(`${window.location.pathname}?window=onboarding`, "mt-onboarding", "width=560,height=440");
}

/**
 * Onboarding is finished (or skipped): hand back to the main window and close
 * this one. In Tauri `close_onboarding` does both. In a browser the popup closes
 * itself; a tab that was not opened by script cannot, so it becomes the main
 * window instead.
 */
export function closeOnboarding(): void {
  if (isTauri()) {
    void closeOnboardingCommand().catch((err: unknown) => console.warn("close_onboarding failed", err));
    return;
  }
  void showMainWindow();
  window.close();
  setTimeout(() => {
    if (!window.closed) window.location.assign(window.location.pathname);
  }, 150);
}
