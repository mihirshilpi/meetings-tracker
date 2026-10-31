# Meeting detection and auto-end reference (from OpenWhispr)

Source snapshot: `/home/claude/reference/openwhispr` (Mihir's fork, 28 files, read-only). Written for the Rust + Tauri 2 "Meetings Tracker" app in `docs/DESIGN.md` (section 6, open question "Auto-start recording when a Zoom/Teams/Meet window appears, or always manual? Default: show a 'Meeting detected, record?' pill"). Everything below is taken from the files listed; where the snapshot is missing a dependency, that is stated explicitly rather than guessed. Anything that is *not* in the snapshot but is useful background is in section 9 and is labelled "unverified".

Files covered

| File | Role |
| --- | --- |
| `src/helpers/meetingProcessDetector.js` | Which meeting apps are running (bundle-id notifications on macOS, process-list polling elsewhere). Context signal only; never prompts by itself. |
| `src/helpers/meetingDetectionEngine.js` | The orchestrator: gates detections, shows the "meeting detected" prompt, queues prompts while recording, tracks the live recording session, arms and feeds the auto-end controller. |
| `src/helpers/meetingAutoEndController.js` | Pure state machine that decides "the meeting is over" from mic ownership, audio energy and process exit. |
| `src/helpers/meetingDetectionPreferencePolicy.js` | Derives the two detector on/off flags from the three saved notification toggles. |
| `src/helpers/meetingTranscriptionLifecycle.js` | Serialises start/stop of a transcription session and stops it when the owning renderer dies or navigates. |

Read for context: `src/helpers/meetingAudioActivityMonitor.js` (RMS activity per channel, feeds auto-end), `resources/macos-mic-listener.swift` (the mic-in-use signal), `resources/macos-screen-keyframes.swift` (the only Teams window heuristics in the snapshot), `src/helpers/audioTapManager.js` (chunk format fed to the activity monitor), `src/helpers/meetingSystemAudioWatchdog.js`.

Not present in the snapshot (gaps, each called out again where it matters):

- `audioActivityDetector` (the module that spawns `macos-mic-listener`, parses its stdout, emits `sustained-audio-detected` and `external-mic-state-changed`, and keeps the `hasPrompted` / dismissal cooldown state). Only its interface, as used by the engine, is known.
- `src/helpers/processListCache.js` (`getProcessList()` used by the initial scan and the polling fallback). Only the match strings it is compared against are known.
- `src/utils/audioUtils.js` (`computePcm16Rms`, `MEETING_MIC_ACTIVITY_RMS`, `MEETING_SYSTEM_ACTIVITY_RMS`) — the numeric energy thresholds are unknown.
- `windowManager` (`showMeetingNotification`, `dismissMeetingNotification`, `notificationPrefs`, `queueMeetingNoteNavigation`, …), `reminderScheduler`, `databaseManager`, and the renderer that receives `meeting-auto-end-requested`. Their behaviour is inferred only from the calls the engine makes.
- **No file in the snapshot inspects window titles, and the string `MSTeams` does not occur anywhere in it.** The Teams call-state inference the task asked for is therefore not something OpenWhispr does; see section 9 for what the snapshot *does* know about Teams and for unverified notes.

---

## 1. The signals, one by one

### 1.1 Running meeting apps (`meetingProcessDetector.js`)

Emits `meeting-process-detected {processKey, appName, detectedAt}` and `meeting-process-ended {processKey, appName}`. `processKey` is one of `zoom | teams | webex | facetime`.

**macOS (primary path): NSWorkspace notifications, no polling.**

```js
const BUNDLE_ID_MAP = {
  "us.zoom.xos": "zoom",
  "com.microsoft.teams": "teams",     // classic Teams
  "com.microsoft.teams2": "teams",    // new Teams
  "com.cisco.webexmeetingsapp": "webex",
  "com.apple.FaceTime": "facetime",
};
const BUNDLE_APP_NAMES = { zoom: "Zoom", teams: "Microsoft Teams", webex: "Webex", facetime: "FaceTime" };
```

It subscribes, through Electron's `systemPreferences.subscribeWorkspaceNotification`, to

- `NSWorkspaceDidLaunchApplicationNotification` → `userInfo.NSApplicationBundleIdentifier` looked up in `BUNDLE_ID_MAP` → `_updateDetection(key, name, true)`
- `NSWorkspaceDidTerminateApplicationNotification` → same lookup → `_updateDetection(key, name, false)`

Both classic and new Teams map to the single key `teams`, and `_updateDetection` is keyed by `processKey` with no refcount, so if both Teams apps are open the first termination notification removes the key even though the other app is still running. (Minor bug worth not copying.)

**Initial scan on start (macOS)**: a one-shot `processListCache.getProcessList()` (module missing from snapshot; returns an array of strings, evidently lower-cased process names or command lines) matched by substring:

```js
{ match: "zoom.us",         processKey: "zoom" },
{ match: "microsoft teams", processKey: "teams" },
{ match: "webex",           processKey: "webex" },
{ match: "facetime",        processKey: "facetime" },
```
`processList.some((p) => p.includes(match))`. Note `"microsoft teams"` with a space: this only matches new Teams if the list contains the `.app` path (`/Applications/Microsoft Teams.app/Contents/MacOS/MSTeams`) or the bundle display name, not the bare executable name `MSTeams`. The snapshot does not show which it is.

**Fallback (Electron API missing) and Windows/Linux**: poll every `POLL_INTERVAL_MS = 30 * 1000` with exact-match image names:

```js
win32: cpthost.exe (zoom), ms-teams_modulehost.exe (teams), webexmeetingsapp.exe (webex)
linux: zoom (zoom), teams (teams)
```
On Windows these are deliberately the *in-call* helper processes (Zoom's `cpthost.exe`, Teams' `ms-teams_modulehost.exe`), which exist only during a call — the one place in the codebase where "running process" approximates "in a call". On macOS the detector only knows the app is open.

**Bookkeeping**

- `detectedProcesses: Map<processKey, {detectedAt}>`, `dismissedProcesses: Set<processKey>`.
- `dismiss(processKey)` suppresses re-detection of that app until it exits (`_updateDetection(false)` clears both sets for the key).
- `start()`/`stop()` use a `_startGeneration` counter so a late async scan from a superseded start is dropped (`_isStale(generation)`).
- `stop()` clears both sets and unsubscribes.
- Single-flight polling via `_polling`.

**How the engine uses it** (`_bindListeners`):

- `meeting-process-detected` → log "Meeting app running (context only)" and `audioActivityDetector.notifyMeetingAppsChanged()`. It never prompts: FaceTime idles in the background, Teams is open all day. It only lets the mic detector attribute device activity to a meeting app.
- `meeting-process-ended` → delete `activeDetections["process:<key>"]`; and if a recording session is live with auto-end armed and `getDetectedProcesses()` is now empty, call `autoEndController.handleMeetingProcessExit({sessionId})` ("Last tracked meeting app exited during recording").

### 1.2 Microphone in use by another process (`macos-mic-listener.swift` + missing `audioActivityDetector`)

The mic-in-use signal is the primary *prompt* trigger and the primary *auto-end* trigger. The Swift helper:

- Build: `swiftc -O macos-mic-listener.swift -o macos-mic-listener -framework CoreAudio -framework Foundation`. Needs no TCC permission (it reads CoreAudio properties, never audio).
- CLI: no args = run forever; `--print-default-input` prints `{"name":"<device name>","id":"<device UID>"}` and exits (used elsewhere to label the mic).
- Two modes, announced first on stdout:
  - `CAPABILITY PID` — macOS 14.2+ **process objects**: `kAudioHardwarePropertyProcessObjectList` on `kAudioObjectSystemObject`, per object `kAudioProcessPropertyPID`, `kAudioProcessPropertyIsRunningInput`, `kAudioProcessPropertyBundleID`. Listeners (`AudioObjectAddPropertyListener`) on the list and on each object's `IsRunningInput`. Lines: `MIC_START <pid>` / `MIC_STOP <pid>`, emitted from a diff of the active set; stops are printed before starts, each group sorted by pid. On entering PID mode it replays `MIC_START` for every pid already capturing.
  - `CAPABILITY AGGREGATE` — fallback for older systems or when the snapshot fails: `kAudioDevicePropertyDeviceIsRunningSomewhere` on every input device (devices with ≥1 input stream per `kAudioDevicePropertyStreamConfiguration`, scope input), plus `kAudioHardwarePropertyDevices` for hot-plug. Lines: `MIC_ACTIVE` / `MIC_INACTIVE` (no attribution).
- `com.apple.CoreSpeech` is excluded from the active set ("CoreSpeech also processes ordinary playback, so it is not evidence of a meeting").
- Heartbeat every **5 s**: PID mode re-reconciles (catches missed listener callbacks); aggregate mode re-checks and every **6th** heartbeat (30 s) retries PID mode (`recoverProcessMonitoring`).
- Each line is `print` + `fflush(stdout)`; errors go to stderr as plain text. `SIGTERM`/`SIGINT` remove all listeners and `exit(0)`.

The Node side that consumes this (`audioActivityDetector`) is missing. From the engine we know its contract:

| Member | Meaning (inferred from engine use) |
| --- | --- |
| `start()` (async) / `stop()` | spawn / kill the helper |
| event `sustained-audio-detected {…}` | "another process has held the mic long enough that this looks like a call" → engine `_handleDetection("audio", "sustained-audio", data)`. The dwell time lives in the missing module. |
| event `external-mic-state-changed {reliable, externalMicActive}` | `reliable` = PID mode and the mic user is not us; `externalMicActive` = some other pid currently has input running. Fed to auto-end. |
| `getExternalMicState()` → `{reliable, externalMicActive}` | snapshot at arm time |
| `notifyMeetingAppsChanged()` | process detector changed; lets the detector attribute aggregate activity to a meeting app |
| `resetPrompt()` | clear `hasPrompted` so the next call prompts again |
| `dismiss()` | user declined: start a dismissal cooldown (duration unknown) |
| `setUserRecording(bool)` | our own renderer has the mic open (dictation or meeting); own usage must not count as "external" |
| `setMicWarmHold(bool)` | our renderer keeps the device open warm; forward-only, no cooldown |

Design intent recorded in the engine comments: own mic usage during meeting mode sets `hasPrompted=true`; a prompt that *times out* is not a decline, so no cooldown starts and "a call starting right after the timeout still prompts"; only an explicit **Dismiss** cools the detector down.

### 1.3 Audio energy on the two recorded channels (`meetingAudioActivityMonitor.js`)

Used only while recording, to tell "quiet" from "live" for auto-end. Input: every PCM chunk of both channels via `engine.recordMeetingAudioChunk(source, buffer)` where `source ∈ {"mic","system"}`.

- Chunk format for `system`: what `macos-audio-tap` writes to stdout — **16-bit little-endian signed mono PCM at 24 000 Hz, 100 ms per chunk = 2400 samples = 4800 bytes** (`spawn(binary, ["--sample-rate","24000","--chunk-ms","100"])`). The tap writes a chunk every period even for digital silence. The `mic` chunk format comes from the renderer (not in snapshot); same `computePcm16Rms` is applied so it is also int16 PCM.
- Per chunk: `pending[source] = computePcm16Rms(buffer) >= threshold`; once true for the current tick the RMS pass is skipped until the tick clears it. Thresholds `MEETING_MIC_ACTIVITY_RMS`, `MEETING_SYSTEM_ACTIVITY_RMS` are in the missing `audioUtils.js`.
- `tick(nowMs)` (every 1 s from the engine): if a chunk crossed the threshold since the last tick, `lastActiveAt = now`. Channel is active while `now - lastActiveAt < tailMs` with

  ```js
  const MIC_ACTIVITY_TAIL_MS = 2_000;
  const SYSTEM_ACTIVITY_TAIL_MS = 1_000;
  ```
  "the system tail only has to bridge the pause between a remote speaker's words, not their sentences."
- Fires `onActivityChanged({micActive, systemActive})` only on change; the engine forwards it as `autoEndController.handleAudioActivity({sessionId, micActive, systemActive})`.
- Activity is judged from sample energy, never from chunk arrival (the Windows loopback helper streams digital zero continuously).

### 1.4 Calendar (for completeness)

`handleCalendarReminder(event)` → `_handleDetection("calendar", event.id, {event, detectedAt})`. Calendar reminders share the whole prompt pipeline. Meetings Tracker has calendar integration as a non-goal, but the "imminent event" lookup is still useful for titling: `_findCalendarEvent()` prefers `reminderScheduler.getActiveMeetingState().activeMeeting`, else the first upcoming event whose start is within `IMMINENT_THRESHOLD_MS = 5 * 60 * 1000` in the future.

### 1.5 Window titles — not used

No module in the snapshot calls `CGWindowListCopyWindowInfo` for meeting purposes or reads `kCGWindowName` / `kAXTitle`. The only `CGWindowListCopyWindowInfo` user is `resources/macos-window-bounds.swift`, which locates the **System Settings** window (`com.apple.systempreferences`) for the onboarding permission overlay and explicitly attributes windows "by owner process, never by owner name". Teams window selection in `macos-screen-keyframes.swift` is by bundle id, layer and size, not title (section 9.1).

---

## 2. Preference gating (`meetingDetectionPreferencePolicy.js`)

```js
function deriveDetectorPreferences({ notificationsEnabled, notifyMeetingDetection, meetingProcessDetection }) {
  const audioDetection = notificationsEnabled === true && notifyMeetingDetection === true;
  return { audioDetection, processDetection: audioDetection && meetingProcessDetection === true };
}
```

Three saved toggles → two detector flags. Both detectors stop when meeting prompts are off; process detection additionally honours its own toggle. The engine starts with `{processDetection:false, audioDetection:false}` because "saved renderer preferences arrive after engine startup", then `setPreferences(prefs)` re-syncs both detectors.

Detector lifetime rules in the engine:

```js
_syncAudioActivityDetector():  start if preferences.audioDetection || _isAutoEndWanted(), else stop
_syncMeetingProcessDetector(): start if preferences.processDetection || _isAutoEndWanted(), else stop
_isAutoEndWanted(): recordingSession?.autoEndEligible === true && recordingSession.systemAudioAvailable === true
```
So while a recording with auto-end is live, both detectors run even if the user turned prompts off ("the process-exit fast path needs the detector even when the user has turned process detection off").

A second, independent gate is the notification prefs on `windowManager.notificationPrefs`: `notificationsEnabled !== false` and `notifyMeetingDetection !== false` (or `notifyCalendarReminders` for calendar detections).

---

## 3. The prompt pipeline (`meetingDetectionEngine.js`)

### 3.1 State held by the engine

| Field | Meaning |
| --- | --- |
| `activeDetections: Map<"source:key", {source,key,data,event?}>` | detections currently shown or queued; dedupes repeat triggers for the same call |
| `_notificationQueue: [{source,key,data}]` | detections that arrived while the user was recording |
| `_userRecording` | our own mic is open (dictation **or** meeting; shared flag) |
| `_postRecordingCooldown` | 2 500 ms timer after our own recording ends, then flush queue |
| `_recordingSession` | the one live meeting recording `{sessionId, autoEndEligible, ownerWebContents, systemAudioAvailable, noteId}` |
| `_meetingModeActive` | a meeting note is open / being recorded; suppresses all prompts |
| `_autoEndActive`, `_autoEndTicker` | controller session armed; 1 s ticker |

Detection ids: `"audio:sustained-audio"`, `"calendar:<eventId>"`, `"process:<processKey>"` (the last only ever deleted, never created — a leftover from when process detection prompted).

### 3.2 `_handleDetection(source, key, data)` — the gate sequence

```
1. source === "audio" && !preferences.audioDetection        → drop ("Audio detection disabled")
2. !_notificationsEnabledFor(source)                        → drop ("Notification disabled by preference")
3. activeDetections.has(id)                                 → drop ("Detection already active")
4. _meetingModeActive                                       → drop ("Suppressing detection — meeting mode already active")
5. _userRecording || _postRecordingCooldown || _recordingSession
                                                            → QUEUE: push to _notificationQueue, mark active
6. else                                                     → mark active, _showPrompt(...)
```

The comment on step 5 is worth keeping: `_userRecording` is shared with dictation, so a dictation ending mid-meeting clears it while the meeting is still live; `_recordingSession` is "the gate that cannot be reset from outside".

### 3.3 `_showPrompt`

```js
const calendarEvent = data?.event ?? this._findCalendarEvent();
const event = calendarEvent ?? placeholderEvent("__detected__");
let variant = "detected";
if (calendarEvent) variant = start_time <= now ? "underway" : "starting";
const joinUrl = source === "calendar" ? getMeetingJoinUrl(calendarEvent) : null;
windowManager.showMeetingNotification({ detectionId, source, key, event, variant, joinUrl });
```

Three card variants: **detected** (mic activity, no calendar match: "New note" placeholder), **starting** (calendar event begins within 5 min), **underway** (calendar event already started). The placeholder event shape:

```json
{ "id": "detected-<epoch ms>", "calendar_id": "__detected__", "summary": "New note",
  "start_time": "<now ISO>", "end_time": "<now+3600000 ISO>", "is_all_day": 0, "status": "confirmed",
  "hangout_link": null, "conference_data": null, "organizer_email": null, "attendees_count": 0 }
```
(`__manual__` / `manual-<ms>` for the hotkey path.)

### 3.4 User responses: `handleNotificationResponse(detectionId, action, options, owner)`

`action ∈ {"start","join","dismiss"}`, else `{success:false, code:"INVALID_REQUEST"}`.

- **dismiss** → `audioActivityDetector.dismiss()` (starts the detector's dismissal cooldown), delete the detection, `dismissMeetingNotification({notifyEngine:false})`.
- **start / join** → single-flight per card (`owner.responsePromise`), pauses the card's auto-dismiss timer (`updateMeetingNotificationPause`) while in flight, then `_startNotification`:
  1. `join` opens the join URL once (`openExternalUrl`, `owner.joinDispatched`).
  2. Resolve or create the note (reuse the user's own note linked to the calendar event; otherwise create in the selected/default destination folder). Error codes: `NOTE_UNAVAILABLE`, `LINKED_NOTE_CHANGED` (with destination context so the card can re-offer folders), `FOLDER_UNAVAILABLE`, `START_FAILED`.
  3. `_meetingModeActive = true` *before* navigation "so a detection arriving meanwhile cannot replace this prompt".
  4. `queueMeetingNoteNavigation(..., {activate: action !== "join"})` — Join leaves the meeting app in front.
  5. On success: `audioActivityDetector.resetPrompt()`, delete detection, dismiss the card.

Card lifecycle events the engine also handles:

- `handleNotificationTimeout()` — card expired unanswered: `activeDetections.clear()`; **no** cooldown ("Expiring unanswered is not a decline").
- `handleDetectionNotificationClosed(detectionId, {flushQueued=true})` — card vanished without a response (compositor kill, load failure, onboarding): release only that detection, then flush the queue.

### 3.5 Queue and cooldown

- `setUserRecording(false)` starts a **2 500 ms** `_postRecordingCooldown`, then `_flushNotificationQueue()`.
- Flush: if `_meetingModeActive` → drop everything; if `_recordingSession` still live → hold; else take the **first** queued entry as the prompt, discard the rest (and remove their `activeDetections` entries so they do not keep suppressing future mic detections).
- `endRecordingSession()` also clears `_meetingModeActive` (so the next call prompts again) and resyncs detectors.

### 3.6 Manual start and calendar join

`startManualMeeting(options)`: if a recording is live, navigate to its note instead of creating another; else if a calendar event is active, `joinCalendarMeeting(id, "hotkey")`; else create a "New note" meeting note and navigate with `trigger:"hotkey"`. `joinCalendarMeeting` reuses the note already linked to the event (`getOwnNoteByCalendarEventId`) or creates one and copies `attendees` into `participants`.

---

## 4. Recording session tracking and arming auto-end

```js
beginRecordingSession({ sessionId, autoEndEligible, ownerWebContents, systemAudioAvailable=false, noteId=null })
setRecordingSystemAudioAvailable(sessionId, available, ownerWebContents)   // system channel came up / went away
endRecordingSession(expectedSessionId)                                     // returns false only if a *different* session is live
recordMeetingAudioChunk(source, buffer)                                    // hot path, both channels
```

Auto-end is wanted only when **both** `autoEndEligible` (renderer decided this is a meeting recording, not dictation) **and** `systemAudioAvailable` (the tap is delivering). Rationale is in the controller header: the system channel is what proves remote voices are still playing; without it the "ownership" path cannot be trusted and the fallback silence rule would stop in-person recordings.

`_activateAutoEnd(sessionId)`:
1. `await _syncAudioActivityDetector()` (starts the mic listener if it was off).
2. Re-check the session is still the same and still wants auto-end.
3. `externalMicState = audioActivityDetector.getExternalMicState()`.
4. `_audioActivityMonitor.reset()`; `controller.beginSession({sessionId, eligible:true, reliable, externalMicActive, micActive, systemActive})`.
5. `_autoEndActive = true`; start the **1 000 ms** ticker (`AUTO_END_TICK_MS`), which each second runs `monitor.tick(now)` first, then `controller.tick()` ("so a fresh activity change reaches the controller before it evaluates its windows").

`_deactivateAutoEnd()`: flag off, stop ticker, `monitor.reset()`, `controller.endSession(sessionId)`.

When the controller decides, `onStop(sessionId, reason)` → `_requestRecordingStop` → `ownerWebContents.send("meeting-auto-end-requested", {sessionId, reason})`. The **renderer** performs the actual stop (and, presumably, shows the "meeting ended" UI); the engine never stops capture itself.

---

## 5. Auto-end state machine (`meetingAutoEndController.js`)

### 5.1 Constants

```js
const SILENCE_WINDOW_MS      = 60_000; // fallback: both channels quiet this long → stop("silence")
const FAST_SILENCE_MS        = 10_000; // fallback after the last meeting app exited → stop("process-exit")
const OWNERSHIP_CONFIRM_MS   =  5_000; // mic release must stay uncontradicted this long → stop("mic-released")
const OWNERSHIP_MIN_ACTIVE_MS = 30_000; // external mic hold shorter than this never arms ownership mode
const TICK_GAP_MS            =  5_000; // tick gap longer than this = machine slept; reset all windows
```

Why 5 s for the release: "a device flap emits MIC_STOP and MIC_START in one reconcile pass, an app rebuilds its input unit when screen share starts, and an app that drops the mic on mute looks identical to one that left the call … the stop is irreversible."
Why 30 s minimum hold: "Siri, a permission prompt, the Sound settings input meter" must not arm the mic-ignoring ownership path on an in-person recording.

### 5.2 Session state

```js
{ sessionId, eligible, mode: "ownership"|"fallback",
  externalMicActive, externalMicActiveSince,
  micActive, systemActive, quietSince, fastArmAt, ownershipQuietSince, stopped }
```

### 5.3 Transitions

```
beginSession:
  ownership = eligible && reliable && externalMicActive
  mode = ownership ? "ownership" : "fallback"; quietSince = now; evaluate()

handleExternalMicState({reliable, externalMicActive}):
  !reliable                → mode="fallback", externalMicActive=false, quietSince=now, fastArmAt=null
  externalMicActive        → mode="ownership", externalMicActive=true, (since=now if newly active), fastArmAt=null
  released while ownership → externalMicActive=false; heldMs = now - since;
                             if heldMs < 30 s → mode="fallback", quietSince=now   (incidental hold)
  then evaluate()

handleAudioActivity({micActive, systemActive}):
  in fallback, any channel becoming active → fastArmAt=null (un-arms the 10 s fast path)
  transition from any-active to both-quiet → quietSince=now
  evaluate()

handleMeetingProcessExit():
  only in fallback → fastArmAt=now; evaluate()

tick(): observeClock(); evaluate()

observeClock() (every input and every tick):
  gap = now - lastSeenAt; if gap > 5 s:
    quietSince=now, fastArmAt=null, ownershipQuietSince=null
    if externalMicActive: externalMicActiveSince=now   (count the hold again from wake)
    else: mode="fallback", externalMicActiveSince=null

evaluate():
  ownership mode:
    externalMicActive || systemActive → ownershipQuietSince=null; return   (contradiction restarts the window)
    ownershipQuietSince ??= now
    now - ownershipQuietSince >= 5 s → stop("mic-released")
  fallback mode:
    micActive || systemActive → return
    window  = fastArmAt ? 10 s : 60 s
    start   = fastArmAt ? max(quietSince, fastArmAt) : quietSince
    now - start >= window → stop(fastArmAt ? "process-exit" : "silence")
```

Diagram:

```
                 reliable && externalMicActive at arm, or MIC_START later
   ┌────────────┐ ───────────────────────────────────────────────────▶ ┌─────────────┐
   │  fallback  │                                                      │  ownership  │
   │            │ ◀─── !reliable, sleep gap w/o mic, hold < 30 s ───── │             │
   └─────┬──────┘                                                      └──────┬──────┘
         │ both channels quiet ≥ 60 s                 mic released AND system quiet ≥ 5 s │
         │ or: last meeting app exited, then quiet ≥ 10 s                                 │
         ▼                                                                               ▼
     stop("silence") / stop("process-exit")                                     stop("mic-released")
```

Key properties:

- In ownership mode the **mic channel is deliberately ignored** ("room noise after the call cannot mask the end"); only the external app's mic ownership and the system channel count.
- A stop is latched (`session.stopped`); `endSession` clears the session. There is no "undo".
- Everything is tick-driven; no timers inside the controller, which is what makes the sleep-gap reset correct.

### 5.4 Stop reasons seen by the renderer

`"mic-released" | "silence" | "process-exit"`, sent as `{sessionId, reason}` on `meeting-auto-end-requested`.

---

## 6. Transcription session lifecycle (`meetingTranscriptionLifecycle.js`)

Framework-agnostic wrapper around `start({sessionId, ownerWebContents, options})` / `stop(sessionId)`:

- One FIFO `operationTail` promise chain: starts and stops never overlap.
- Per session: `state: "queued" → "starting" → "active" → "stopping"`, `startSucceeded`, `stopRequested`, `stopPromise`.
- `startSession` refuses with `{success:false, error:"Operation in progress"}` if any non-stopping session exists or the id is taken; but first it retires any session owned by the **same** `ownerWebContents` (a renderer that reloaded mid-recording "can only mean that").
- A stop requested before start runs cancels the start (`reason:"canceled"`). A stop on an unknown id returns `{success:false, reason:"stale-session"}`. If start never succeeded, stop returns `{success:true}` without calling `stop()`.
- Owner loss = `destroyed`, `render-process-gone`, or a main-frame `did-start-navigation` that is not same-document → `stopSession`.

---

## 7. Timing constants, all in one table

| Constant | Value | Where | Purpose |
| --- | --- | --- | --- |
| `POLL_INTERVAL_MS` | 30 s | processDetector | process-list polling (non-macOS / fallback) |
| mic-listener heartbeat | 5 s | mic-listener.swift | reconcile / aggregate re-check |
| `processRetryHeartbeats` | 6 (= 30 s) | mic-listener.swift | retry PID mode from aggregate mode |
| `AUTO_END_TICK_MS` | 1 s | engine | monitor.tick + controller.tick |
| `MIC_ACTIVITY_TAIL_MS` | 2 s | activityMonitor | mic channel stays active after last loud chunk |
| `SYSTEM_ACTIVITY_TAIL_MS` | 1 s | activityMonitor | system channel tail |
| `OWNERSHIP_CONFIRM_MS` | 5 s | autoEnd | mic release dwell |
| `OWNERSHIP_MIN_ACTIVE_MS` | 30 s | autoEnd | minimum external hold to trust ownership |
| `FAST_SILENCE_MS` | 10 s | autoEnd | quiet window after last meeting app exits |
| `SILENCE_WINDOW_MS` | 60 s | autoEnd | quiet window with no other evidence |
| `TICK_GAP_MS` | 5 s | autoEnd, watchdog | sleep detection |
| post-recording cooldown | 2.5 s | engine | before flushing queued prompts |
| `IMMINENT_THRESHOLD_MS` | 5 min | engine | calendar "starting" variant |
| system-audio chunk | 100 ms @ 24 kHz int16 mono = 4800 B | audioTapManager | unit fed to RMS |
| `STALL_MS` | 6 s | watchdog | no tap chunk → restart (max 3) |
| `GONE_QUIET_MS` | 180 s | watchdog | warn only |
| card auto-dismiss | unknown | windowManager (missing) | `handleNotificationTimeout` |
| sustained-audio dwell | unknown | audioActivityDetector (missing) | before `sustained-audio-detected` |
| dismissal cooldown | unknown | audioActivityDetector (missing) | after Dismiss |

---

## 8. Electron-specific pieces and their Rust equivalents

| Electron / Node | What it does here | Rust (Tauri 2) equivalent |
| --- | --- | --- |
| `systemPreferences.subscribeWorkspaceNotification("NSWorkspaceDidLaunchApplicationNotification" / "...Terminate...")` | app launch/quit by bundle id | `objc2-app-kit`: `NSWorkspace::sharedWorkspace().notificationCenter()` → `addObserverForName:object:queue:usingBlock:` for `NSWorkspaceDidLaunchApplicationNotification` / `NSWorkspaceDidTerminateApplicationNotification`; read `userInfo[NSWorkspaceApplicationKey]` as `NSRunningApplication` and its `bundleIdentifier()`. Must run on a thread with a run loop (main thread, or a dedicated thread running `CFRunLoopRun`). |
| `processListCache.getProcessList()` initial scan | is Zoom/Teams already open | `NSWorkspace::runningApplications()` filtered by `bundleIdentifier` — exact, no string matching. (`sysinfo` crate for a `ps`-style fallback.) |
| `EventEmitter` events between detector / engine | in-process pub/sub | `tokio::sync::broadcast` or `watch` channels; engine is a single `tokio` task owning the state |
| `setInterval(…, 1000)` + `unref()` | 1 s tick | `tokio::time::interval(Duration::from_secs(1))`; keep `observeClock` gap logic for sleep |
| `ownerWebContents.send("meeting-auto-end-requested", {sessionId, reason})` | tell the UI to stop | `app.emit("meeting-auto-end-requested", payload)` (Tauri event) **or** stop capture directly in Rust and emit a "recording ended" event — Rust owns capture, so the renderer round-trip is unnecessary |
| `windowManager.showMeetingNotification(...)` (a separate always-on-top BrowserWindow card) | prompt | a second Tauri `WebviewWindow` (`decorations:false, always_on_top:true, transparent:true, skip_taskbar`) positioned top-centre, i.e. the DESIGN.md "pill"; or `tauri-plugin-notification` with actions as a lower-fidelity option |
| `ownerWebContents` `destroyed` / `render-process-gone` / `did-start-navigation` | owner-loss stop | Tauri `WindowEvent::Destroyed` on the main window; navigation is not a concern when Rust owns the session |
| `child_process.spawn` of `macos-mic-listener`, stdout line parsing | mic-in-use | `tauri::process::Command::new_sidecar("macos-mic-listener")` or `tokio::process::Command`; `BufReader::lines()` on stdout; parse `CAPABILITY PID|AGGREGATE`, `MIC_START <pid>`, `MIC_STOP <pid>`, `MIC_ACTIVE`, `MIC_INACTIVE` |
| `Buffer` + `computePcm16Rms` | energy per chunk | `bytemuck::cast_slice::<u8,i16>` then `sqrt(mean(x²))`; threshold to be tuned (unknown in snapshot) |
| `debugLogger.info(..., "meeting")` | structured logging | `tracing` with `target: "meeting"` |

---

## 9. Microsoft Teams: what the snapshot knows, and what it does not

### 9.1 From the snapshot (verified)

- Bundle ids: `com.microsoft.teams2` (new Teams) and `com.microsoft.teams` (classic). Both map to `processKey: "teams"`, display name "Microsoft Teams".
- Windows in-call helper: `ms-teams_modulehost.exe`. Linux image: `teams`.
- Initial-scan substring: `"microsoft teams"` (lower case, with space).
- `macos-screen-keyframes.swift` picks Teams windows by bundle id (`--bundle-id com.microsoft.teams2,com.microsoft.teams` default), `isOnScreen`, `windowLayer == 0`, and treats **the largest Teams window with frame ≥ 320×240** as the meeting window ("the main chat window is usually behind it or smaller"). While presenting it looks for a Teams window with `windowLayer > 0 && frame.height <= 120 && frame.width >= 200` (the always-on-top sharing toolbar) and captures the display that toolbar intersects; the comment says `TODO: confirm the toolbar's layer and size on a real call`.
- Call start/end is **not** inferred from Teams at all. It is inferred from (a) another process holding the microphone for a sustained time (prompt), (b) that process releasing the mic with the system channel quiet for 5 s (end), (c) all tracked meeting apps quitting plus 10 s of silence (end), (d) 60 s of silence (end).

### 9.2 Not in the snapshot (unverified, to confirm on the Mac before relying on it)

These are background notes, not OpenWhispr behaviour. Verify each with `CGWindowListCopyWindowInfo` / `NSWorkspace.runningApplications` on the dev machine during a real call.

- New Teams ships as `/Applications/Microsoft Teams.app` with executable `Contents/MacOS/MSTeams`, so a bare process-name match would be `MSTeams`; the bundle id is `com.microsoft.teams2`. Classic Teams' executable was `Teams` (`com.microsoft.teams`). Match by bundle id, as OpenWhispr does; do not rely on either name.
- With the PID-mode mic listener, the pid reported in `MIC_START <pid>` can be mapped to a bundle id with `NSRunningApplication(processIdentifier:)` (`objc2-app-kit`) — this is the cleanest "Teams is in a call" signal available without Accessibility, and is what OpenWhispr's missing `audioActivityDetector` presumably does via `notifyMeetingAppsChanged`.
- Window-title heuristics people commonly use for new Teams (to verify): the main window title ends in ` | Microsoft Teams`; a call pops out as a separate window whose title is the meeting subject (or the callee's name for a 1:1), and there is a small "compact" call window while the main window is in front. Titles are localised and change between Teams releases, so treat any title rule as a hint behind the mic-ownership signal, and remember `kCGWindowName` requires Screen Recording permission (which Meetings Tracker needs anyway for the tap and snapshots).
- Zoom's equivalent: the in-meeting window is owned by `us.zoom.xos` and titled "Zoom Meeting" (English). Google Meet in a browser has no process signal at all; mic ownership by `com.google.Chrome` / `com.apple.Safari` plus a tab title matching `Meet - <code>` is the usual approach.

---

## 10. Reuse plan for Rust

### Run unchanged as a sidecar (day one)

- `macos-mic-listener` (compile from `resources/macos-mic-listener.swift`; no permission needed). Protocol is five plain-text line types; trivially parsed. It is the whole "mic in use" signal and already handles the 14.2+ process-object API, the aggregate fallback, CoreSpeech exclusion, heartbeat reconciliation and hot-plug.
- `macos-audio-tap` is already planned as a sidecar (see `audio-capture.md`); the auto-end monitor consumes its stdout chunks as-is (int16 LE mono 24 kHz, 4800 B per 100 ms).

### Port to Rust (`mt-core` or a new `mt-detect` module in `mt-capture`)

1. **Process detector** → `NSWorkspace` observer + `runningApplications` scan; keep the `BUNDLE_ID_MAP`, add `com.google.Chrome`/`com.apple.Safari` as *browser* context (not meeting apps), drop the Windows/Linux tables. Fix the shared `teams` key so two Teams apps are refcounted.
2. **Auto-end controller** → port verbatim (it is 200 lines of pure logic with no I/O; all five constants, both modes, the sleep-gap reset). Keep it as a `struct` with `begin_session / handle_external_mic_state / handle_audio_activity / handle_meeting_process_exit / tick / end_session` and an `on_stop` callback or channel. Write the same table of transitions as unit tests.
3. **Audio activity monitor** → port verbatim; `record_chunk(source, &[i16])` + `tick(now)`; pick thresholds empirically (unknown in snapshot) — start around RMS 300–500 for mic and 150–300 for system on int16 scale and tune.
4. **Detection engine** → port the gate sequence (section 3.2), the queue-while-recording + 2.5 s flush, the `meeting_mode_active` suppression, and the three card variants; drop calendar/notes/folders. Prompt UI is the DESIGN.md pill with **Record / Dismiss** (no Join); Dismiss cools the mic detector down, timeout does not.
5. **The missing `audioActivityDetector`** has to be written fresh: consume the sidecar lines, maintain `external_mic_active` (any pid ≠ our own, in PID mode) and `reliable` (PID mode), attribute pids to bundle ids via `NSRunningApplication`, emit `sustained-audio-detected` after a dwell (suggest 10 s) with a `has_prompted` flag per ownership episode and a dismissal cooldown (suggest 10 min or until the owning pid releases the mic).
6. **Transcription lifecycle** → a small `tokio::sync::Mutex`-guarded state machine; the renderer-reload cases collapse because Rust owns the session. Keep "stop before start cancels the start".

### Decide in Rust what Electron left to the renderer

The engine only *asks* the renderer to stop (`meeting-auto-end-requested`). In Meetings Tracker the Rust side owns capture, so on `on_stop(reason)` it should stop capture, finalise the meeting folder, and emit one event to the UI with `{meeting_id, reason}` for the "Recording ended (mic released)" toast.

### Crates

- `objc2`, `objc2-foundation`, `objc2-app-kit` — `NSWorkspace`, `NSRunningApplication`, notification centre.
- `core-foundation` / `core-graphics` (`CGWindowListCopyWindowInfo`) if window-title hints are added later; `objc2-core-audio` when the mic listener is eventually ported (process objects: `kAudioHardwarePropertyProcessObjectList`, `kAudioProcessPropertyIsRunningInput`, `kAudioProcessPropertyBundleID`).
- `tokio` (`process`, `time`, `sync`), `tauri` 2 sidecar API (`tauri-plugin-shell` `Command::sidecar`), `tauri-plugin-notification` (optional).
- `bytemuck` for PCM views; `tracing` for the `"meeting"` log target; `serde`/`serde_json` for the stop-reason event payload.
