# Meeting detection

How the app decides that a call started, which call it is, and that it ended. Written with the
`detection-reliability` branch (December 2026). Code: `crates/mt-capture/src/detector.rs` (state machine),
`crates/mt-capture/src/adapters.rs` (one detector per app), `apps/desktop/src-tauri/src/detection.rs` (what the app
does with the outputs), `crates/mt-core/src/calendar.rs` (calendar matching),
`native/meeting-observer` and `native/calendar` (the Swift helpers).

## Signals

The detector never trusts one signal. It reads four, each from its own source:

| Signal | Source | Says |
| --- | --- | --- |
| App running | observer `apps` (NSWorkspace, every 1 s) | the meeting app or browser is running, with its helper pids |
| App holds the microphone | mic listener (Core Audio, per pid) | which processes capture audio |
| Call window | observer `windows` (Teams, classified in the helper) or `app_windows` (other apps, classified in Rust by title) | pre-join screen, call window, compact view, presenting toolbar |
| Call buttons | observer `call_controls` (Accessibility walk of the Teams call window) | Leave, Join now, Resume, Stop sharing |

Window titles need the Screen Recording permission; call buttons need Accessibility. Without titles the helper
falls back to "the largest window is the call" for Teams and the detector uses the microphone alone with a longer
dwell. Without Accessibility the buttons are unknown and everything else still works.

## State machine

Six states, the same for every app:

```
Idle -> Candidate -> Detected -> InCall -> Cooldown -> Idle
                        |                     ^
                        v                     |
                     Ignored  ---------------- (re-prompt after 10 min of the same long call)
```

- **Idle -> Candidate**: the app holds the microphone. A window alone never starts anything.
- **Candidate -> Detected**: the microphone is held and a call window is up for 3 s (`DETECT_DWELL_CONFIRMED_MS`);
  or, when the observer cannot classify windows, the microphone alone for 10 s (`DETECT_DWELL_MIC_ONLY_MS`). The
  pre-join screen ("Meeting join | ..." title, or a Join now button) is not a call window: the call is reported
  when the user actually joins.
- **Detected**: the app prompts, records or only logs, by the per-app policy (below). The prompt dismisses itself
  after 20 s.
- **InCall**: a recording is attached. The call goes on while there is *evidence*: the app holds the microphone,
  or a window with the call's own title is up, or the compact view or presenting toolbar is up. Muting, sharing
  the screen (Teams hides Leave and the call window) and a popped-out chat do not end it.
- **End**: evidence gone for 1 s (`CALL_END_CONFIRM_MS`; 3 s for browser calls) ends the call. The recording stops
  at once, with no countdown. The app quitting ends it without the wait, once two `apps` events or 5 s confirm
  the quit (a restarted helper can list nothing for a moment).
- **Cooldown (60 s, `RESUME_WINDOW_MS`)**: the microphone coming back for the same meeting re-joins the same
  recording, so a false end costs nothing but a short gap. Coming back through the pre-join screen waits for the
  call itself. Another meeting's title in that time is a new call with a new recording.
- **Back-to-back meetings without a gap**: when the pre-join screen of a *different* meeting opens during a call
  and the user joins it, the detector ends the first call and reports the second in the same step; the app
  finishes the first recording and starts the second, in that order.
- **Title lock**: a call keeps the title it got. Only a missing title is filled in, or the call's own window (by
  window id) being renamed is followed. A larger Teams window (a chat) no longer renames the meeting.
- **Sleep / wake**: a gap in the 1 s tick restarts the dwell and confirm timers, so a wake never ends or starts a
  call on stale timing.
- **Device changes**: a short microphone release is covered by the window evidence and by the confirm time.

## Apps

One detector per app, stepped together by `DetectorSet`. While one of them prompts or records, the others wait and
are brought up to date when it lets go, so only one call is live at a time. A second app's call that is still
running when the first ends is reported then.

| App | Processes | Microphone rule | Call window |
| --- | --- | --- | --- |
| Microsoft Teams | `com.microsoft.teams*` | its pids, or any holder while a call window is up | classified by the helper; title from the window |
| Zoom | `us.zoom.xos` | its pids (enough alone, after the 10 s dwell) | title starts "Zoom Meeting" / "Zoom Webinar"; "zoom share ..." windows mean presenting |
| Slack huddles | `com.tinyspeck.slackmacgap` | its pids (enough alone, after the 10 s dwell) | title starts "Huddle" |
| Google Meet | Chrome, Safari, Edge, Arc | the browser's pids **and** a Meet tab | title "Meet - <code or name>" |

Browser specifics: a browser holding the microphone with no Meet tab is never a call. Once a Meet call is seen in
a window, that window stays the call window while the browser holds the microphone, whatever tab is in front; the
call ends 3 s after the browser lets go of the microphone. Safari captures through a WebKit process outside its
bundle, so for Safari any microphone holder counts while its Meet tab is up.

Privacy: for apps other than Teams the helper passes on a window title only when it looks like a call of that app.
Every other title (what is open in the browser, Slack channels) is withheld inside the helper. No Accessibility
walk is done on these apps, and the diagnostic Accessibility dump is limited to Teams.

