# Meetings Tracker — Frontend guide

How the shared pieces fit, what each screen receives, and how to run the app in mock mode. The design authority is `/docs/UI-SPEC.md`; this guide only explains the code that already exists so five people can build screens in parallel without touching each other's files.

## 1. Layout of `src/`

```
src/
  main.tsx                 entry for index.html (main / settings / onboarding windows, routed by ?window=)
  hud-main.tsx             entry for hud.html (HUD panel)
  App.tsx                  shell: three columns, resizers, titlebar strip, global shortcuts, window routing
  App.module.css
  motion.ts                spring / fade presets (§5) + reduced-motion helpers
  styles/tokens.css        §7 tokens: light, dark, reduce-transparency, increase-contrast, reduce-motion
  styles/base.css          reset, type, scrollbars, selection, focus ring, helper classes, keyframes
  lib/format.ts            mm:ss, durations, bytes, dates, section labels, participants line, title fallback
  lib/window.ts            windowKindFromLocation(), openSettingsWindow(pane?), openOnboardingWindow(), closeOnboarding()
  lib/appearance.ts        applyAppearance(), appearanceFromMedia(), watchMediaAppearance() (all windows incl. HUD)
  icons/                   Icon component + SF-Symbol-like glyphs (currentColor)
  components/primitives/   macOS controls and surfaces (one component per file + CSS module)
  ipc/                     typed IPC: types.ts (§10 verbatim), index.ts (commands + subscribe), tauri.ts, mock/
  state/                   app store (context + useSyncExternalStore), provider, hooks, selectors
  screens/                 one folder per screen; STUBS today — each engineer owns one folder
    Sidebar/Sidebar.tsx
    MeetingList/MeetingList.tsx
    MeetingDetail/MeetingDetail.tsx
    Settings/SettingsWindow.tsx
    Onboarding/Onboarding.tsx
    Hud/HudApp.tsx
```

Ownership: a screen engineer creates files only under their `screens/<Name>/` folder. Anything you believe is shared (a new primitive, a formatter, a store field) goes through the foundation owner so nobody forks `tokens.css` or the store.

## 2. Running

```sh
cd apps/desktop
npm run dev          # http://localhost:5173  (main window, mock backend)
                     # http://localhost:5173/?window=settings    Settings window
                     # http://localhost:5173/?window=onboarding  Onboarding window
                     # http://localhost:5173/hud.html            HUD panel page
                     # http://localhost:5173/?autodetect=1       a Teams call is detected 4 s after load
npm run build        # tsc -b && vite build (multi-page: index.html + hud.html)
npx tsc --noEmit -p tsconfig.app.json
npx oxlint src
```

Backend selection is automatic: `window.__TAURI_INTERNALS__` present → Tauri (`invoke`/`listen`), otherwise the mock. Nothing in a screen should branch on this; import from `../../ipc` and it works in both.

### Mock controls (`window.__mock`, browser console)

| Call | Effect |
|---|---|
| `__mock.detectCall()` | `call://detected` + `hud://show` (Ask mode). `detectCall({ blocked: true })` = Screen Recording off (HUD A′). `detectCall({ title: null, participants: null })` = no AX title yet. |
| `__mock.startRecording()` / `__mock.stopRecording()` | Start the scripted live meeting / stop it (processing → ready after ~9 s). |
| `__mock.endCall()` | While recording: starts the 10 s stop grace (`recording://grace`). While detected: `call://ended`. |
| `__mock.raiseProblem("screen_revoked")` / `clearProblem(code)` | §2.12 problems; streams flip accordingly; Problem HUD shown. |
| `__mock.setPermission("screen", false)` | `permission://changed`. |
| `__mock.setAppearance({ dark: true, reduce_motion: true, accent: "#FF9500" })` | `system://appearance`; the store mirrors it onto `<html>`. |
| `__mock.foundExternalModels()` | `models://found_external`. |
| `__mock.showHud({ variant: "saved", meeting, auto_dismiss_ms: 8000 })` / `hideHud()` | Drive the HUD page directly. |
| `__mock.openMeeting(id, offsetMs?)` | `ui://open_meeting` (deep link). |
| `__mock.recoverMeeting()` | Marks the newest meeting recovered. |
| `__mock.meetings()` | The in-memory dataset. |

