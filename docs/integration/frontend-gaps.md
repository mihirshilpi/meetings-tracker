# Frontend integration gaps reported by screen engineers

## Settings
- Add commands to ipc types/index + Tauri backend: `reveal_path { path }` (Storage > Show in Finder currently misuses reveal_in_finder), `reinstall_mcp` (ConnectPane invokes it untyped), `get_app_info` (About imports tauri.conf.json), cancel for `copy_external_models`.
- Add `hand.raised` glyph to icons/glyphs.ts; add a `Radio` primitive; `Row.description` truncating variant (PathText local).
- Settings window: no `hiddenTitle` in tauri.conf; in-page title/traffic lights hidden under data-host="tauri".

## Sidebar + MeetingList
- BUG (foundation): `state/StoreProvider.tsx` unsubscribes all events under React StrictMode (first effect cleanup sets cancelled=true, shared bootstrap() promise then unsubscribes while the second run keeps dead subscriptions). Fix: disposer per bootstrap call / ref-counted subscription.
- `styles/base.css` :focus-visible box-shadow also hits the <input> inside TextField (double ring); fix in TextField.module.css and remove the local override in ListToolbar.module.css.
- Decisions: scope segmented control hidden when sidebar scope is "all"; no red menu items; ⌘G/⇧⌘G stepping to be bound at app level.

## Fixed in foundation (2026-10-31 23:20 UTC)
- StoreProvider StrictMode bug: `actions.bootstrap()` is now ref-counted; each caller gets its own disposer and subscriptions die only when the last disposes.
- TextField double focus ring: inner input no longer draws :focus-visible shadow. The local override in ListToolbar.module.css can be removed.

## Onboarding
- Mock bug: `start_test_recording` never calls simulator.start() and would emit under `live_*` instead of meeting_id "test"; fix in ipc/mock/index.ts + live.ts.
- Onboarding dispatches DOM event `mt:close-onboarding` then window.close(); add a close/return helper in lib/window.ts and handle in the Tauri shell.
- Settings needs a "Set Up Again…" entry that calls openOnboardingWindow().
- Add a vite-env/asset d.ts that includes *.png if one is introduced.

## MeetingDetail
- Decisions accepted: no Star, no "Everywhere" rename scope (both cut in UI-SPEC); "Apply to all N segments" instead.
- Foundation: IconButton should forwardRef; Material as="button" should accept button attrs; Avatar `title` prop; bootstrap should loadMeeting(selectedId) after restoring selection (detail column does it itself now).
- Backend: consider `rename_speaker` with `segment_ids: string[]` to rename one group in one call (currently N calls).
- Fix lint warnings set-state-in-effect (MeetingDetail.tsx, Transcript.tsx) and refs-during-render (useVirtualRows.ts, MeetingDetail.tsx) during review.
- Unnamed speaker numbering can mismatch between transcript and chip row for live speakers without colour_index; store should assign stable indices.
- Verify 3-hour meeting performance on the Mac (virtualised, untested at scale).

## Native observer (not compiled yet; compile on Mac first, checklist O-0)
- Missing-AX error code is `permission_denied` (+ permission:"accessibility"), not spec's `ax_not_trusted`; Rust ObserverEvent must accept it. Extra fields: roster.available, ready line, hello.ax_enabled/pid.
- `--dump-ax` exits 1 when AX not granted or no Teams.
- Risks: _AXUIElementGetWindow private decl, batched AX read, CPU of 1 s tree walk (cap 4000 nodes), pre-join lobby classified as call window (detector must still require mic ownership), runningApplications read off main thread.

## HUD
- HUD shows a grace panel built from recording://grace (spec hid it; kept: useful). Add "grace" to HudVariant + grace_ends_at to HudShowEvent in ipc/types.ts; Keep Recording calls keep_recording directly.
- Rust must emit system://appearance to the hud window too (sets data-reduce-* on <html>).
- Blocked/Problem action rendered as an 11px text button (fit). Esc closes only if panel has focus.
- Shared app-icon component would replace copied PNGs (Hud/app-icon.png, Onboarding/app-icon.png).

