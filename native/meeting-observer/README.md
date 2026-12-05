# macos-meeting-observer

Single-file Swift 5.9 helper (macOS 14+, Apple Silicon) that watches Microsoft Teams and reports, as NDJSON on stdout:

- which Teams apps run and which helper processes belong to them (`apps`)
- which Teams window is the call window, the main window, the compact view, a pop-out or the "you're presenting" toolbar (`windows`)
- with the Accessibility permission: the participant roster and the active speaker read from Teams' Chromium accessibility tree (`roster`, `active_speaker`, `ax_status`)

It never records anything. Spec: `docs/BACKEND-SPEC.md` §2.2 (helper) and §2.3 (how Rust parses it). Background: `docs/research/teams-detection-and-ax.md`.

Files:

| File | What |
| --- | --- |
| `macos-meeting-observer.swift` | the helper |
| `teams-adapter.json` | Teams string tables. The same values are embedded in the binary (`struct Adapter`); `--adapter <path>` overrides them. Keys missing from the file keep the embedded default. |

Build (done by `scripts/build-native.sh`, which also copies `teams-adapter.json` beside the binary):

```sh
xcrun swiftc -O -target arm64-apple-macosx14.0 native/meeting-observer/macos-meeting-observer.swift \
  -o apps/desktop/binaries/macos-meeting-observer-aarch64-apple-darwin \
  -framework AppKit -framework ApplicationServices -framework CoreGraphics -framework Foundation
```

## CLI

```
macos-meeting-observer
  [--bundle-prefixes com.microsoft.teams]   comma list; default = adapter's bundle_prefixes
  [--self-pid <pid>]                        our app pid; it and its child processes are never listed
  [--apps-interval-ms 1000]                 NSWorkspace reconcile scan (launch/terminate notifications also trigger one)
  [--windows-interval-ms 1000]              CGWindowList poll (0 = off); drops to every 3 s after 60 s with no call window
  [--ax-interval-ms 1000]                   AX walk / active-speaker poll while a call window exists
  [--roster-interval-ms 5000]               roster emitted at most this often (on change)
  [--ax on|off]                             initial AX mode (default on; it only runs once trusted)
  [--ax-timeout-ms 600]                     AXUIElementSetMessagingTimeout
  [--ax-max-depth 32] [--ax-max-nodes 4000]
  [--adapter <path/to/teams-adapter.json>]
  [--prompt]                                show the system Accessibility prompt if not trusted (otherwise never prompts)
  --dump-ax [pid] [--dump-depth 40] [--dump-out <path>]   debug dump, see "Tuning"; exit 0 (1 if not trusted / nothing to dump)
  --probe                                   hello, apps, windows (one each per app); exit 0
  --once                                    --probe plus one AX pass (roster + active_speaker, waits 2 s for Chromium); exit 0
  --version | --help
```

Unknown flags are ignored with a note on stderr. Numeric flags are clamped (intervals >= 250 ms, roster >= 1000 ms).

stdin, one command per line: `ax on`, `ax off`, `windows now` (re-send `windows` even if unchanged), `roster now` (walk now and re-send `roster`), `dump` (AX dump as `ax_node` lines on **stderr**). EOF on stdin, SIGTERM and SIGINT all exit 0.

stdout carries NDJSON only. stderr is free-text diagnostics prefixed `[observer]` (the host logs it).

## Events

Every line has `type`, `v: 1` and `ts` (epoch ms). JSON key order is not stable. `null` is written explicitly for absent optional values.

Startup order in serve mode: `hello`, `apps`, one `windows` per watched app, then `ready`; after that, events on change plus `heartbeat` every 5 s. The Rust supervisor treats `hello` as readiness; `ready` (and other unknown types) map to `ObserverEvent::Unknown`.