The live meeting emits `transcript://partial` at word cadence, `transcript://segment` per sentence, `frames://kept` every 25–60 s, `speaker://active`, and `recording://levels` at 20 Hz while `subscribe_levels` is active. Stop → `recording://finished` → `meeting://processing` (finalising → diarizing with progress → indexing) → `meeting://speakers_updated` (names the unnamed clusters + a few relabels) → `meeting://ready` → Saved HUD.

Dataset: 12 meetings over the last 3 weeks (weekdays), 4–8 speakers each (some unnamed "Speaker N" clusters), 40–300 segments, deduped frames (slides from a named deck plus editor/browser/spreadsheet windows) as SVG data URLs for both `path` and `thumb_path`. One meeting has `title: null` (exercises "Teams call"), one is `app: "manual"`, one is `recovered`. `assetUrl(path)` resolves a frame path to something an `<img>` can load in both backends.

## 3. IPC (`src/ipc`)

`types.ts` carries UI-SPEC §10.1 and §10.4 verbatim plus: `Commands` (every command's `args`/`result`), `Events` (every event's payload), `RecordingStateSnapshot`, `ListMeetingsResult`, `SearchResult`, `Permissions`, `ModelsInfo`/`ModelInfo`, `StorageInfo`, `McpConfig`, `McpCheck`, `UiState`, `HudVariant`, `HudShowEvent`, `Streams`, `IpcError`, and the `Backend` interface. Note the spec's `Partial` is the recogniser text type; use `PartialOf<T>` when you mean TypeScript's utility.

`index.ts` exports:

- `subscribe(event, handler): Unsubscribe` — typed `listen`. Synchronous unsubscribe.
- `invoke(command, args)` — raw typed invoke (prefer the named functions).
- Named queries: `listMeetings(scope)`, `getMeeting(id)`, `getTranscript(id, range?)`, `getFrames(id)`, `search(query, scope, limit?)`, `getRecordingState()`, `getRecentSegments(id, limit)`, `getSuggestions(meetingId)`, `getSettings()`, `getPermissions()`, `getModels()`, `getStorage()`, `getMcpConfig()`, `checkMcp()`, `getAppearance()`, `getUiState()`.
- Named commands: `startRecording(callId?)` (rejects with `{ code: "screen_permission" }`), `stopRecording()`, `keepRecording()`, `ignoreCall(callId)`, `switchRecording(callId)`, `setTitle(id, title)`, `renameSpeaker(id, key, name, segmentId?)`, `rerunDiarization(id)`, `deleteMeeting(id)`, `exportMarkdown(id)`, `copyTranscript(id, forClaude)`, `copyText(text)`, `revealInFinder(id)`, `saveFrame(id, index)`, `setSettings(patch)`, `requestPermission("microphone")`, `openPrivacyPane(kind)`, `relaunch()`, `linkExternalModels()`, `copyExternalModels()`, `downloadModel(engine)`, `cancelDownload(engine)`, `setActiveEngine(engine)`, `chooseStorageLocation()`, `setUiState(patch)`, `subscribeLevels()`, `unsubscribeLevels()`, `showMainWindow(meetingId?)`, `hudAction(variant, action)`, `startTestRecording()`, `reportIssue(code)`, `openLogs()`. Integration additions (see docs/integration/frontend-gaps.md › Backend needs): `revealPath(path)`, `reinstallMcp()`, `getAppInfo()`, `cancelCopyExternalModels()`, `openSettings(pane?)`, `openOnboarding()`, `closeOnboarding()`; `renameSpeaker(id, key, name, segmentId | segmentIds)`; `HudVariant` includes `"grace"`.
- Helpers: `runExport(id, kind)` for the ⤓ menu, `persistUiState(patch)` (500 ms debounce), `assetUrl(path)`, `isTauri()`, `getBackend()`/`setBackend()` (tests).

Rules: field names stay `snake_case` as the backend emits them. Never import `@tauri-apps/api` in a screen.

## 4. State (`src/state`)

