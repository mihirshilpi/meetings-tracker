# Field findings, 2026-11-17: snapshots and speaker names in real Teams meetings

Evidence comes from the installed app (signed "Meetings Tracker Local Signing", built 2026-11-01), its logs in
`~/Library/Logs/MeetingsTracker`, its 35 meeting folders, and macOS crash reports. Teams was 26289.204 (new Teams,
`com.microsoft.teams2`, Edge WebView2 156).

## What the data showed

| | Meetings | With snapshots | With a speaker name from Teams |
| --- | --- | --- | --- |
| 2026-11-02 to 2026-11-17 | 35 | 3 | 0 |

Detection, the call title, microphone and Teams audio all worked, so the Screen Recording and Accessibility grants
were in place and survived (the designated requirement of the installed bundle is the stable local identity).

## 1. Snapshots: the helper crashed at start (fixed)

`macos-screen-keyframes` aborted within a second of every start:

```
Assertion failed: (did_initialize), function CGS_REQUIRE_INIT, file CGInitialization.c, line 44.
  SLSGetDisplaysWithRect <- -[SCContentFilter initWithDesktopIndependentWindow:] <- KeyframeRecorder.captureCurrentTarget()
```

36 crash reports in `~/Library/Logs/DiagnosticReports`. A command-line process has no window-server connection
until it asks for one, and ScreenCaptureKit's *window* filter assumes one. The supervisor restarted the helper three
times and gave up, so the meeting had no snapshots. The three meetings that do have frames are ones where the user
shared their own screen: that path builds a *display* filter, which does not hit the assertion.

Fix: the helper calls `CGMainDisplayID()` on the main thread before anything else. `--selftest` exercises the same
CoreGraphics call off the main thread; `crates/mt-capture/tests/native_helpers.rs` runs it and fails on the old
binary (SIGABRT), passes on the new one.

Also: a capture that keeps failing while the helper is alive (`capture_failed`, `write_failed`) now raises the
"Snapshots unavailable" problem until a frame arrives. It used to be a log line only.

## 2. "Sharing Indicator" was taken for the meeting (fixed)

While the user shares, Teams adds a large layer-0 window titled exactly `Sharing Indicator`. The observer made it
the call window, so the meeting title flipped to "Sharing Indicator" for the length of the share. It is now its own
class (`sharing_indicator`, adapter key `sharing_indicator_titles`), never the call window, and it sets
`sharing: "local"`. The keyframes helper also refuses it as a meeting window. `--classify-windows <file>` runs the
classifier on a JSON window list; the same test file covers it.

Judgment call: only the title was observed, not the window's layer or size, so the rule matches on the title alone
and is applied before every geometry rule.

## 3. Speaker names: the rules looked for label text; Teams marks the speaker with a CSS class (rewritten, not yet seen on a live call)

Every meeting logged `stream down kind=Names reason=empty_tree`. In the observer that reason means: Accessibility is
trusted, the call window was found, an `AXWebArea` was found under it, and no node matched the tile or People-pane
rules. So the enablement attributes work and the web content is reachable; the label rules in `teams-adapter.json`
(`"Name, muted"`, `", speaking"`), written without ever seeing Teams, are what was wrong.

Lead (Mihir): Granola, on the same Mac and the same calls, gets names. Looked at read-only: Granola's bundle has
native modules for reading accessibility trees and one named for monitoring Teams speakers, so Accessibility is the
route that works. Its string tables contain `vdi-frame-occlusion`, which is the class Teams' web client puts on a
participant's tile outline while they talk, plus DOM-identifier fields. Chromium exposes a node's class list as
`AXDOMClassList` and its id as `AXDOMIdentifier`. Nothing of Granola's was copied; the rule below is our own.

What the observer does now (`solveSpeakers`):

- every node of the call window is read with `AXDOMClassList` in the same batched call as before;
- a node carrying a class in `speaking_classes` (`vdi-frame-occlusion`) marks the talking participant's tile;
- the name is taken from that node or its nearest labelled ancestor below the web area ("Name, …" up to the first
  comma), else from the text nodes inside the nearest enclosing ancestors; own tile (`(You)`) is never a speaker;