## Resolved in frontend integration (2026-10-31)
- IPC: `reveal_path`, `reinstall_mcp`, `get_app_info`, `cancel_copy_external_models`, `rename_speaker.segment_ids`, `open_settings`, `open_onboarding`, `close_onboarding`; `HudVariant` gains `"grace"`, `HudShowEvent` gains `grace_ends_at` (types.ts, index.ts, mock). Settings ConnectPane/About/Storage/Transcription use them; no untyped casts; About no longer imports tauri.conf.json.
- Mock: `start_test_recording` runs a mic-only simulator under meeting_id `"test"` (partials + segments), then `test://done`; `endCall()` also sends `hud://show {variant:"grace"}`; `rename_speaker` works on the live meeting too.
- Primitives: `Radio` (moved from Settings), `AppIcon` (src/assets; replaces the two copied PNGs), `IconButton` forwards refs (DetailToolbar anchors menus to the buttons), `Material as="button"` takes button attrs, `Avatar title`, `Row truncateDescription` (replaces Settings' PathText); `hand.raised` glyph.
- Store: bootstrap loads the restored selection (and drops a stale one); live clusters get a stable colour index from their key (`colourIndexForKey`) and the live speaker list is refreshed from `get_meeting`; `pickHit` / `stepHit` actions (⌘G across results); `mergeAppearance` + media-query sync.
- Window helpers: `openSettingsWindow(pane?)`, `openOnboardingWindow()`, `closeOnboarding()` in lib/window.ts (no more `mt:*` DOM events). "Set Up Again…" is in Settings › About.
- App shortcuts (App.tsx): ⌘F, ⌘N, ⌘., ⌘, , ⌘1/2/3, ⌥⌘S, ⌘G/⇧⌘G, ⌃⌥⌘M. Lint warnings fixed (render-phase state adjustments, measured row heights in state, derived flash). Fixed a StrictMode bug in useVirtualRows (cancelled rAF handle never reset, so measured heights never applied).
- Tauri transport (ipc/tauri.ts) maps the contract's snake_case args to Tauri's camelCase parameter names and wraps `set_settings` / `set_ui_state` as `{ patch }` (matches the current Rust signatures).

## Backend needs (Rust side, beyond UI-SPEC §10)

Argument naming: the frontend sends `#[tauri::command]` default names (top-level keys camelCased by `ipc/tauri.ts`, e.g. `speakerKey`, `segmentIds`, `forClaude`, `callId`, `meetingId`). Do **not** add `rename_all = "snake_case"` to commands unless `toTauriArgs` is changed with it. Nested payloads stay snake_case.

### New commands
| Command (JS args as sent) | Rust params | Returns | Effect |
|---|---|---|---|
| `reveal_path` `{ path }` | `path: String` | `()` | Reveal an arbitrary path in Finder (`NSWorkspace activateFileViewerSelectingURLs`). Used by Storage › Show in Finder for the storage folder (`reveal_in_finder` takes a meeting id). Reject paths outside the storage root / logs dir with `{code:"io"}`. |
| `reinstall_mcp` | — | `McpConfig` | Copy `meetings-mcp` from the bundle resources back to `binary_path`, chmod +x, return the fresh `get_mcp_config` result. |
| `get_app_info` | — | `{ name: string; version: string; build: string \| null }` | From `app.package_info()`; `build` = short git commit (`env!` at build time) or null. |
| `cancel_copy_external_models` | — | `()` | Stops a running `copy_external_models`, removes the partial copy, then emits `models://progress { engine, bytes: 0, total, eta_s: null, done: true, error: "cancelled" }`. |
| `open_settings` `{ pane? }` | `pane: Option<String>` | `()` | Show/focus the Settings window (`windows::show_settings(app, pane)`); pane ∈ general, recording, transcription, storage, permissions, connect, about (the page reads `?window=settings&pane=…`; for an already-open window navigate or emit). Replaces the never-handled `mt:open-settings` DOM event. Also used by banner actions `open_settings:storage` / `open_settings:transcription`. |
| `open_onboarding` | — | `()` | Show/focus the onboarding window (Settings › About › "Set Up Again…"). |
| `close_onboarding` | — | `()` | Close the onboarding window and show/focus `main`. Called from the last page and on skip; `onboarding_complete` is written separately via `set_settings`. |

### Changed commands
- `rename_speaker`: add `segment_ids: Option<Vec<SegmentId>>` (JS `segmentIds`). When present, move exactly those segments to the cluster named `name` (existing cluster with that name, else a new `source:"user"` cluster with the first free colour index 1…7); one `meeting://speakers_updated` with all relabels, then `meeting://updated`. `segment_id` (single) stays for compatibility; the frontend sends `segment_id` for one segment and `segment_ids` for two or more.
- `rename_speaker` must also work on the **live** meeting (the chips and transcript of a recording offer rename).
- `hud_action`: accept `variant: "grace"` — `(grace, primary)` → `keep_recording`; `(grace, close)` → hide the panel. Add `Grace` to `mt_core::ipc::HudVariant` (`#[serde(rename_all = "camelCase")]` keeps `newCall`; "grace" serialises as `"grace"`).
- `set_settings` / `set_ui_state`: the frontend sends `{ patch: Partial<…> }` (matches the existing `patch: serde_json::Value` param).
- `cancel_download` receives `{ engine }` (extra key; Rust may ignore it).

### Events
- `hud://show` with `variant: "grace"`, `grace_ends_at: string` (ISO), `meeting?: MeetingSummary`, `auto_dismiss_ms: null` when the stop grace starts (the native panel must be ordered front by Rust; the page also builds the state from `recording://grace`, so the payload is a hint). `HudShowEvent` gains `grace_ends_at: Option<String>` (skip if none).
- `system://appearance` must also be emitted to the `hud`, `settings` and `onboarding` windows (every page mirrors accent / reduce-* onto `<html>`; the HUD calls `get_appearance` at load).
- `ui://focus_search` on the global ⌃⌥⌘M after showing `main` (the in-window chord is handled by the page).
- HUD hover: the page pauses its own auto-dismiss on hover and sends `hud_action{action:"close"}` on expiry; it does **not** send `hover`/`unhover` (BACKEND-SPEC 1.5.5). Rust should not run a second auto-dismiss timer, or only as a fallback longer than the page's.

### Window / config (tauri.conf.json, capabilities)
- `main`: `titleBarStyle: "Overlay"`, `hiddenTitle: true`, `trafficLightPosition: { x: 20, y: 20 }` (the layout reserves a 52 px strip and a 78 px left inset), `transparent: true` + sidebar vibrancy, min size ~ 900×560, `label: "main"`.
- `settings` (720×520, not resizable, `hiddenTitle`, overlay title bar; the page hides its drawn traffic lights under `data-host="tauri"`), `onboarding` (560×440), `hud` (360×76 panel) — all loading `index.html?window=…` / `hud.html`.
- Capabilities: add `settings`, `onboarding`, `hud` to `windows`, and `core:window:allow-start-dragging` (needed for `data-tauri-drag-region` on the titlebar strips), `core:event:default`.
- Native menu (UI-SPEC §6) should send the chords as key events or call the same commands; the page binds ⌘F, ⌘N, ⌘., ⌘,, ⌘1/2/3, ⌥⌘S, ⌘G/⇧⌘G, ⌘L, ⌘E, ⇧⌘C, ⇧⌘R, ⌘⌫ itself.

## Build environment note (2026-11-01 01:10 UTC)
- Container disk filled during WP4 (target/ reached 22 GB). Set `[profile.dev] debug = "line-tables-only"` and deps `debug = false` in the workspace Cargo.toml, removed target/debug. Expect one full rebuild.

## On-Mac findings (2026-11-01 03:30 UTC, macOS 27.0, M4 Pro)
- All 4 Swift helpers compile on Swift 6.4; observer --probe/--once OK (AX not trusted -> permission_denied + ax_status not_trusted).
- M-1: sherpa-onnx-online-ws REJECTS Orukeet ("'window_size' does not exist in the metadata", exit 255). Offline sherpa-onnx-ws with --model-type=nemo_transducer works ("Listening on:" in ~1 s). App falls back to offline after 2 failed online starts.
  TODO (container): pick the offline engine first for Orukeet (NeMo transducer) so the first meeting does not pay two failed starts; make sure the offline path still delivers near-live segments (VAD-chunked) to the UI.