`StoreProvider` (already mounted in `App.tsx`) creates the store and runs `bootstrap()`: subscribes to every event first, then loads `get_recording_state`, settings, permissions, appearance, ui-state and the library, and mirrors appearance onto `<html>` (`data-theme`, `data-reduce-motion`, `data-reduce-transparency`, `data-increase-contrast`, `--accent`, `--accent-text`).

```ts
import { useAppStore, useAppActions, useLibraryStore, useMeetingStore, useRecordingStore,
         useSystemAppearance, useSettings, usePermissions, useBackendEvent, useElapsedMs } from "../../state";
```

- `useAppStore(selector)` — select a slice. Return primitives or existing references; do not build new arrays/objects in the selector (derive with `useMemo` in the component).
- `useAppActions()` — the actions object (stable).
- `useLibraryStore()` → `{ rows, count, bytes, loaded, scope, selectedId, search, windowKey, actions }`.
- `useMeetingStore()` → `{ id, data: MeetingData | null, playheadMs, isLive, actions }`.
- `useRecordingStore()` → `RecordingState & { problem, problems, subLabel, actions }`.
- `useSystemAppearance()`, `useSettings()`, `usePermissions()`.
- `useBackendEvent(name, handler)` — typed `listen` wrapper for events a screen wants to react to directly (e.g. `recording://levels`, `hud://show`, `test://done`, `models://progress`).
- `useElapsedMs(startedAt)` — 1 s ticking elapsed time (timer is derived, never an event).

`AppState` (see `store.ts` for the full shape):

| Field | Meaning |
|---|---|
| `scope`, `selectedId`, `sidebarCollapsed`, `sidebarWidth`, `listWidth`, `windowKey` | navigation + window state (persisted through `persistUiState`) |
| `library: { rows, count, bytes, loaded }` | `list_meetings` for the current scope; rows carry `processing` |
| `search: { query, scope, result, searching, activeHit }` | debounced 120 ms; `result` is null when the query is empty |
| `meetings[id]: MeetingData` | `detail`, `segments`, `frames`, `partial`, `activeSpeaker`, `loaded`, `loading`, `error`, `generation`, `newFrames` |
| `playhead[id]` | `playhead_ms` per meeting — the single clock (§4) |
| `recording: RecordingState` | `phase` idle/detected/recording/grace/processing, `call`, `canRecord`, `blockedReason`, `newCall`, `meetingId`, `startedAt`, `graceEndsAt`, `app`, `streams`, `processingStage`, `processingProgress`, `hasFirstSegment` |
| `problems: Problem[]` | active problems; `selectTopProblem` gives the banner by §2.12 priority |
| `settings`, `permissions`, `appearance` | from the backend; kept fresh by events |
| `pendingOpen` | `ui://open_meeting` payload for the detail column to consume (scroll + flash), then `consumePendingOpen()` |
| `focusSearchNonce` | bumps on `ui://focus_search` / ⌘F — the search field focuses on change |
| `announcement` | last status text for the hidden `role="status"` node (already rendered in the shell) |
| `relabelNonce` | bumps on `meeting://speakers_updated` |

Actions: `setScope`, `select(id)`, `toggleSidebar`, `setSidebarCollapsed`, `setSidebarWidth`, `setListWidth`, `refreshLibrary`, `loadMeeting(id)`, `setPlayhead(id, ms)`, `markFrameSeen(id, index)`, `setQuery`, `setSearchScope`, `clearSearch`, `setActiveHit`, `requestFocusSearch`, `record(callId?)`, `stop`, `keepRecording`, `ignoreCall`, `switchTo`, `dismissNewCall`, `renameTitle`, `renameSpeaker`, `deleteMeeting` (returns boolean), `updateSettings(patch)`, `refreshPermissions`, `dismissProblem(code)`, `consumePendingOpen`, `announce(text)`, `pickHit(index)`, `stepHit(delta)`, `mergeAppearance(patch)`. `search.activeHit` is -1 until a hit is picked or stepped to.

