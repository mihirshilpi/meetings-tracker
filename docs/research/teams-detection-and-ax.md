# Microsoft Teams (new Teams, macOS): detection, windows, and the Accessibility tree

Research note for `mt-capture` (DESIGN.md §3.2 "Speaker names (Accessibility)" and §6 "Auto-start recording when a Zoom/Teams/Meet window appears"). Written 2026-10-31 from web sources; nothing here was run against a live Teams build. Items marked **UNVERIFIED** need a probe on the Mac before code depends on them (a probe script is in §7).

Short version:

1. New Teams on macOS is `com.microsoft.teams2`, app bundle `Microsoft Teams.app` (earlier `Microsoft Teams (work or school).app`), main executable/process `MSTeams`. Audio and web content live in a helper, `Microsoft Teams WebView.app` (`com.microsoft.teams2.helper`), which hosts the **Microsoft Edge Framework** (Chromium / WebView2), not Electron.
2. The dependable, permission-free, local "meeting started / ended" signal is **CoreAudio process input** (`kAudioHardwarePropertyProcessObjectList` + `kAudioProcessPropertyIsRunningInput`, macOS 14+), mapped from the helper PID to the outermost `.app` bundle. This is what Hyprnote, side-huddle, Granola ("microphone is in use"), Hedy, Heizen and (per its own engineers) Notion use. Windows and window titles are a confirmation signal, not the primary one.
3. Teams' meeting window is a second NSWindow whose title is the meeting subject, usually with a ` | Microsoft Teams` suffix; the main window is titled `Microsoft Teams` (or starts with `Chat`, `Calendar`, `Activity`, `Calls`, ...). Minimising the meeting leaves a small "compact view" window that cannot be turned off (MS Q&A, 2025-10 to 2026-09). Exact new-Teams-on-Mac title strings are **UNVERIFIED**.
4. The AX tree of Teams is a Chromium web tree (`AXWebArea` under the window). It is only populated while an assistive client is present; set `AXManualAccessibility` and `AXEnhancedUserInterface` to `true` on the application element first, and expect flakiness (Microsoft Tech Community and Apple forum threads, 2024).
5. The roster is exposed as a tree view ("Attendees, Tree view, In this meeting"); participant tiles carry names with state suffixes such as `, muted` / `, speaking` (side-huddle strips exactly these). Whether the **active speaker** is reliably readable from AX is **UNVERIFIED**; side-huddle fell back to pixel analysis of the tile border. Plan for AX-names + visual/diarization fallback.
6. A legitimate local-only alternative for in-meeting state is Teams' **third-party app API**: a WebSocket on `ws://localhost:8124` giving `isInMeeting`, `isMuted`, `isSharing`, etc. (user must enable Settings > Privacy > Manage API; no roster/speaker data). Graph/webhooks are out of scope.

---

## 1. Identity: bundle IDs, app names, processes, architecture

