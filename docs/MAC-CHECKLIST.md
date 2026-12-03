# On-Mac checklist

Things the Linux fakes cannot prove (BACKEND-SPEC §7.6). Tick an item by filling in the date, the macOS version (`sw_vers -productVersion`), the Teams version where relevant (Teams > About), and a short note or the path to evidence. An item with a failed criterion stays unticked and gets a note pointing at the issue or the spec change.

Before starting: `scripts/build-native.sh` succeeds, the app builds (`cargo tauri build --debug`), and the binaries are in `apps/desktop/binaries/`.

Signing on this Mac: run `scripts/make-signing-identity.sh` once. It puts a self-signed identity, "Meetings Tracker Local Signing", in the login keychain (the key stays there, nothing goes into the repo), and `scripts/build-mac.sh` then signs the app and every sidecar with it (`MT_SIGN_IDENTITY` overrides it, for an Apple Development identity). TCC keys its Microphone, Screen Recording and Accessibility grants on the signing identity and bundle id, so with the stable identity they survive a rebuild; an ad hoc build (what the script falls back to, with a warning) is a new app to TCC every time and the grants have to be given again. After switching identity once, reset the stale grants so the prompts come back: `tccutil reset Microphone com.mihirshilpi.meetingstracker`, `tccutil reset ScreenCapture com.mihirshilpi.meetingstracker`, `tccutil reset Accessibility com.mihirshilpi.meetingstracker`. Check a build with `codesign -dvv "/Applications/Meetings Tracker.app"` (Authority must be the identity) and `codesign --verify --deep --strict`.

| # | Check | Pass criterion | Date | macOS | Notes |
| --- | --- | --- | --- | --- | --- |
| M-1 | Orukeet v0.1.0 on `sherpa-onnx-online-ws` 1.13.8 | `ensure_ready` in < 20 s on M-series; partials arrive < 1 s after speech; if the online server rejects the model, confirm `sherpa-onnx-ws` + `--model-type=nemo_transducer` works and set `engines.json` accordingly | 2026-11-01 | Fail (online), Pass (offline) | Online server exits 255: `'window_size' does not exist in the metadata`. Offline `sherpa-onnx-ws --model-type=nemo_transducer` listens in ~1 s. The app now demotes the online server on this error at once and uses offline. |
| M-2 | `macos-audio-tap --sample-rate 16000` with Teams in a call | PCM is Teams' remote audio only (own voice absent), no drift vs wall clock over 30 min (\|offset error\| < 300 ms) | | | |
| M-3 | `macos-mic-listener` CAPABILITY mode on macOS 14.2+ and 15 | `PID` mode; `MIC_START <teams pid>` within 1 s of joining; `MIC_STOP` within 1 s of leaving | | | |
| M-4 | Observer window classification on Teams `com.microsoft.teams2` current build | call window detected within 1 s of join, `meeting_name` equals the Teams title, pre-join lobby **not** classified as call | | | |
| M-5 | Observer AX roster + active speaker | with AX granted: roster names match the participant pane; active speaker changes within 1 s; with AX denied: `ax_status{available:false}`, no crash | | | |
| M-6 | `AXEnhancedUserInterface` / `AXManualAccessibility` on Teams (Edge WebView2, not Electron) | roster appears only after the attribute is set; observer sets it and verifies; Teams UI shows no visible side effects | | | |
| M-7 | ScreenCaptureKit window capture of Teams + display fallback + `--exclude-bundle-id` | frames show the Teams window, our HUD never appears in display frames | | | |
| M-8 | Permission revocation mid-call (Screen Recording off in System Settings) | tap `permission_denied` within 10 s, frames helper exits, Problem `screen_revoked`, mic continues, re-grant path (with/without relaunch) | | | |
| M-9 | HUD panel never steals focus from Teams | typing in Teams chat continues while HUD A/E shows; clicks on HUD buttons work without activating us | | | |
| M-10 | Tray title timer and icon states, dark/light menu bar | glyph legible in both; `mm:ss` updates every second; no flicker | | | |
| M-11 | Autostart LaunchAgent + `--background` | app launches hidden at login; single-instance redirects a second launch; deep link opens the meeting | | | |
| M-12 | Sleep/wake during a recording | after a 2 min sleep: streams re-prime, no duplicate segments, `notes` records the gap | | | |
| M-13 | Diarization on a real 30 min meeting | completes within timeout; cluster count plausible (±1 of real speakers); names reconcile with AX roster | | | |
| M-14 | Signing & Hardened Runtime | notarised build launches on a clean Mac; sidecars run (`disable-library-validation` requirement confirmed or removed) | | | |
| M-15 | `meetings-mcp` from Claude Desktop | `--check` ok; `list_meetings` and `get_frame` return in Claude; image renders | | | |
| M-16 | Disk-full behaviour | with a small APFS volume as storage root: snapshots pause at 2 GiB, recording stops at 200 MiB with "Saved what fit", folder is valid | | | |