Reconciliation guarantees implemented in the store (§10.5): events for unknown meetings are ignored unless the meeting is live; segments dedupe by `id`, frames by `index`; relabels change `speaker_key` in place; `generation` only increments on a (re)load so the Transcript can memoise its grouping on `(id, generation)` and never regroup during a live relabel; `recording://levels` is **not** in the store — the Waveform subscribes directly (`useBackendEvent("recording://levels", …)`) after calling `subscribeLevels()` on mount and `unsubscribeLevels()` on unmount.

Selectors exported from `store.ts`: `selectSelectedMeeting`, `selectIsLiveSelected`, `selectPlayhead(id)`, `selectTopProblem`, `selectLiveSubLabel`.

## 5. What each screen gets

All screens are rendered inside `<MotionProvider><StoreProvider>…` and receive no props; they read the store. Keep the exported component name and path; replace the stub body.

**Sidebar** (`screens/Sidebar/Sidebar.tsx`, column 1, 200 px, sidebar material already painted? No — the column is transparent; paint `<Material kind="sidebar">` yourself so vibrancy shows through). Reads `scope`; calls `actions.setScope`. Rows: `IconTile` (`tray.full` grey, `calendar` red, `calendar.badge.clock` blue) + label, 28 px, selection fill `--fill-selected` / `--fill-selected-inactive` depending on `windowKey`. The titlebar strip (52 px, `data-tauri-drag-region`) holds the `sidebar.left` `IconButton` ("Toggle Sidebar") at left after the traffic lights (78 px inset). ⚙ Settings row at the bottom → `openSettingsWindow()` from `lib/window.ts`. ⌥⌘S / ⌘1-3 are already bound in `App.tsx`.

**MeetingList** (`screens/MeetingList/MeetingList.tsx`, column 2). Reads `library`, `search`, `selectedId`, `recording`, `focusSearchNonce`. Search field: `TextField variant="search"` + `SegmentedControl` for scope once there is text. Sections via `sectionLabelFor(started_at)`; rows via `titleOf`, `formatTime`, `formatDuration`, `participantsLine`, `snapshotsLine`; status bar via `statusLine(count, bytes)`. Live/Detected/Processing rows come from `recording` (`phase`, `call`, `startedAt` + `useElapsedMs`, `graceEndsAt` + `secondsUntil`, `selectLiveSubLabel`). Row insert/remove uses `variants.rowInsert` with `initial={false}` on the list. Selecting a search hit: `actions.select(meeting_id)` then `actions.setPlayhead(meeting_id, offset_ms)` and set `pendingOpen`-like behaviour through `actions.setActiveHit`.

**MeetingDetail** (`screens/MeetingDetail/MeetingDetail.tsx`, column 3). Reads `useMeetingStore()` (`data.detail/segments/frames/partial`, `playheadMs`, `isLive`), `recording` for the pill, `selectTopProblem` for the banner, `pendingOpen`, `search.result` for find ticks/`⌘G`. Owns: toolbar ↔ `RecordingPill` crossfade, banner slot, filmstrip + caption + scrubber, virtualised transcript, lightbox, popovers (`PopoverSurface`), `↓ Latest`. The group bar is `layoutId="current-bar"`, the ring `layoutId="frame-ring"` (disable under reduced motion via `useReducedMotion()`). Images: `<img src={assetUrl(frame.thumb_path)} loading="lazy" decoding="async">`. New-since-you-looked dots come from `data.newFrames`; clear with `actions.markFrameSeen`. Save scroll position by calling `actions.setPlayhead` as the anchor moves — the store persists it on selection change.

**SettingsWindow** (`screens/Settings/SettingsWindow.tsx`, 720×520, loaded with `?window=settings`). Reads `settings`, `permissions`; writes with `actions.updateSettings(patch)`. Uses `GroupedList` + `Row` + `Toggle` / `PopUpButton` / `Slider` / `Button` / `ProgressBar` / `Badge kind="granted"|"off"`; `getModels`, `getStorage`, `getMcpConfig`, `checkMcp` directly from `ipc`; `useBackendEvent("models://progress")`, `"storage://changed"`, `"models://found_external"`. Poll `actions.refreshPermissions()` every 2 s while the Permissions pane is visible and on window focus.