| Item | Value | Source |
| --- | --- | --- |
| Bundle ID, new Teams | `com.microsoft.teams2` (also used by the 2023 "work preview" app) | [handsontek MDM note](https://m365admin.handsontek.net/?p=8408), [Pitt KB](https://services.pitt.edu/TDClient/44/HSITServices/KB/ArticleDet?ID=3541) |
| Bundle ID, classic Teams | `com.microsoft.teams` | same |
| App bundle name | `Microsoft Teams (work or school).app` → renamed `Microsoft Teams.app` (2024). Classic became `Microsoft Teams classic.app` | handsontek above; [UTA OIT, 2024-04-11](https://websites.uta.edu/oit/2024/04/11/microsoft-teams-for-mac-new-teams-app-gets-name-change) |
| Main process name | `MSTeams` (classic: `Teams`) | [Obsidian meeting-detector plugin](https://community.obsidian.md/plugins/meeting-detector) uses `pgrep -x MSTeams` / `pgrep -x Teams`; side-huddle matches `n == "msteams"` ([apps.rs](https://docs.rs/crate/side-huddle/latest/source/src/apps.rs)) |
| Helper app | `Contents/Helpers/Microsoft Teams WebView.app`, executable `Microsoft Teams WebView`, bundle ID `com.microsoft.teams2.helper`, Team ID `UBF8T346G9` | [Talos TALOS-2024-1990](https://www.talosintelligence.com/vulnerability_reports/TALOS-2024-1990) (codesign output quoted there) |
| Rendering engine | Helper `dlopen`s `../Frameworks/Microsoft Edge Framework.framework/Versions/122.0.2365.103/Microsoft Edge Framework` and calls `ChromeMain` → Chromium/Edge WebView2, not Electron | Talos report above; [Petri, 2023](https://petri.com/microsoft-teams-for-mac-client/) ("shedding ... Electron ... in favor of ... WebView2") |
| Other helper bundle IDs (sandbox containers) | `com.microsoft.teams2.launcher`, `com.microsoft.teams2.notificationcenter`, `com.microsoft.teams2.respawn` | Pitt KB |
| Containers / data | `~/Library/Containers/com.microsoft.teams2/Data/Library/Application Support/Microsoft/MSTeams/` ; group container `~/Library/Group Containers/UBF8T346G9.com.microsoft.teams` | Pitt KB; [MS Learn prerequisites](https://learn.microsoft.com/en-us/microsoftteams/teams-client-mac-install-prerequisites) |
| Helper entitlements | `com.apple.security.cs.allow-jit`, `com.apple.security.cs.disable-library-validation`, `com.apple.security.personal-information.location`; Hardened Runtime | Talos |

Consequences for us:

- Match on **bundle ID prefix** `com.microsoft.teams` (covers `teams2`, `teams2.helper`, classic). side-huddle does `b.contains("com.microsoft.teams")`; Hyprnote lists both `com.microsoft.teams2` and `com.microsoft.teams` in `MEETING_APP_BUNDLES` ([platform.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/meeting_ax/platform.rs)).
- The microphone is opened by the **WebView helper**, not by `MSTeams`. side-huddle's comment: "Teams 2.x routes audio through worker-helper processes that own no CGWindowList windows" ([window.rs 0.1.0](https://docs.rs/crate/side-huddle/0.1.0/source/src/platform/darwin/window.rs)). So a PID that is running input will often not own any window; resolve it to the outermost `.app` before matching (Hyprnote `find_outermost_app`, [list/macos.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/list/macos.rs)).
- **UNVERIFIED**: whether `kAudioProcessPropertyBundleID` for the helper returns `com.microsoft.teams2.helper` or `com.microsoft.teams2`. Either is covered by the prefix match.
- Windows and AX are owned by `MSTeams` (the app process) and its helper. `CGWindowOwnerName` is `Microsoft Teams` (side-huddle's `cg_window_owner`: `if lower.contains("teams") { return "Microsoft Teams".into(); }`). **UNVERIFIED** whether the owner name is exactly `Microsoft Teams` on current builds.

## 2. Distinguishing a call/meeting window from the main window

What is documented or observed:

- Teams opens a **second window** for a call. The Keyboard Maestro thread ([29191](https://forum.keyboardmaestro.com/t/checking-the-meeting-status-of-microsoft-teams/29191)) proposes counting windows ("Teams opens two windows during a call") or counting windows whose title contains `| Microsoft Teams`.
- The call window's title is **the meeting name**, not a fixed string: "The window title is not unique, but the name of the meeting" ([KM 28843](https://forum.keyboardmaestro.com/t/identify-microsoft-teams-call-window/28843)). The same poster looked for the red **Leave** button instead, "but for some reason that is not always reliable".
- A long-lived Windows AutoHotkey script (tdalon, [gist](https://gist.github.com/tdalon/d376a2ac395a41c5453904222cbcb529)) normalises titles with `StrReplace(Title," \| Microsoft Teams","")`, excludes popped-out 1:1 chats (titles of the form `Name, Firstname`), excludes `^Microsoft Teams Call in progress*` (the call-monitor/compact window on Windows), excludes the main window by ID, then confirms a meeting by finding a **Leave** button and rejects windows with a **Resume** button (on-hold call). This is Windows; treat the Mac strings as **UNVERIFIED** but expect the same structure since the UI is the same web app.
- side-huddle's macOS `find_meeting_window` ([speaker.rs](https://docs.rs/crate/side-huddle/latest/source/src/platform/darwin/speaker.rs)) treats a Teams window as a meeting window when: layer 0, owner contains "microsoft teams", bounds ≥ 200×200, title non-empty, title is not exactly `Microsoft Teams`, and title does **not start with** any of: `Calendar`, `Chat`, `Activity`, `Calls`, `OneDrive`, `Teams NRC`, `Viva`, `Engage`, `Copilot`. (That list is the set of main-window titles they saw: the main window is titled after the selected rail item.) Its `find_primary_window` also skips tiny permanent windows: "(1×1 NRC stubs, toolbar strips, etc.) that apps such as Teams keep around permanently" and anything with area < 10,000 px.
- Hyprnote does not use titles at all for Teams. It validates a Teams native window as an active call if the AX tree has an enabled, visible `AXButton`/`AXMenuItem`/`AXPopUpButton` whose label is `hang up` (native) or `leave` (browser), or if the tree contains any of `leave`, `meeting controls`, `calling controls`, `meeting chat` ([node.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/meeting_ax/node.rs)). Meeting-control labels it recognises for Teams: `hang up`, `mute microphone`, `unmute microphone`, `turn camera on`, `turn camera off`.
- **Compact / minimised call view.** Since late 2025, minimising the meeting window leaves a small "compact view" window; Microsoft moderators confirmed "no available setting to disable this feature" (MS Q&A, 2025-10-07, reconfirmed 2026-07-09 and 2026-09-02, [link](https://learn.microsoft.com/en-us/answers/questions/5572130/how-to-disable-meeting-compact-view)). Roadmap 557179 "Minimized meeting window enhancements" (Mac, GA April 2026) adds an expanded layout (up to four videos) and a compact layout with no video, with raise-hand and reactions ([handsontek](https://m365admin.handsontek.net/microsoft-teams-minimized-meeting-window-enhancements/)). **UNVERIFIED**: its window title on Mac (on Windows the legacy monitor was titled `Microsoft Teams Call in progress`). Treat it as "meeting still active" evidence, never as "meeting ended".
- Pre-join (lobby/"Join now") screen: side-huddle notes "Teams pre-join titles are indistinguishable from in-meeting titles by window name alone" ([detect.rs](https://docs.rs/crate/side-huddle/0.2.1/source/src/platform/darwin/detect.rs)). Zoom additionally opens the mic in pre-join; **UNVERIFIED** whether Teams' pre-join preview opens the mic (it shows a mic level meter, so assume yes). Use a sustain timer (see §3.6) and, if AX is available, the presence of `Leave`/`Hang up` rather than `Join now`.
- Pop-out shared content opens yet another window (Microsoft "pop out shared content" feature, 2020+). Count windows ≥ 2 as "in call" only in combination with the audio signal.

Practical rule set for `TeamsAdapter::classify_window(title, bounds)`:

```text
is_main      = title == "Microsoft Teams" || title starts_with one of
               {Chat, Calendar, Activity, Calls, OneDrive, Teams NRC, Viva, Engage, Copilot, Apps}
is_stub      = width*height < 10_000 || width < 200 || height < 200
is_chat_pop  = title matches /^[^,|]+, [^,|]+( \| Microsoft Teams)?$/   # "Lastname, Firstname" popped-out chat
is_meeting   = !is_main && !is_stub && !is_chat_pop && title != ""
meeting_name = title.strip_suffix(" | Microsoft Teams")
```

Everything in that table beyond the side-huddle skip list is **UNVERIFIED** on current new Teams for Mac; verify with the probe in §7 and keep the lists in a config file, not in code.

## 3. Detecting meeting start and end locally

### 3.1 CoreAudio process objects (primary signal, no permission needed)

macOS 14 added process-level audio objects: `kAudioHardwarePropertyProcessObjectList` on the system object lists `AudioObjectID`s, each of which answers `kAudioProcessPropertyPID`, `kAudioProcessPropertyBundleID`, `kAudioProcessPropertyIsRunningInput` and `kAudioProcessPropertyIsRunningOutput` ([Apple: kAudioProcessPropertyIsRunningInput](https://developer.apple.com/documentation/coreaudio/kaudioprocesspropertyisrunninginput), [kAudioHardwarePropertyProcessObjectList](https://developer.apple.com/documentation/coreaudio/kaudiohardwarepropertyprocessobjectlist); `kAudioProcessPropertyPID` is macOS 14.0+ per [Apple forum thread 798884](https://developer.apple.com/forums/thread/798884)). No TCC permission is needed to read them; side-huddle's README says "Detection alone requires no permissions" ([README](https://docs.rs/crate/side-huddle/latest/source/README.md)).

Pattern (as side-huddle's `platform/darwin/detect.rs` does it; Rust with raw CoreAudio FFI, e.g. `objc2-core-audio` or `coreaudio-sys`):

```rust
use core_foundation_sys::string::CFStringRef;
// from <CoreAudio/AudioHardware.h>
const K_SYSTEM_OBJECT: u32 = 1;                       // kAudioObjectSystemObject
const K_SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob"); // kAudioObjectPropertyScopeGlobal
const K_ELEMENT_MAIN: u32 = 0;                        // kAudioObjectPropertyElementMain
const K_PROCESS_OBJECT_LIST: u32 = u32::from_be_bytes(*b"prs#"); // kAudioHardwarePropertyProcessObjectList
const K_PROC_PID: u32 = u32::from_be_bytes(*b"ppid");            // kAudioProcessPropertyPID
const K_PROC_BUNDLE_ID: u32 = u32::from_be_bytes(*b"pbid");      // kAudioProcessPropertyBundleID
const K_PROC_IS_RUNNING_INPUT: u32 = u32::from_be_bytes(*b"pirn"); // kAudioProcessPropertyIsRunningInput

#[repr(C)] struct AudioObjectPropertyAddress { selector: u32, scope: u32, element: u32 }
extern "C" {
    fn AudioObjectGetPropertyDataSize(id: u32, addr: *const AudioObjectPropertyAddress,
        qsize: u32, qdata: *const u8, out_size: *mut u32) -> i32;
    fn AudioObjectGetPropertyData(id: u32, addr: *const AudioObjectPropertyAddress,
        qsize: u32, qdata: *const u8, io_size: *mut u32, out: *mut u8) -> i32;
}

fn addr(selector: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { selector, scope: K_SCOPE_GLOBAL, element: K_ELEMENT_MAIN }
}

/// Returns (pid, bundle_id) for every process whose input stream is running.
pub fn processes_running_input() -> Vec<(i32, Option<String>)> {
    unsafe {
        let a = addr(K_PROCESS_OBJECT_LIST);
        let mut size = 0u32;
        if AudioObjectGetPropertyDataSize(K_SYSTEM_OBJECT, &a, 0, std::ptr::null(), &mut size) != 0 || size == 0 {
            return vec![];
        }
        let mut ids = vec![0u32; (size / 4) as usize];
        AudioObjectGetPropertyData(K_SYSTEM_OBJECT, &a, 0, std::ptr::null(), &mut size, ids.as_mut_ptr() as *mut u8);
        ids.truncate((size / 4) as usize);

        ids.into_iter().filter_map(|obj| {
            let mut running = 0u32; let mut sz = 4u32;
            AudioObjectGetPropertyData(obj, &addr(K_PROC_IS_RUNNING_INPUT), 0, std::ptr::null(), &mut sz, &mut running as *mut u32 as *mut u8);
            if running == 0 { return None; }
            let mut pid = 0i32; let mut sz = 4u32;
            AudioObjectGetPropertyData(obj, &addr(K_PROC_PID), 0, std::ptr::null(), &mut sz, &mut pid as *mut i32 as *mut u8);
            let mut cf: CFStringRef = std::ptr::null(); let mut sz = std::mem::size_of::<CFStringRef>() as u32;
            let bid = if AudioObjectGetPropertyData(obj, &addr(K_PROC_BUNDLE_ID), 0, std::ptr::null(), &mut sz, &mut cf as *mut _ as *mut u8) == 0 && !cf.is_null() {
                Some(cfstring_to_string(cf) /* then CFRelease: create rule */)
            } else { None };
            Some((pid, bid))
        }).collect()
    }
}
```

(The four-char codes above are the standard ones from `AudioHardware.h`; **UNVERIFIED** that I have transcribed every code correctly: generate them with `bindgen`/`objc2-core-audio` rather than hand-typing.)

Then resolve PID → app the way Hyprnote does ([list/macos.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/list/macos.rs)): `NSRunningApplication.runningApplicationWithProcessIdentifier(pid)` → `bundleURL` → walk parents and keep the **outermost** path that is an `.app` bundle → read that bundle's `CFBundleIdentifier`/name. That maps `Microsoft Teams.app/Contents/Helpers/Microsoft Teams WebView.app` to `com.microsoft.teams2`. Fallback: `sysinfo` exe path, then `pid:<n>`.

Instead of polling the object list you can register `AudioObjectAddPropertyListener` on the default input device's `kAudioDevicePropertyDeviceIsRunningSomewhere` (Hyprnote: listener on `DEVICE_IS_RUNNING_SOMEWHERE` plus a listener on `kAudioHardwarePropertyDefaultInputDevice`, with a 1 s polling fallback and a 500 ms debounce; [mic/macos/mod.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/mic/macos/mod.rs), [state.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/mic/macos/state.rs)). When it flips to running, enumerate process objects once to learn *who*.

Caveats: an AirPods/Bluetooth device switch flips the default input device (re-register listener); Teams' pre-join preview may hold the mic before the user has joined (**UNVERIFIED**); Teams keeps the mic open while muted (muting is in software), so "mic running" ≈ "in a call", which is what we want.

### 3.2 Window watcher (confirmation + end detection)

`CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID)` gives `kCGWindowOwnerPID`, `kCGWindowOwnerName`, `kCGWindowName`, `kCGWindowLayer`, `kCGWindowBounds`, `kCGWindowNumber`. Note: `kCGWindowName` is only populated when the caller has **Screen Recording** permission (macOS 10.15+), which this app has anyway for the audio tap and snapshots. No Accessibility permission is needed for this path.

side-huddle's approach ([window_watcher.rs](https://docs.rs/crate/side-huddle/latest/source/src/platform/darwin/window_watcher.rs)): after audio says "meeting", poll every 3 s for the largest layer-0 window of the owner (area ≥ 10,000 px); once found, remember `kCGWindowNumber` and poll `window_exists(id)` to detect the end. With §2's classification we can do better: pick the window that is not the main window and strip ` | Microsoft Teams` to get the meeting title for `meeting.json`.

### 3.3 Accessibility evidence (optional, needs Accessibility permission)

If we already hold the AX permission for speaker names, Hyprnote's rule is a strong confirmation: walk the Teams window tree (depth cap 32, node cap 4000, `AXUIElementSetMessagingTimeout(0.6)`) and look for an enabled, positively-sized button labelled `Hang up` / `Leave` (titles, descriptions, help), or static texts `meeting controls` / `calling controls` / `meeting chat` ([meeting_ax.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/meeting_ax.rs), node.rs). Hyprnote runs AX in a dedicated thread because "Accessibility IPC is synchronous and can stall for minutes on large browser trees" ([ax_worker.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/plugins/detect/src/ax_worker.rs)). Do the same: never call AX from the audio or UI thread.

### 3.4 Teams third-party app API (local WebSocket, optional)

Teams desktop (Windows and Mac, new Teams) can expose a local WebSocket for Stream Deck-style controllers. User enables it under Settings > Privacy > Third-party app API > **Manage API** > **Enable API**; if greyed out an admin disabled it ([Microsoft support, ms.date 2026-03-04](https://support.microsoft.com/en-US/teams/calls-devices/connect-to-third-party-devices-in-microsoft-teams)). Community documentation ([svrooij/teams-monitor](https://github.com/svrooij/teams-monitor), [lafe/Teams2Mqtt](https://github.com/lafe/Teams2Mqtt), [Raycast extension](https://raycast.com/sven/microsoft-teams-calling)):

```text
ws://localhost:8124?token=<api token>&protocol-version=2.0.0&manufacturer=<m>&device=<d>&app=<a>&app-version=<v>
```

Teams pushes `meetingUpdate` messages with `meetingState: { isMuted, isVideoOn, isHandRaised, isInMeeting, isRecordingOn, isBackgroundBlurred, isSharing, hasUnreadMessages }` and `meetingPermissions: { canToggleMute, canToggleVideo, canToggleHand, canToggleBlur, canLeave, canReact, canToggleShareTray, canToggleChat, canStopSharing, canPair }`. Pairing: send any command during a meeting, user sees "Allow / Block new connection request", Teams replies `{"tokenRefresh": "..."}` with the token to persist. `isInMeeting` is exactly our start/end edge, and `isSharing` is useful for the screen-snapshot picker. It carries **no roster or speaker data**, requires a per-user opt-in, and is 100% local, so it fits "local only". Treat it as an optional Settings toggle ("Connect to Teams' device API"), not a requirement. **UNVERIFIED**: that the port is 8124 on the Mac build and that `isInMeeting` covers 1:1 calls.

### 3.5 Log files (not recommended)

Classic Teams wrote `~/Library/Application Support/Microsoft/Teams/logs.txt` with `eventData: s::;m::1;a::1` on join and `a::3` on leave ([mre/teams-call](https://github.com/mre/teams-call)). New Teams logs live inside the sandbox container and are collected via Help > Collect support files (`MSTeams Diagnostics Log <date>` on the Desktop/Downloads); the useful media/signalling logs are encrypted for Microsoft Support, only the "Weblogs" are plain text ([MS Learn log-files](https://learn.microsoft.com/en-us/microsoftteams/log-files)). **UNVERIFIED** whether new Teams writes a readable per-call event to disk. Do not build on this.

### 3.6 Suggested state machine (what the others converged on)

```text
IDLE  --(mic running by com.microsoft.teams*)-->  CANDIDATE(t0)
CANDIDATE --(still running after SUSTAIN)-->       MEETING   (side-huddle: 2 s; Hyprnote: 15 s default before notifying; Granola/Hedy: prompt immediately)
CANDIDATE --(mic stops before SUSTAIN)-->          IDLE
MEETING --(mic stopped for END_GRACE and no meeting window)--> ENDED (side-huddle: 20 s; Heizen: ~60 s; Hedy asks the user)
MEETING --(meeting window gone, mic still on)-->  keep MEETING (compact view may have replaced it)
```

Also emit `title` from the window watcher when it appears (side-huddle's `MeetingUpdated`), and keep a 10-minute per-app cooldown after the user dismisses a prompt (Hyprnote `COOLDOWN_DURATION`). Zoom and the browser adapters share the machine; only the identity function differs.

## 4. The Accessibility tree of Teams on macOS

### 4.1 It is a Chromium web tree, and it is lazy

Because the UI is web content in Edge WebView2, the tree under each `AXWindow` is `AXGroup`s down to an `AXWebArea`, inside which roles are the Chromium macOS mappings of ARIA roles (`AXButton`, `AXStaticText`, `AXGroup`, `AXList`/`AXOutline` (`tree`), `AXRow`/`AXOutlineRow` (`treeitem`), `AXMenuItem`, `AXImage`, `AXCheckBox`...). Accessible names from `aria-label` surface mainly as `AXDescription` (and sometimes `AXTitle`), ARIA `role=img` labels as `AXDescription`, text nodes as `AXValue` of `AXStaticText`. Hyprnote reads `role, role_desc, title, desc, help, placeholder_value, value, id, enabled, url, frame, children/visible_children` per node and matches labels across title/description/help, which is the right approach: never key on a single attribute.

Chromium only builds the platform tree when it believes an assistive technology is present. Evidence:

- Microsoft Tech Community thread "enable Accessibility Tree on macOS in the new Teams (work or school)" (godbout, 2024-01-17; soyunagi 2024-09-03): queries "only work while Accessibility Inspector is open ... With the inspector closed, queries stop returning UI content even though VoiceOver can still access that content" ([thread](https://techcommunity.microsoft.com/discussions/teamsdeveloper/enable-accessibility-tree-on-macos-in-the-new-teams-work-or-school/4033014/replies/4235542)). No Microsoft answer.
- Apple Developer Forums 756895: Outlook and Teams "don't react to manually set attributes" `AXManualAccessibility` / `AXEnhancedUserInterface` but expose elements when VoiceOver or Accessibility Inspector runs ([thread](https://developer.apple.com/forums/thread/756895)).
- Chromium, 2024-01-23 (bug 1509023, "[Mac A11y Sonoma] Refine a11y detection and enablement on macOS Sonoma"): Chrome watches VoiceOver via KVO, debounces `AXEnhancedUserInterface` updates with a timer, and "When we receive an accessibilityRole request, and VoiceOver is not active, turn on ui::kAXModeBasic (kNativeAPIs + kWebContents)" ([commit](https://chromium.googlesource.com/chromium/src/+/34d5b59a67da7b0ea1a3eb90835467eb63e7262e)). Chrome's PWA shim does the same: on `AXEnhancedUserInterface = true` it schedules "screen reader complete mode" after a 2 s delay ([app_shim_application.mm](https://chromium.googlesource.com/chromium/src/+/2bc725966889546e84e88330b39dc7f4e9697da1/chrome/app_shim/app_shim_application.mm)).
- Electron (irrelevant to new Teams' engine but the same Chromium mechanism) documents `AXManualAccessibility` for third-party tools: `AXUIElementSetAttributeValue(axApp, "AXManualAccessibility" as CFString, true as CFTypeRef)` ([Electron accessibility docs](https://electronjs.org/docs/latest/tutorial/accessibility)).

So, in order:

1. `AXIsProcessTrustedWithOptions` → prompt for Accessibility.
2. `app = AXUIElementCreateApplication(pid_of_MSTeams)`; also create one for the helper PID (**UNVERIFIED** which process answers for the web content; try both and keep whichever returns an `AXWebArea`).
3. `AXUIElementSetAttributeValue(app, "AXEnhancedUserInterface", kCFBooleanTrue)` and `AXUIElementSetAttributeValue(app, "AXManualAccessibility", kCFBooleanTrue)`; ignore errors. side-huddle sets `AXEnhancedUserInterface` before every walk.
4. Wait ≥ 2 s, then read `AXWindows` and request `AXRole` on a few nodes (that request itself is what flips Chromium into `kAXModeBasic`).
5. Re-assert the attributes periodically (every walk is fine); the Tech Community report suggests the tree can go stale when the external client stops asking.
6. `AXUIElementSetMessagingTimeout(app, 0.6)`; cap depth (32) and node count (4000); above 64 children fall back to `AXVisibleChildren` (Hyprnote).

Rust: `objc2-application-services` 0.3.x exposes `AXUIElement::new_application(pid)`, `copy_attribute_value`, `set_attribute_value`, `copy_attribute_names`, `set_messaging_timeout` (features `AXUIElement`, `HIServices`, `AXError`, `libc`; all `unsafe`) ([docs.rs](https://docs.rs/objc2-application-services/latest/objc2_application_services/struct.AXUIElement.html)). Hyprnote uses `cidre` wrappers plus `macos_accessibility_client::accessibility::application_is_trusted()`.

### 4.2 What Microsoft documents about names in the meeting UI

Microsoft's screen-reader guides (written for JAWS/NVDA on Windows, same web UI) quote these announcements ([Use a screen reader to manage Teams meetings](https://support.microsoft.com/en-US/accessibility/teams/use-a-screen-reader-to-manage-microsoft-teams-meetings), [join a meeting](https://support.microsoft.com/en-US/accessibility/teams/use-a-screen-reader-to-join-a-meeting-in-microsoft-teams)):

- `Show participants, button` (People pane toggle); the roster is `Attendees, Tree view, In this meeting.` ("where you hear each participant's name and status"); Down arrow moves between participants, Shift+F10 opens the per-participant context menu (hence side-huddle's `, Context menu` suffix).
- `Call controls region` (landmark for the toolbar), `More actions, menu button`, `Show conversation`, `Close right pane`, `Mute all`, `Spotlight, Highlight this video for everyone in the meeting` followed by the participant's name, `Gallery`.
- Microsoft does **not** document the exact accessible name of a participant **video tile** nor a "speaking" announcement. **UNVERIFIED**.

Empirical strings from code that ran against Teams on macOS: side-huddle's `strip_ax_state_suffixes` removes, in order, `, muted`, `, unmuted`, `, speaking`, `, not speaking`, `, Context menu` from the text it finds under each tile; it found tiles as `AXMenuItem` elements (odd, but consistent with Teams rendering tiles inside a `role=menu`-like container so the per-tile "..." menu works) and names in descendant `AXStaticText` values, falling back to `AXTitle`/`AXDescription`. So the shape to expect is roughly:

```text
AXWindow "Weekly sync | Microsoft Teams"
  AXGroup ... AXWebArea
    AXGroup (role description "region", AXDescription "Call controls")  AXButton "Mute microphone" / "Hang up" / "Show participants" ...
    AXGroup (gallery)
      AXMenuItem  AXDescription ≈ "Priya Natarajan, muted"            ← tile; name + state suffix
        AXStaticText AXValue "Priya Natarajan"
      AXMenuItem  AXDescription ≈ "Jon Doe, speaking" / "Jon Doe, unmuted"
    AXOutline "Attendees" (People pane, only when open)
      AXRow/AXOutlineRow  AXDescription ≈ "Jon Doe, Organizer, Muted" ...
```

Everything in that sketch except the suffix list and the Microsoft-quoted strings is **UNVERIFIED**; the probe in §7 dumps the real tree.

### 4.3 Can we read the active speaker from AX?

Evidence is mixed:

- The `, speaking` / `, not speaking` suffixes exist in tile names (side-huddle). If Teams updates that accessible name live, polling tile descriptions once a second gives speaker names directly. **UNVERIFIED** how quickly/whether the name changes; ARIA live updates to `aria-label` do propagate to `AXDescription` in Chromium, but Teams may only set it on focus/hover.
- side-huddle, after mapping tiles to names via AX, did **not** trust AX for speaking state and instead screenshots each tile (`CGWindowListCreateImage`) every 100 ms and detects the coloured speaking border: a pixel counts as coloured if max(RGB) − min(RGB) > 35 and max > 40; a tile is "speaking" if ≥ 2% of its 8 px border is coloured, or ≥ 200 pixels changed vs the previous frame. That is a strong hint that AX alone was not reliable for them.
- Hyprnote reads no roster or speaker state from Teams at all; its `AxNode` has no participant fields, and it relies on diarization.
- Microsoft's own "Active speaker view" (roadmap 116009, GA March 2023) exists as a layout but there is no documented accessible announcement for it.

Recommendation for `mt-capture`:

1. Primary: AX poll (1 Hz) of tile names; parse `^(?P<name>.+?)(, (muted|unmuted|speaking|not speaking|Context menu))*$`; emit `(ts, name)` when a tile says `speaking`. Also harvest the **participant list** (names without state) for `meeting.json.participants` even if speaking never shows up.
2. Fallback A (visual): if the AX names come with `AXPosition`/`AXSize`, sample the tile border colour from the ScreenCaptureKit frames we already capture for snapshots (we have Screen Recording permission); use side-huddle's thresholds as the starting point.
3. Fallback B: diarization cluster labels (already in the design), with names assigned later from the AX participant list.
4. Make the Teams adapter data-driven: regexes, skip-lists and attribute preferences in a TOML so a Teams UI update is a config change.

### 4.4 Permissions and failure modes

- Accessibility (TCC `kTCCServiceAccessibility`) is needed for any `AXUIElement*` call on another app; Screen Recording is needed for `kCGWindowName` and for tile screenshots. Both are already in DESIGN.md §4.
- Expect `kAXErrorCannotComplete` / timeouts on large trees (the People pane and chat add thousands of nodes). Keep the messaging timeout short, cap the walk, and run it on its own thread (Hyprnote).
- Expect an empty `AXWebArea` until the enablement attributes have been set and a couple of seconds have passed; re-assert them on every poll.
- Expect Teams to drop/rebuild the tree when switching layouts (gallery ↔ speaker ↔ together), when the compact view replaces the window, and when controls auto-hide (Hyprnote notes Zoom "drops most of its accessibility tree ... while its controls auto-hide"; assume similar for Teams).

## 5. How other local Mac meeting-notes apps detect a Teams meeting

| App | Start signal | End signal | Source |
| --- | --- | --- | --- |
| Granola | "By detecting that your microphone is in use, Granola will prompt you to take notes"; calendar is optional (ad-hoc calls within 15 min of an event inherit its name) | Not documented; notes generated "when the meeting ends" | [docs.granola.ai notifications](https://docs.granola.ai/help-center/taking-notes/notifications), [Teams blog](https://granola.ai/blog/granola-microsoft-teams-bot-free-notes) |
| Hyprnote (open source, Tauri/Rust) | CoreAudio `DeviceIsRunningSomewhere` listener + process-object enumeration → outermost `.app` bundle; 500 ms debounce; app allow/ignore lists; default 15 s "mic active" threshold before the notification; 10 min cooldown; optional AX validation (`Hang up`/`Leave`) and screen-share sampling | `MicStopped` event; AX re-check | crates linked in §3 |
| Hedy | "watches which application is currently using your microphone" (Zoom, Teams, Webex, FaceTime); captures "from the beginning of the call" | "When a watched app stops using your microphone during a session, Hedy asks whether the meeting is over" | [hedy.ai help](https://hedy.ai/help/automatic-meeting-detection/) |
| Heizen Meets | "microphone activity plus app, window, or meeting-URL signals"; a browser alone does not count | grace period, then auto-stop ~1 min after confirmed close, else a "Meeting ended" reminder | [docs.heizen.work](https://docs.heizen.work/meets/automatic-meeting-detection/index.md) |
| MacWhisper | "Automatic Meeting Notifications" for Teams, Zoom, Slack, Chrome, Safari, Discord, ...; requires Screen Recording + Microphone (so likely window/title + mic); FaceTime unsupported "due to macOS privacy restrictions"; direct-download build only | "Meeting Ended Notification", stop is manual | [docs.macwhisper.com](https://docs.macwhisper.com/article/30-record-meetings) |
| Notion AI Meeting Notes | Notion engineers on HN (2025): "we merely detect when a meeting app is using your microphone"; "mic is on" plus a process-name match, locally; support's "network port analysis" claim was retracted | not stated | [HN thread](https://hn.svelte.dev/item/44594790) |
| Krisp | Changelog shows calendar matching and call-start notifications (Krisp is itself the virtual audio device, so it sees the call directly); recording is user-started; the "Note taker" bot joins meetings | n/a | [Krisp changelog](https://mac.softpedia.com/progChangelog/Krisp-Changelog-142852.html), [launchnotes](https://krisp.launchnotes.io/announcements/ann_CUiEGnbhwQ5YU) |
| side-huddle (Rust/Go/Python lib, 2026) | CoreAudio `IsRunningInput` polled every 300 ms, bundle/process match, 2 s sustain | 20 s grace on mic off; CG window watcher on the call window | [docs.rs](https://docs.rs/crate/side-huddle/latest/source/src/monitor.rs) |
| Obsidian Meeting Detector | `pgrep -x MSTeams` / `pgrep -x Teams` / `pgrep -x zoom.us`; browser tabs via `osascript` | process exit | [plugin page](https://community.obsidian.md/plugins/meeting-detector) |
| meeting-status-py / meeting-detection | `lsof` for STUN ports 3478–3481 or ESTABLISHED connections to meeting domains; browser tab URLs (`teams.microsoft.com/_#/meet/`, `teams.live.com/v2/`) | connections close | [PyPI](https://pypi.org/project/meeting-status-py/) |

Consensus: **mic-in-use by a known bundle** is the start signal; **mic released for N seconds** (plus optional window-gone) is the end signal; windows/AX refine the title and confirm; nobody relies on titles alone for Teams. The process-name-only approach (`pgrep MSTeams`) is wrong for Teams because `MSTeams` runs whenever the app is open.

## 6. What to build (Teams adapter checklist)

1. `mt-capture::detect::coreaudio`: process-object enumeration + `DeviceIsRunningSomewhere` listener; PID → outermost `.app` → bundle ID; emits `MicStarted{bundle, pid, name}` / `MicStopped`. Bundle match: `starts_with("com.microsoft.teams")`, `us.zoom.xos`, browsers (then title/URL check), `com.apple.FaceTime`.
2. `mt-capture::detect::windows`: CGWindowList poll (3 s) for owner PID family (MSTeams + helpers); classify per §2; emit `MeetingTitle`, `WindowGone`.
3. `mt-capture::names::teams`: AX worker thread; enablement attributes; find `AXWebArea`; collect tile nodes (`AXMenuItem`, `AXGroup`, `AXButton` with role description containing "video"?) and roster rows; regex-strip states; emit `(ts, Vec<Participant{name, speaking, muted}>)`; optional visual speaking fallback.
4. Optional `mt-capture::detect::teams_ws`: Teams local API client (`ws://localhost:8124`), off by default.
5. Config file `adapters/teams.toml` with: bundle prefixes, main-window title prefixes, title suffix, state suffixes, control labels (`Hang up`, `Leave`, `Mute microphone`, ...), poll intervals.

## 7. Probe before coding (run on the Mac with Teams in a test call)

```bash
# 1. who is holding the mic (no permissions needed) -- Swift one-liner via `swift probe_mic.swift`
cat > /tmp/probe_mic.swift <<'SW'
import CoreAudio, AppKit
func u32(_ s: String) -> UInt32 { s.utf8.reduce(0) { $0 << 8 | UInt32($1) } }
var addr = AudioObjectPropertyAddress(mSelector: u32("prs#"), mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
var size: UInt32 = 0
AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size)
var ids = [AudioObjectID](repeating: 0, count: Int(size) / 4)
AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &ids)
for id in ids {
  var a = AudioObjectPropertyAddress(mSelector: u32("pirn"), mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
  var run: UInt32 = 0; var s = UInt32(4); AudioObjectGetPropertyData(id, &a, 0, nil, &s, &run)
  a.mSelector = u32("ppid"); var pid: pid_t = 0; s = 4; AudioObjectGetPropertyData(id, &a, 0, nil, &s, &pid)
  a.mSelector = u32("pbid"); var bid: Unmanaged<CFString>? = nil; s = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
  AudioObjectGetPropertyData(id, &a, 0, nil, &s, &bid)
  let app = NSRunningApplication(processIdentifier: pid)
  print(run == 1 ? "INPUT " : "      ", pid, bid?.takeRetainedValue() as String? ?? "-", app?.bundleURL?.path ?? "-")
}
SW
swift /tmp/probe_mic.swift

# 2. windows of the Teams family (needs Screen Recording for names)
swift -e 'import CoreGraphics; let l = CGWindowListCopyWindowInfo([.optionOnScreenOnly,.excludeDesktopElements], kCGNullWindowID) as! [[String:Any]]; for w in l where (w["kCGWindowOwnerName"] as? String ?? "").contains("Teams") { print(w["kCGWindowLayer"]!, w["kCGWindowOwnerPID"]!, w["kCGWindowBounds"]!, w["kCGWindowName"] ?? "(no title)") }'

# 3. AX dump (needs Accessibility). Set the two attributes, wait, dump roles/titles/descriptions/values to depth 40.
#    Use Xcode's Accessibility Inspector first to see whether tiles are AXMenuItem/AXGroup and what the
#    description says while someone speaks, then write the dumper with objc2-application-services.
```

Record: the exact title strings of the main, meeting, compact and pop-out windows; which PID answers AX for web content; the tile element role and its description while speaking/muted; whether the description updates without focus; the roster row descriptions. Then fill in the UNVERIFIED cells above.

## 8. Sources

Primary / vendor: Apple CoreAudio [kAudioProcessPropertyIsRunningInput](https://developer.apple.com/documentation/coreaudio/kaudioprocesspropertyisrunninginput), [kAudioHardwarePropertyProcessObjectList](https://developer.apple.com/documentation/coreaudio/kaudiohardwarepropertyprocessobjectlist), [Apple forum 798884 (PID from AudioObjectID, macOS 14+)](https://developer.apple.com/forums/thread/798884), [Apple forum 756895 (Teams/Outlook AX only with VoiceOver/Inspector)](https://developer.apple.com/forums/thread/756895); Microsoft [Teams for Mac prerequisites](https://learn.microsoft.com/en-us/microsoftteams/teams-client-mac-install-prerequisites), [Teams log files](https://learn.microsoft.com/en-us/microsoftteams/log-files), [screen reader: manage meetings](https://support.microsoft.com/en-US/accessibility/teams/use-a-screen-reader-to-manage-microsoft-teams-meetings), [screen reader: join a meeting](https://support.microsoft.com/en-US/accessibility/teams/use-a-screen-reader-to-join-a-meeting-in-microsoft-teams), [third-party devices / Manage API](https://support.microsoft.com/en-US/teams/calls-devices/connect-to-third-party-devices-in-microsoft-teams), [MS Q&A compact view](https://learn.microsoft.com/en-us/answers/questions/5572130/how-to-disable-meeting-compact-view), [Tech Community AX tree thread](https://techcommunity.microsoft.com/discussions/teamsdeveloper/enable-accessibility-tree-on-macos-in-the-new-teams-work-or-school/4033014/replies/4235542); Chromium [Sonoma a11y detection commit](https://chromium.googlesource.com/chromium/src/+/34d5b59a67da7b0ea1a3eb90835467eb63e7262e), [app_shim_application.mm](https://chromium.googlesource.com/chromium/src/+/2bc725966889546e84e88330b39dc7f4e9697da1/chrome/app_shim/app_shim_application.mm); Electron [accessibility docs](https://electronjs.org/docs/latest/tutorial/accessibility); Cisco Talos [TALOS-2024-1990](https://www.talosintelligence.com/vulnerability_reports/TALOS-2024-1990).

Code: side-huddle 0.2.1 ([lib.rs](https://docs.rs/side-huddle/latest/src/side_huddle/lib.rs.html), [apps.rs](https://docs.rs/crate/side-huddle/latest/source/src/apps.rs), [monitor.rs](https://docs.rs/crate/side-huddle/latest/source/src/monitor.rs), [darwin/detect.rs](https://docs.rs/crate/side-huddle/0.2.1/source/src/platform/darwin/detect.rs), [darwin/window.rs](https://docs.rs/crate/side-huddle/latest/source/src/platform/darwin/window.rs), [darwin/window_watcher.rs](https://docs.rs/crate/side-huddle/latest/source/src/platform/darwin/window_watcher.rs), [darwin/speaker.rs](https://docs.rs/crate/side-huddle/latest/source/src/platform/darwin/speaker.rs)); Hyprnote/anarlog ([crates/detect/src/meeting_ax.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/meeting_ax.rs), [meeting_ax/platform.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/meeting_ax/platform.rs), [meeting_ax/node.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/meeting_ax/node.rs), [list/macos.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/list/macos.rs), [mic/macos/mod.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/crates/detect/src/mic/macos/mod.rs), [plugins/detect/src/mic_usage_tracker.rs](https://raw.githubusercontent.com/fastrepl/anarlog/main/plugins/detect/src/mic_usage_tracker.rs)); [objc2-application-services AXUIElement](https://docs.rs/objc2-application-services/latest/objc2_application_services/struct.AXUIElement.html); [mre/teams-call](https://github.com/mre/teams-call); [svrooij/teams-monitor](https://github.com/svrooij/teams-monitor); [lafe/Teams2Mqtt](https://github.com/lafe/Teams2Mqtt); [tdalon AHK gist](https://gist.github.com/tdalon/d376a2ac395a41c5453904222cbcb529).

Products: [Granola notifications](https://docs.granola.ai/help-center/taking-notes/notifications), [Granola Teams blog](https://granola.ai/blog/granola-microsoft-teams-bot-free-notes), [Hedy](https://hedy.ai/help/automatic-meeting-detection/), [Heizen](https://docs.heizen.work/meets/automatic-meeting-detection/index.md), [MacWhisper](https://docs.macwhisper.com/article/30-record-meetings), [Notion HN thread](https://hn.svelte.dev/item/44594790), [Krisp changelog](https://mac.softpedia.com/progChangelog/Krisp-Changelog-142852.html), [Obsidian Meeting Detector](https://community.obsidian.md/plugins/meeting-detector), [meeting-status-py](https://pypi.org/project/meeting-status-py/), Keyboard Maestro forum [29191](https://forum.keyboardmaestro.com/t/checking-the-meeting-status-of-microsoft-teams/29191), [28843](https://forum.keyboardmaestro.com/t/identify-microsoft-teams-call-window/28843), [handsontek: minimized meeting window](https://m365admin.handsontek.net/microsoft-teams-minimized-meeting-window-enhancements/), [handsontek: bundle IDs](https://m365admin.handsontek.net/?p=8408), [Pitt KB paths](https://services.pitt.edu/TDClient/44/HSITServices/KB/ArticleDet?ID=3541).