- `active_speaker` carries `confidence: "ax_dom_class"`; everyone resolved so far stays in the roster for the call;
- a readable tree with nobody talking is normal now, so "no names" is only reported after 45 polls, and polling
  stays at 2 s (not 10 s) while waiting.

Honest limits:

- **Not verified on a live call.** The class name is evidence from another product's strings and from how Teams'
  web client is known to behave; where the name sits relative to the marked node is an assumption. The fixture
  `crates/mt-capture/tests/fixtures/ax-dump-teams-synthetic.ndjson` is hand-built and says so in its first line.
- The roster is "people who have spoken", not "people in the call", until tile rules are written from a real tree.
- If Chromium does not expose the marked element (purely decorative nodes can be pruned), nothing will be found.

So that the next call settles it either way, the observer saves the call window's tree to
`~/Library/Application Support/MeetingsTracker/diagnostics/teams-ax-<epoch ms>.ndjson` (mode 0600, newest five
kept) once per call: when the first speaker is resolved (`first_speaker`, adapter key `dump_on_first_speaker`,
to be turned off once verified) or when 45 polls found nobody (`empty_tree`). The file holds what is on screen in
the meeting window (names, visible captions or chat) and stays local. `--replay-ax <file>` runs the rules on such a
file; replace the synthetic fixture with a sanitised real one. The app raises the `ax_adapter` problem ("Speaker
names from Teams aren't available right now") when a meeting gets no names, instead of numbering speakers silently.

## 4. Speaker separation failed after every meeting (fixed)

`sherpa-onnx-diarize` exited 255 with `Invalid option --num-threads=4`: that flag belongs to the ASR servers. The
diarizer takes `--segmentation.num-threads` and `--embedding.num-threads`. Run by hand with the corrected flags and
the installed models on the 30 s speech fixture it returns `speaker_00` / `speaker_01` segments. A unit test pins
our argv to the option names in the binary's `--help`. This is why transcripts showed "Speaker 1 … 27" (one label
per utterance) instead of a few voices.

## What "snapshots" covers

The helper captures the Teams meeting window, which is where content shared by others appears, and the shared
display while the user presents. It saves a frame when at least 10 % of the picture changes, plus one a minute. It
does not yet know whether anyone is sharing, so a call with only video tiles still gets the once-a-minute frame, and
frames are the whole meeting window rather than the shared content alone. Limiting capture to "someone is sharing"
and cropping to the shared region needs the element Teams uses for shared content, which the saved tree will show.

## Seen, not part of this change

- `sherpa-onnx-online-ws` rejects the Orukeet model (`'window_size' does not exist in the metadata`); the offline
  server takes over, as M-1 anticipated.
- Running the tests on macOS: building the `app` crate copies the real Swift helpers into `target/debug`, over the
  fake helpers the tests need there, and the capture and end-to-end tests then time out. Build the fakes elsewhere:
  `CARGO_TARGET_DIR=$PWD/target/fakes cargo build -p mt-fakes` and `MT_SIDECAR_DIR=$PWD/target/fakes/debug`. (An
  earlier note in this session called the end-to-end failures pre-existing; they were this.)
- `Info.plist` has no usage string for Screen Recording; macOS does not require one for ScreenCaptureKit.

## Addendum: first real call on the new build ("Support bot t/b", 12:31, 12 min, two people)

Stored evidence: the meeting folder `2026-11-17T17-31-21Z-f2cstk`, the log, and the tree the observer saved
(`first_speaker`, 19 s into the call). The system WAV was deleted after processing (`keep_audio` is off), so
nothing below could be re-run on audio.

| Observed | Cause | Change |
| --- | --- | --- |
| 13 captures, 9 of them of the shared display | works | none |
| Name on the last 3 remote lines only | The user presented from 0:25 to 10:35. The name was resolved at 0:19 and again from 10:35; while presenting the walked window had no speaking mark | The observer also walks every other non-main Teams window (the meeting shrinks to a floating window while presenting; minimised windows are in `AXWindows`). One tree is saved per layout (`layout_presenting` / `layout_changed`, at most four per call) |
| 24 speakers for two people | (1) live, a new provisional speaker for every unnamed remote utterance more than 3 s after the last (17 records nobody used afterwards); (2) clustering split one remote voice into 16 clusters, 5 of which labelled lines; (3) unused records were never removed | `UNRESOLVED_RUN_GAP_MS` 3 s -> 120 s; unused records are pruned; when Teams named exactly one remote speaker in the whole meeting, all remote lines are theirs (`attribute_to_sole_named_speaker`, noted in `meeting.json`) |
| "Me" repeats the other person's sentences | No headphones: the microphone hears the speakers, so remote speech is transcribed twice | Mic lines whose word pairs are at least 60 % present in system text within 30 s are moved to `transcript.echo.jsonl` (kept, not deleted) |
| A second, 1-second "Support bot t/b" | Automatic recording started at 17:31:15.51; a click on the menu-bar item (opened while it read "Record Now") landed 0.13 s later and now meant "Stop" | A primary-item click within 2 s of the start is ignored |