**Onboarding** (`screens/Onboarding/Onboarding.tsx`, 560×440, `?window=onboarding`). Reads `permissions`; `requestPermission("microphone")`, `openPrivacyPane(kind)`, `getModels`, `downloadModel`, `startTestRecording` + `useBackendEvent("test://done")`. Finish with `actions.updateSettings({ onboarding_complete: true })`. Pages slide with `spring.layout`; dots `6 → 16` px with `spring.ui`.

**HudApp** (`screens/Hud/HudApp.tsx`, 360×76, `hud.html`). No store (the window is separate); `useBackendEvent("hud://show")` / `"hud://hide"`, `hudAction(variant, action)`. Paint `<Material kind="hud">`; buttons `Button kind="default" size="large"` and `Button kind="plain" onDark`. Enter `variants.hudIn` with `spring.ui`+`fade`, exit `fade`, variant switch `AnimatePresence mode="wait"`. In the browser, test with `__mock.showHud(...)` from the hud page's console (the pages do not share a mock instance).

## 6. CSS conventions

- Plain CSS modules next to the component: `Name.module.css`, imported as `styles`. Class names camelCase (Vite is configured `localsConvention: "camelCaseOnly"`).
- Only token variables from `styles/tokens.css` for colours, type, radii, spacing, heights. No hard-coded hex in a screen. Shorthand type: `font: var(--type-caption)`.
- Hairlines are `0.5px` (`box-shadow: var(--hairline)` or `height: 0.5px`), never `1px`.
- Hover is CSS: `transition: var(--t-hover)`; press/scale/slides are framer with presets from `motion.ts`.
- Selection fill: `--fill-selected` + `--accent-text` when `windowKey`, else `--fill-selected-inactive` + `--label-primary`.
- Materials: use `<Material kind="sidebar|popover|hud|pill">`; it handles backdrop blur and the Reduce Transparency fallback + border.
- Helpers in `base.css`: `.mt-tabular`, `.mt-truncate`, `.mt-selectable`, `.mt-visually-hidden`, `.mt-keeps-motion` (opt a data-driven animation out of the reduce-motion kill switch), keyframes `mt-indeterminate` and `mt-caret`.
- Focus: rely on the global `:focus-visible` ring; do not draw your own. Icon-only buttons need `title` + `aria-label` (use `IconButton`).
- Speaker colour: `var(--speaker-${index % 8})` on names/avatars only, never body text.
- Dark mode: tokens flip automatically; if you need a dark-only override use `:root[data-theme="dark"] .x` **and** `@media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) .x }` (see `Button.module.css`).

## 7. Primitives (`components/primitives`)

| Component | Notes |
|---|---|
| `Button` | `kind: default/standard/plain/destructive`, `size: regular (20) / large (28)`, `onDark`; press scale via `spring.ui` |
| `IconButton` | 24×24 hit target, 16 px glyph, requires `label` (tooltip + aria) |
| `Toggle` | 26×15 NSSwitch, `role="switch"` |
| `Checkbox`, `SegmentedControl<T>`, `PopUpButton<T>`, `Slider` | System Settings controls |
| `TextField` | `variant: search (28 px, magnifying glass, ⊗ clear) / bordered (22 px) / plain`; `forwardRef` for ⌘F focus |
| `PopoverSurface` | arrow-less Sonoma popover: `anchorEl`, `open`, `onClose`, `width`, `placement`, `fadeOnly`, `passive`, `bare`; portal, Esc/outside close, focus return |
| `GroupedList` + `Row` | inset group with caption/footnote; rows 36/44 px with `label`, `description`, `control`, `leading`, `stacked` |
| `Tooltip` | delayed NSToolTip for custom hover info (scrubber mm:ss) |
| `Kbd` | shortcut glyphs; `formatShortcut()` lives in `lib/format.ts` |
| `HairlineDivider`, `Spinner`, `ProgressBar` (`kind`, `value`, `label`, `onCancel`, `thin`), `Badge` (`chip` / `granted` / `off` / `warning`) |
| `Radio`, `AppIcon` (`size`), `Material` (`as="button"` takes button attrs), `Avatar` (`name`, `colourIndex`, 20/32, `title`), `IconTile` (`name`, `tint`, 20/32; `tileTints`), `VisuallyHidden`, `MotionProvider` |