```jsonc
{"type":"hello","v":1,"ts":1730370000000,"version":"0.1.0","ax_trusted":true,"screen_recording":true,"bundle_prefixes":["com.microsoft.teams"],"adapter_version":"2026-10-31","ax_enabled":true,"pid":5120}
{"type":"ready","v":1,"ts":1730370000050,"pid":5120}

// Full set of watched apps; on change only. Helper .apps nested inside a watched .app (Teams WebView)
// are not listed as apps; their pids are in helper_pids (every process whose executable is inside the bundle).
{"type":"apps","v":1,"ts":…,"apps":[{"bundle_id":"com.microsoft.teams2","pid":4812,"name":"Microsoft Teams","helper_pids":[4830,4841],"launched_at":1730369000000}]}

// One per watched app (owner_pid = app pid; windows of helper pids are folded in). On change, at most once per interval.
{"type":"windows","v":1,"ts":…,"owner_pid":4812,
 "call_window":{"id":9123,"title":"Weekly sync | Microsoft Teams","meeting_name":"Weekly sync","bounds":{"x":120,"y":80,"w":1440,"h":900},"layer":0,"on_screen":true,"class":"call"},
 "main_window":{"id":9001,"title":"Chat | Microsoft Teams","meeting_name":null,"bounds":{…},"layer":0,"on_screen":true,"class":"main"},
 "compact_window":null,"popout_windows":[],"presenting_toolbar":null,"sharing":"none",
 "all":[{"id":9123,…,"class":"call"},{"id":9001,…,"class":"main"},{"id":9002,"title":null,…,"class":"stub"}]}

// Roster: tiles and People-pane rows merged, deduped by name (case-insensitive); self excluded.
// Emitted when names/roles/availability change, at most once per roster interval. `available` is an extra field:
// false when AX is untrusted, disabled, or produced nothing (participants is then []).
{"type":"roster","v":1,"ts":…,"source":"tiles","participants":[{"name":"Priya Natarajan","muted":true,"speaking":false,"role":null},{"name":"Jon Doe","muted":false,"speaking":true,"role":"Organizer"}],"count":2,"truncated":false,"available":true}
{"type":"roster","v":1,"ts":…,"source":"tiles","participants":[],"count":0,"truncated":false,"available":false}
{"type":"call_controls","v":1,"ts":…,"leave":true,"join":false,"hold":false,"presenting":false}

// Watched apps other than Teams (Zoom, Slack, browsers; 0.3+): their on-screen windows, unclassified, on change.
// A title is passed only when it can be a call of that app (a Zoom meeting or sharing bar, a Slack huddle, a
// Google Meet tab); every other title is null. No Accessibility walk is done for these apps. A `--bundle-prefixes`
// entry ending in `$` matches the bundle id itself and its dotted children only (`com.apple.Safari$`).
{"type":"app_windows","v":1,"ts":…,"owner_pid":40571,"bundle_id":"com.google.Chrome","windows":[{"id":812,"title":"Meet - abc-defg-hij - Google Chrome","bounds":{…},"layer":0,"on_screen":true},{"id":813,"title":null,"bounds":{…},"layer":0,"on_screen":true}]}

// On change only, at most 1 Hz.
{"type":"active_speaker","v":1,"ts":…,"name":"Jon Doe","confidence":"ax_speaking_suffix","available":true}
{"type":"active_speaker","v":1,"ts":…,"name":null,"confidence":"none","available":false}

// AX capability. reason: not_trusted | disabled | empty_tree | no_webarea | timeout | null (when available).
{"type":"ax_status","v":1,"ts":…,"available":false,"reason":"empty_tree","web_area_pid":null}
{"type":"ax_status","v":1,"ts":…,"available":true,"reason":null,"web_area_pid":4812}

// Errors. permission_denied is sent once (again only after trust was regained and lost); others are deduped
// by code and re-sent at most every 60 s.
{"type":"error","v":1,"ts":…,"code":"permission_denied","permission":"accessibility","message":"Accessibility permission is not granted; …"}
{"type":"error","v":1,"ts":…,"code":"cgwindow_no_titles","message":"Window titles are empty (Screen Recording not granted?); …"}
{"type":"error","v":1,"ts":…,"code":"adapter_invalid","message":"adapter field has the wrong type: tile_roles (/path); using the embedded table"}
{"type":"error","v":1,"ts":…,"code":"ax_timeout","message":"AX messaging timed out walking the call window"}

{"type":"heartbeat","v":1,"ts":…,"uptime_ms":5000}

// --dump-ax / `dump` only (depth-first; path is the child-index path from the app element "0")
{"type":"ax_node","v":1,"ts":…,"pid":4812,"depth":7,"path":"0.0.0.1.0.3.2","role":"AXMenuItem","subrole":null,"title":null,"description":"Jon Doe, unmuted","value":null,"help":null,"children":3,"frame":{"x":130,"y":220,"w":420,"h":236}}
```

Difference from BACKEND-SPEC §2.2.2: the Accessibility-missing error is `code:"permission_denied"` with `permission:"accessibility"` (the spec table says `ax_not_trusted`); `ax_status{reason:"not_trusted"}` is sent alongside it as specified. `roster.available`, `hello.ax_enabled`, `hello.pid` and the `ready` line are additions that serde ignores.