Dry run of the new rules on that meeting's stored transcript (`real_meeting_dry_run`, read-only): speakers
24 -> 2 ("Me", "Jennifer McKenney"), all 21 remote lines named, 11 of 48 mic lines identified as echo.

The saved tree is now the fixture `ax-dump-teams-26-call-window.ndjson` (names and title replaced). Real labels:
remote tile `AXMenuItem` "Name, Has control of production tools, Context menu is available" with the
`vdi-frame-occlusion` group as a child; own tile `AXImage` "Myself video, Name, …, Unmuted, Has context menu"
(`self_markers` now has "Myself video").

Still open, and why:

- **Names while the user presents** are unverified: no tree of that layout exists yet. The next call saves one.
- **Voice clustering without names still over-splits** (16 clusters for one voice at threshold 0.55). The
  threshold cannot be tuned without real audio; sherpa's own usage text uses 0.90. One meeting recorded with
  "keep audio" on would settle it.
- **Whether `vdi-frame-occlusion` is present only while speaking** is not established by one snapshot. If Teams
  keeps it on a tile permanently, a multi-person call would show every visible person as speaking; the saved trees
  of such a call will show it.
- **Echo** is removed by text match, so a mic line that mixes the user's words with the other side's stays. Proper
  echo cancellation on the audio is not done.
- **Capturing only while someone shares**: the label "Shared content view" is present in a one-to-one call with
  nobody sharing, so it is not the signal. Needs a tree from a call where someone else shares.
- The existing 1-second duplicate meeting and the 24-speaker meeting are untouched on disk.

## Recording ran on after the call ended (same day, later)

Measured from the log and the transcripts of the two real calls:

| Meeting | Last word | Call reported over | Recording stopped | After the last word |
|---|---|---|---|---|
| 15:30 "AI Human Oversight Review" | 15:58:23.7 | 15:58:33.3 | 15:59:33.7 | 70 s |
| 17:31 "Support bot" | 17:43:09.1 | 17:43:17.4 | 17:43:41.8 (stopped by hand, would have been 17:44:17) | 33 s (68 s) |

The end of the call was noticed promptly: the detector reports it once Teams has released the microphone and
its call window is gone for 5 s. The overrun was the fixed 60 s stop grace that followed, whatever the signal.

Now the grace depends on the signal. After the detector's confirmed call end it is 10 s
(`GRACE_CALL_ENDED_MS`); after the audio-only guesses (microphone released on its own, long silence) it stays
60 s, because Teams can be muted or quiet in the middle of a call. A rejoin within 60 s of the stop still
continues the same meeting. The meeting's end time is the moment the call was reported over, and transcript
lines that start more than 1 s after it move to `transcript.after-call.jsonl`.

Expected now: recording stops about 15 s after hanging up (5 s confirm + 10 s), and the meeting's length is
that of the call. Not verified on a live call: that new Teams reports the end as promptly every time, and the
behaviour when a call ends while he is presenting (the compact window may linger).

### Later the same day: stop at once

He asked for the stop to be instant. The confirm time is now 1 s (`CALL_END_CONFIRM_MS`) and the grace after a
confirmed call end is 0 (`GRACE_CALL_ENDED_MS`): no "Saving in N s" countdown, the recording is finished inside
the call-ended handler. Expected delay after hanging up: 1 to 3 s (Teams' window is polled once a second, the
1 s confirm, and the detector's 1 s tick). A false end is covered by the existing rule that a rejoin within 60 s
continues the same meeting; the audio between the false end and the rejoin is not recorded. The 60 s wait
remains for the audio-only guesses.