Icons: `<Icon name="record.circle" size={16|20|32} />` from `../../icons`. Names available: see `icons/glyphs.ts` (`IconName`). Add a glyph there if the spec needs one you cannot find; keep the 16-grid and 1.5 px strokes.

## 8. Motion (`motion.ts`)

`spring.ui`, `spring.layout`, `fade`, `fadeSlow`, `instant`, `reducedFade`, `variants.{fade,hudIn,capsule,popover,thumbAppend,rowInsert}`, `useReducedMotion()` (media query + `data-reduce-motion`, attribute wins), `useMotionTransition(normal, { dragging })` (→ reduced fade or instant), `pickTransition()` for imperative code, `scrollBehaviourFor(distancePx, reduced)`. Nothing animates on initial render (`initial={false}` on lists); nothing animates while `document.documentElement.dataset.dragging === "true"` (the column resizer sets it; set it yourself while dragging the scrubber).

## 9. Accessibility checklist (§9)

List `role="listbox"` + `aria-activedescendant`, rows `role="option"`; segmented control is `role="radiogroup"` (done in the primitive); toggles `role="switch"` (done); filmstrip `role="listbox" aria-label="Snapshots"`, thumbs `aria-label="Snapshot at 08:44, Q3 roadmap.pptx — slide 4"`; scrubber `role="slider"` with `aria-valuetext={formatOffsetSpoken(ms)}`; transcript region `aria-live="polite"` only while following live; status changes go through `actions.announce()` (the shell renders the hidden `role="status"` node). Focus order sidebar → search → list → filmstrip → transcript.

## 10. Editing, marks, People, vocabulary, export

Rust side: `mt_core::ipc_ext` (payloads and event names), `commands/extras.rs` (commands), `extras.rs` (the logic, no Tauri).

- **IPC** (`ipc/index.ts`): `editSegmentText`, `revertSegmentText`, `deleteSegments`, `listMarks`, `addMark(id, offsetMs?, note?)`, `setMarkNote`, `deleteMark`; `getVocabulary`, `setVocabulary`, `dismissVocabularySuggestion`, `applyVocabularyToPast`; `listPeople`, `getPerson`, `getPersonLines`, `addPerson`, `updatePerson`, `mergePeople`, `removePerson`; `getAutomation`, `setAutomation(patch)`, `chooseExportFolder`, `exportNow`, `exportAll`, `testMeetingHook`. Edits are refused while a meeting is live or processing; marks are allowed live.
- **Events**: `meeting://transcript_edited { meeting_id, segments, deleted }`, `meeting://marks_changed`, `meeting://mark_added`, `vocabulary://changed`, `people://changed`, `automation://changed`, `automation://problem`.
- **`Segment.asr_text`**: present only when `text` differs from what the recogniser wrote (hand edit or vocabulary). The transcript shows a pencil and offers "Restore Original Wording".
- **Store**: `MeetingData.marks`, `MeetingData.revision` (bumps on any text edit or delete; the detail regroups on it) and `MeetingData.shape` (bumps when rows appear or disappear away from the tail; row measurements reset). `view: "library" | "people"` and `personId` choose what columns 2 and 3 show; actions `setView`, `selectPerson`, `openMeetingAt(id, offsetMs?)`.
- **Transcript rows**: `buildRows(groups, frames, partial, marks)` adds `kind: "mark"` rows. A group is edited in place with one field per segment, so each line keeps its timing.
- **Screens**: `screens/People/` (list column and person page), `Settings/panes/VocabularyPane.tsx`, `Settings/panes/ExportPane.tsx`; the mark shortcut is in the General pane. Pane ids `vocabulary` and `export` are valid for `open_settings`.
- **Mock**: `ipc/mock/extras.ts` implements all of the above in memory; `__mock.markNow()` does what the global mark shortcut does.
- **Keys**: double-click or Return on a selected line edits it (Return saves, Esc cancels); `M` marks the playhead (the live position while recording); ⌘4 opens People.