### Window classification (§2.2.4, strings from the adapter)

Per window of the app pid or any helper pid, on-screen, desktop elements excluded, evaluated in this order:

1. `toolbar`: layer >= `toolbar.min_layer` (and > 0), h <= `toolbar.max_height`, w >= `toolbar.min_width`
2. `stub`: area < 10 000, or w < 200, or h < 200
3. `unknown`: any other layer != 0, or an empty title while other windows have titles
4. `main`: title == `main_title` or starts with one of `main_prefixes`
5. `chat_popout`: title matches `^[^,|]+, [^,|]+( \| Microsoft Teams)?$`
6. `compact`: area < 320x240x4 and title starts with one of `compact_titles`
7. otherwise a call candidate; the largest by area is `call`, the rest `popout`. `meeting_name` = title minus `title_suffix`.

Without any titles (no Screen Recording): the largest layer-0 window with w >= `call_window_min.w` and h >= `call_window_min.h` is `call` with `title`/`meeting_name` null, and `sharing` is `"unknown"`. `sharing` is `"local"` when a toolbar or a `sharing_indicator` window exists, else `"none"`.

Before rule 1: a window whose title equals a `sharing_indicator_titles` entry (`Sharing Indicator`, seen on Teams 26289) is `sharing_indicator` and never a call candidate. `--classify-windows <file.json>` prints the `windows` event for a JSON list of `{id,title,layer,bounds}` without touching the system (used by `crates/mt-capture/tests/native_helpers.rs`).

Speaking mark: a node whose `AXDOMClassList` contains a `speaking_classes` entry (`vdi-frame-occlusion`) marks the talking participant; the name comes from the nearest labelled ancestor or the text inside the tile (`solveSpeakers`), reported with `confidence:"ax_dom_class"`. `--replay-ax <dump.ndjson>` runs that rule on a saved dump and prints one `replay` line.

`--diagnostics-dir <dir>`: when the first speaker of a call is resolved (`dump_on_first_speaker`), or a call window's tree yields no names for 45 polls, its AX tree is saved once per call to `<dir>/teams-ax-<epoch ms>.ndjson` (`ax_node` lines with `dom_id`, `dom_classes`, `role_description` added; newest five kept) and an `ax_dump{path,reason}` event is sent. See `docs/FIELD-FINDINGS-2026-11-17.md`.

### Roster and active speaker (§2.2.5)

- Setup per pid (app and every helper): `AXUIElementCreateApplication`, set `AXEnhancedUserInterface` and `AXManualAccessibility` to true, messaging timeout, read `AXRole` of each `AXWindows` entry, then wait 2 s before the first walk. Both attributes are re-asserted before every walk.
- Walk root: the AX window of the call window, matched by `_AXUIElementGetWindow` id, then title, then frame (±4 px). If the app pid yields no tiles, helper pids are tried (their whole `AXWindows`). The pid whose subtree contains the first `AXWebArea` is `web_area_pid`.
- Breadth-first, depth <= `--ax-max-depth`, nodes <= `--ax-max-nodes` (then `truncated:true`), `AXVisibleChildren` instead of `AXChildren` above 64 children; 3 messaging timeouts abort the walk.
- Label = first non-empty of `AXDescription`, `AXTitle`, the first descendant `AXStaticText` value (3 levels), `AXHelp`.
- Suffixes are stripped from the right, case-insensitively, longest first: `, muted|unmuted|speaking|not speaking|Context menu|pinned|spotlighted` (roster rows also `, Organizer|Presenter|Attendee`).
- Tile: role in `tile_roles` and the label has at least one state suffix; or the node sits under a container whose label contains a `gallery_markers` entry (then any role in `tile_roles` except `AXButton`). Labels equal to a control label, containing a gallery/roster marker, or longer than 80 chars are ignored. Tiles whose label contains a `self_markers` entry (`(You)`) are excluded.
- People pane: rows (`AXRow`, `AXOutlineRow` or subrole `AXOutlineRow`) under an `AXOutline`/`AXList`/`AXTable` whose description or title contains a `roster_markers` entry.
- Active speaker: the tile with `speaking`; several → the one whose state changed most recently; none → the single unmuted tile if every other tile is muted (`ax_single_unmuted`); else null.
- Degradation: with a call window and 10 consecutive walks finding nothing, `ax_status{available:false}`, an empty `roster{available:false}` and `active_speaker{name:null, available:false}` are sent once and the walk backs off to every 10 s; when tiles come back, `ax_status{available:true}`.
- AX never runs on the main thread: a dedicated serial queue does every AX call.