## Preferences (Settings > General)

- Per app: **Record automatically / Ask / Never**. Defaults: Teams records automatically; Zoom, Meet and Slack
  ask (their rules are not yet verified on live calls, see below).
- **Ignore calls shorter than** N seconds (default 15, up to 600): a recording that ended because the call ended,
  ran shorter than this and was never resumed is deleted.
- **Only record calendar meetings automatically**: with this on, a call that does not match a calendar event with
  confidence is asked about instead of recorded.

## Titles, calendar and participants

- The title comes from the call window, cleaned (no "| Microsoft Teams", no "Meeting join |", no addresses or
  generic titles). Precedence when stored: a title the user typed > calendar > window. A user-edited title is
  never overwritten.
- Calendar: `macos-calendar-events` (EventKit) lists the events around the start time. `best_match` takes events
  from 10 min before their start to 5 min after their end, skips all-day, cancelled and declined ones, and ranks
  by title similarity, then a join link of the same app, then closeness to the start. A match is *confident* when
  the titles are the same, or it is the only candidate and has the app's join link, or it has the link, clearly
  leads, and the window title is related to it or names an invitee. Only a confident match sets the title; any
  match is stored with its confidence and reason in `meeting.json` (`calendar`).
- Calendar access is optional (Settings > Permissions). Without it nothing changes and nothing prompts.
- Participants seen in the call (Accessibility roster) are stored as before. Calendar invitees are stored
  separately inside the calendar link as expected attendees and shown as an "Invited" line; they are not mixed
  into who actually spoke. Roster labels that are not people ("Shared content view", "In this meeting, 4 total",
  status words) are dropped.
- Series: a recurring event's series id is stored on the meeting and indexed (`meetings.series_id`), and the
  detail view knows how many recordings share it. This is the filing by event and series; there is no separate
  folder UI for it yet.

## Diagnostics

Every change of a detector's signals is appended as one JSON line to
`~/Library/Application Support/MeetingsTracker/diagnostics/detection-YYYY-MM-DD.ndjson` (UTC day): app, state,
app running, microphone (any / app / pids), window (none / lobby / call), presence, presenting, the four buttons,
title, call id and the input that caused the change. One call is a few dozen lines. This is the file to read when
a start or stop was wrong.

## Failures found in the logs and what was done

| Found | Status |
| --- | --- |
| Recording started in the pre-join lobby | fixed, tested |
| Two back-to-back meetings merged into one recording | fixed (split), tested |
| Meeting titled after a chat window | fixed (title lock), tested |
| Ends reported 32 to 46 s late (a leftover Teams window counted as the call) | fixed (presence by the call's own title), tested |
| 1 s and 22 s "meetings" stored | fixed (minimum length), tested |
| Roster labels stored as participants | fixed, tested |
| Leave button missing while presenting read as "not in a call" | fixed (Stop sharing counts), tested |
| Starts about 60 s late on some calls | not explained from the old logs; the signal timeline now records what is needed |
| Call detected but not recorded when Screen Recording was off (prompt blocked) | unchanged: the app still cannot record without the permission and says so |
| Calls in other apps missed | adapters added; unverified live |

## Not verified on a live call

Nothing here was driven against a real call from this branch (no Teams, Accessibility or Screen Recording access
was used; the evidence was the logs and saved Accessibility dumps, and the tests replay those sequences).

- Teams: the exact button labels ("Join now", "Resume", "Stop sharing") on the current Teams build; hold; the
  compact window while presenting; restart of Teams during a call.
- Zoom: that the meeting window is titled "Zoom Meeting" on the installed version, what the minimised and
  waiting-room windows are called, and whether Zoom keeps the microphone while muted. If the title rule is wrong
  Zoom is still detected by its microphone use after 10 s, without a call window.
- Google Meet: the tab title format per browser, that the lobby (green room) holds the microphone (if so the
  prompt appears in the lobby, which is why Meet defaults to Ask), Arc's window titles, and Meet as an installed
  web app.
- Slack: the huddle window title, and that Slack's microphone use outside huddles (audio clips) is short enough
  for the minimum length to drop it.
- Calendar: matching against the real calendar (the helper was not run with access from this branch).

## Judgment calls

- Teams defaults to record automatically; other apps to ask.
- Minimum call length defaults to 15 s.
- One live call at a time across apps; the first detector to report wins.
- Calendar title only on a confident match; a weak match is stored but changes nothing visible except the
  calendar-only setting treating it as "not a calendar meeting".
- Invitees are kept apart from participants so storage and the MCP meeting shape did not change; `calendar` and
  `series_meetings` are additions.
- The hold-tolerance rule that was sketched earlier was dropped: hold already keeps the microphone or the window.

## Index schema version

Meeting groups own SQLite index schema version 2 (`group_id`, `group_source`, the `groups` table). The calendar
series column of this work (`meetings.series_id` and its index) is version 3. A version 1 file and a version 2
file both upgrade to 3 in place, and migrating again changes nothing
(`version_1_and_version_2_files_upgrade_to_version_3`). On the `detection-reliability` branch alone the series
column is still numbered 2; that numbering must not be merged into main, the combined branch's is the one to keep.