## Observer tuning (feeds M-4, M-5, M-6)

`macos-meeting-observer` was written without a live Teams build; every Teams string it uses is in `native/meeting-observer/teams-adapter.json` and marked UNVERIFIED in `native/meeting-observer/README.md`. Run these first and fix the adapter before ticking M-4 to M-6. `OBS` below is `apps/desktop/binaries/macos-meeting-observer-aarch64-apple-darwin` and `ADP` is `apps/desktop/binaries/teams-adapter.json`.

| # | Step | Pass criterion / what to record | Date | macOS / Teams | Notes |
| --- | --- | --- | --- | --- | --- |
| O-0 | First build: `scripts/build-native.sh` | observer compiles without errors (fix and commit any compile issues; it was written on Linux); `$OBS --version` prints `0.1.0` | | | |
| O-1 | `$OBS --probe` with Teams closed, then open (main window only) | `hello` then `apps:[]`; with Teams open, one `apps` entry `com.microsoft.teams2` with the WebView helper pid(s) in `helper_pids` (compare `pgrep -fl "Microsoft Teams"`); `windows.call_window:null`, main window classed `main`. Record the main window title(s) for each rail item | | | |
| O-2 | `$OBS --probe` in the pre-join lobby, in the call, with the call minimised (compact view), with a 1:1 chat popped out, and while sharing the screen | record the exact titles, layers and sizes from `all[]`; update `main_prefixes`, `compact_titles`, `toolbar` in the adapter until: lobby behaviour is noted (it is expected to look like a call), call → `call` with the right `meeting_name`, compact → `compact`, chat pop-out → `chat_popout`, sharing → `sharing:"local"` | | | |
| O-3 | Screen Recording denied for the terminal: `$OBS --probe` in a call | one `error{code:"cgwindow_no_titles"}`; `call_window` is the largest window with `title:null`; `sharing:"unknown"` | | | |
| O-4 | Accessibility denied: `$OBS --once` in a call | one `error{code:"permission_denied","permission":"accessibility"}`, `ax_status{available:false,reason:"not_trusted"}`, `roster{participants:[],available:false}`, no crash; `apps`/`windows` still correct. With `--prompt` the system prompt appears | | | |
| O-5 | Accessibility granted, Accessibility Inspector and VoiceOver **off**: `$OBS --dump-ax --dump-out /tmp/ax-gallery.ndjson` in a gallery-view call | the dump contains an `AXWebArea` and the participant names (M-6). Record which pid has the web area, the tile role, and the attribute holding `Name, muted` / `Name, speaking` | | | |
| O-6 | Same with the People pane open (`/tmp/ax-people.ndjson`) and while a known person talks (`/tmp/ax-speaking.ndjson`) | record the roster container role/description and row role/description; whether the `, speaking` suffix changes without focusing the tile. Update `tile_roles`, `state_suffixes`, `gallery_markers`, `roster_markers`, `self_markers` | | | |
| O-7 | `$OBS --once --adapter $ADP` in the call after the adapter edits; then run the observer in serve mode for 5 minutes (`$OBS --adapter $ADP \| tee /tmp/observer.ndjson`) | `roster.participants` matches the People pane (self excluded); `active_speaker` follows the talker within 1 s (M-5); `ax_status` does not flap; `top -pid <observer pid>` stays under ~2 % CPU. If CPU is higher, record node counts (`truncated`) and lower `--ax-max-nodes` | | | |
| O-8 | stdin commands and shutdown on a running observer | `ax off` → `ax_status{reason:"disabled"}`; `ax on` → roster back; `windows now` / `roster now` re-send; `dump` writes `ax_node` lines to stderr only; closing stdin, `kill -TERM` and Ctrl-C each exit 0 | | | |
| O-9 | Fixture | an anonymised `/tmp/ax-gallery.ndjson` checked in as `crates/mt-capture/tests/fixtures/ax-dump-teams-26.json`; observer events recorded in O-7 used to refresh `teams-call-10min.observer.json` | | | |