## UNVERIFIED (nothing here has run against a live Teams build yet)

| Assumption | Where it is used | How to check |
| --- | --- | --- |
| Call window title is `<subject> \| Microsoft Teams`; main window is `Microsoft Teams` or starts with a rail item | classification, `meeting_name` | `--probe` during a call; compare `all[].title` |
| Compact view title (`Microsoft Teams Call in progress` is the Windows string) | `compact` class | minimise the meeting window, `windows now` |
| Presenting toolbar: layer > 0, h <= 120 | `sharing:"local"` | share your screen, `windows now`, read the toolbar's `layer`/`bounds` in `all` |
| Pre-join lobby looks the same as the call window | pre-join counts as `call` (detector still requires the mic) | `--probe` on the lobby |
| The two enablement attributes make Teams' WebView build its tree (Apple forum 756895 says Teams may ignore them) | all AX output | `--dump-ax` with Accessibility Inspector closed and VoiceOver off |
| Which pid answers for web content (MSTeams or the WebView helper) | `web_area_pid` | `--dump-ax` lists nodes per pid; look for `AXWebArea` |
| Tiles are `AXMenuItem`/`AXGroup` with `Name, muted` style descriptions | roster from tiles | `--dump-ax`, search for participant names |
| `, speaking` updates live without focus | `active_speaker` | dump twice while different people talk; or watch `active_speaker` lines |
| Self tile carries `(You)` | self exclusion | find your own tile in the dump |
| People pane is an outline described `Attendees …` / `In this meeting` | roster from the pane | open the People pane, dump |
| `_AXUIElementGetWindow` still exists | window matching (falls back to title/frame) | `window_id` on `AXWindow` lines in the dump |

## Tuning on the Mac with `--dump-ax`

1. Grant Accessibility to the terminal you run from (System Settings > Privacy & Security > Accessibility), or run with `--prompt` once.
2. Join a test call with at least two other people, gallery view, People pane closed.
3. `apps/desktop/binaries/macos-meeting-observer-aarch64-apple-darwin --dump-ax --dump-out /tmp/ax-gallery.ndjson` (no pid = every watched app pid and helper pid). Repeat with the People pane open (`/tmp/ax-people.ndjson`), while someone else talks (`/tmp/ax-speaking.ndjson`), and with your mic muted/unmuted.
4. Find the tiles: `jq -c 'select(.description != null and (.description|test("muted|speaking")))|{pid,depth,role,description}' /tmp/ax-gallery.ndjson`. If nothing matches, search for a participant's name: `grep -n 'Priya' /tmp/ax-gallery.ndjson | head`. Note the role and which attribute carries the name and states.
5. Find the containers: look at the ancestors of a tile (`path` is a prefix of the tile's path) for a description to put into `gallery_markers`; for the People pane, find the `AXOutline`/`AXList` and its description for `roster_markers`, and the row role.
6. Edit `teams-adapter.json` (bump `version`), copy it beside the binary, and run `--once --adapter …/teams-adapter.json` during the call: `roster.participants` should list the other participants, `active_speaker` should name whoever talks.
7. Windows: `--probe` in the main window only, in the lobby, in the call, with the call minimised (compact view), with a 1:1 chat popped out, and while sharing your screen. Put any new rail-item titles into `main_prefixes`, the compact title into `compact_titles`, and fix `toolbar` from the toolbar window's `layer`/`bounds`.
8. Save an anonymised gallery dump as `crates/mt-capture/tests/fixtures/ax-dump-teams-26.json` (names replaced) for the parser tests.
9. Record results in `docs/MAC-CHECKLIST.md` (M-4, M-5, M-6, O-1 … O-8).

## Known risks

- Not compiled in CI yet (written on Linux). First Mac build may need small fixes; the code avoids Swift 6 concurrency features and uses classes with serial queues like the other helpers.
- Teams may ignore `AXManualAccessibility`/`AXEnhancedUserInterface`, leaving the tree empty unless VoiceOver or Accessibility Inspector runs. Then the observer degrades to `available:false`; speaker names come from diarization.
- A full walk every second of a big meeting (thousands of nodes) may exceed the 2 % CPU target. Lower `--ax-max-nodes`, raise `--ax-interval-ms`, or narrow the walk once the real tile container is known.
- Gallery-marker matching without a state suffix can pick up non-person labels; the 80-char limit and the control/marker exclusions are the only guards. Prefer state-suffixed tiles once the real labels are known.
- `helper_pids` uses executable paths; a helper whose executable lives outside the bundle is not attributed.
