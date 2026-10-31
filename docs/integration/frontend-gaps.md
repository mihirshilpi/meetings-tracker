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
