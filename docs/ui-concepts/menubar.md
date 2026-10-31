# UI Concept: "Glance"

Menu-bar-first Meetings Tracker. The app lives in the menu bar and nowhere else by default: no Dock icon, no main window that wants attention. A popover answers the three questions you have during a workday ("is it recording?", "what did we just say?", "where is yesterday's call?") in one click, and a single focused Review window opens only when you deliberately sit down with a meeting.

Status: concept v1, 2026-10-31. Companion to `docs/DESIGN.md`. Where this concept disagrees with DESIGN.md §3.1 (three-column Notes layout as the primary surface), this document wins for the menubar angle; the three-column layout survives as the Review window's optional list column.

---

## 0. Thesis

Mihir is in Teams for most of his meetings. While a call is on, Teams owns the screen and his attention. Anything our app puts in front of him during that time is a cost. So:

1. **The app is a menu bar glyph.** Its state is readable from the glyph alone, from across the room, without clicking: idle, meeting detected, recording, finishing, ready.
2. **One click shows everything that matters right now.** The popover is 360 pt wide, opens in under 100 ms, and is laid out so the eye lands on the live state first and the last meetings second. No navigation, no tabs, no sidebar.
3. **Prompts are HUDs, never windows.** The "Teams call detected" prompt is a non-activating panel that does not steal focus, does not appear in the Dock or ⌘-Tab, and is dismissed by ignoring it.
4. **Depth is one window away.** The Review window is where transcript and snapshots live. It is a normal document-style window: it can be closed without consequence and reopened from the popover in one click.
5. **Zero decisions during the day.** After the first detected Teams call, the only question the app ever asks is "Record?", and even that can be turned off in favour of auto-record with a 3-second cancel window.

References, in order of weight: Control Centre (popover density, cards, materials), FaceTime (HUD pill, pulse), Voice Memos (waveform, recording red, list rows), Notes (Review window list + detail), System Settings (grouped forms in Settings and onboarding).

---

## 1. Information architecture

```
Menu bar extra (NSStatusItem, template glyph + state)
│
├── Left click ─────────▶ Popover (NSPopover, material .popover, 360 × auto)
│                         ├── Status card            idle | detected | recording | finishing | ready
│                         ├── Search field           FTS across all meetings
│                         ├── Recent                 last 5 meetings (or search results)
│                         └── Footer                 All Meetings…  ·  Settings  ·  (Quit via ⌥ or menu)
│
├── Right click / ⌃click ▶ Context menu (native NSMenu)
│                         Start Recording Now / Stop Recording · Open Library · Settings… · Quit
│
├── Option-click ────────▶ Start Recording Now (manual, no prompt)
│
├── HUD panel (NSPanel, non-activating, .hudWindow material, top-right under menu bar)
│   ├── Detected          "Teams call detected"            [Not now] [Record]
│   ├── Countdown         "Recording in 3…"                [Cancel]       (auto-record mode only)
│   ├── Ready             "Meeting ready · 42 min · 14 snapshots"  [Review]
│   └── Problem           "Can't record: Screen Recording is off"  [Open Settings]
│
├── Review window (NSWindow, titlebar transparent, unified toolbar, 960 × 640 default)
│   ├── Header            title (editable), date, duration, participants
│   ├── Transcript        segments grouped by speaker, speaker rename inline
│   ├── Snapshots         current frame + filmstrip, synced with transcript
│   ├── Scrubber          shared timeline across the bottom
│   └── List column       (⌘⇧L) Notes-style list of all meetings; makes this the "Library"
│
├── Settings window (560 × auto, toolbar tabs)
│   General · Recording · Models · Storage · Permissions · Claude
│
└── Onboarding window (first run only, 640 × 480, 3 steps)
    Welcome → Permissions → Models
```

Principles that shape the tree:

- **There is no "home".** Closing the Review window leaves nothing behind; the app is still the menu bar glyph.
- **Library is a mode of Review, not a separate window.** `All Meetings…` opens the Review window with the list column shown. The list is a column you can hide, the way Notes hides its folder column. One window to find, one window to read.
- **Recording controls exist in exactly three places** and behave identically: the popover status card, the context menu, and the global shortcut. Never in the Review window.
- **Settings is a window, not a popover section.** Popover content never scrolls more than one screen; settings would.

---

## 2. Screens

Each wireframe is drawn at 1× in points. `▣` = SF Symbol / icon. `●` = red recording dot. `◉` = accent-coloured element. Material names are `NSVisualEffectView` materials applied from Rust via `window-vibrancy`; the web content over them has a transparent background.

### 2.1 Menu bar extra

The glyph is a 16 × 16 template image (monochrome, respects dark menu bar and reduce-transparency). Five states:

```
 idle         detected      recording      finishing      ready (unseen)
┌────────┐   ┌────────┐    ┌────────┐     ┌────────┐     ┌────────┐
│ ▂▅▇▅▂  │   │ ▂▅▇▅▂◉ │    │ ▂▅▇▅▂● │     │ ▂▅▇▅▂◌ │     │ ▂▅▇▅▂◉ │
└────────┘   └────────┘    └────────┘     └────────┘     └────────┘
 waveform     + accent     + red dot,      + ring that    + accent dot
 glyph        dot, top-    bars animate    fills 0→100%   (static)
              right        from live       as diarization
                           audio level     runs
```

- **idle**: static five-bar waveform, `labelColor` as template.
- **detected**: accent dot, 5 pt, top-right. Static. Means "I noticed something, I have asked you".
- **recording**: red dot (`systemRed`, not template, so it stays red in any menu bar). The five bars reflect live RMS of mic+system at ~12 fps, quantised to 4 heights so they read as "alive" without flicker. In Settings → Recording the user can additionally show elapsed time as text next to the glyph (`● 23:41`), off by default because the menu bar is shared real estate.
- **finishing**: hollow ring stroked to progress of the end-of-meeting diarization pass. The bars freeze at their last frame.
- **ready (unseen)**: accent dot returns, meaning "there is a new meeting you have not opened". Clears when the Review window shows it or the popover is opened and closed.

Never animates: the glyph bars in any state other than recording. Reduce Motion on: bars stay static during recording, only the red dot indicates.

### 2.2 Popover, idle

Opens from the glyph on left click. 360 pt wide. Height is content-driven, max 560 pt, then the Recent list scrolls internally. Material `.popover`. Arrow points at the glyph.

```
                    ▲
┌──────────────────────────────────────────────────┐
│                                                  │
│  ┌────────────────────────────────────────────┐  │
│  │ ▂▅▇▅▂   Not recording                      │  │
│  │         Watching for Teams calls           │  │  ← status card, .contentBackground
│  │                             [ Record Now ] │  │     over material, 10 pt radius
│  └────────────────────────────────────────────┘  │
│                                                  │
│  ┌────────────────────────────────────────────┐  │
│  │ 🔍 Search meetings                         │  │  ← NSSearchField look, 28 pt
│  └────────────────────────────────────────────┘  │
│                                                  │
│  RECENT                                          │  ← 11 pt caption, secondaryLabel
│  ┌────────────────────────────────────────────┐  │
│  │ ◉ Q4 planning with Priya          Today    │  │  ← accent dot = unseen
│  │   42 min · Priya, Sam, Me · 14 snapshots   │  │
│  ├────────────────────────────────────────────┤  │
│  │   Weekly 1:1 — Sam                Today    │  │
│  │   28 min · Sam, Me · 2 snapshots           │  │
│  ├────────────────────────────────────────────┤  │
│  │   Vendor demo: Northwind           Yest.   │  │
│  │   61 min · 4 people · 31 snapshots         │  │
│  ├────────────────────────────────────────────┤  │
│  │   Design review                    Yest.   │  │
│  │   35 min · Priya, Me · 9 snapshots         │  │
│  ├────────────────────────────────────────────┤  │
│  │   Standup                          Mon     │  │
│  │   12 min · 6 people                        │  │
│  └────────────────────────────────────────────┘  │
│                                                  │
│  All Meetings…                            ⚙      │  ← footer, 13 pt, link colour left
└──────────────────────────────────────────────────┘
```

Row anatomy (56 pt tall): title 13 pt `labelColor` medium weight, date right-aligned 13 pt `secondaryLabel`, second line 11 pt `secondaryLabel`. Hover: row background `quaternaryLabel` at 10 pt radius inside the group (System Settings hover). Click: opens Review window on that meeting and closes the popover. Right-click: `Open · Copy transcript as Markdown · Reveal in Finder · Delete…`.

Participants line: up to three names then "+N"; "Me" is always last. Snapshot count omitted when zero.

The status card is the only element that changes shape between states. Everything below it stays put, so the Recent list is always in the same place regardless of what the app is doing.

### 2.3 Popover, Teams call detected (prompt was ignored)

Shown when the user dismissed or ignored the HUD and then opened the popover. The card restates the offer; it is the second and last place the question is asked.

```
┌──────────────────────────────────────────────────┐
│  ┌────────────────────────────────────────────┐  │
│  │ ▣ Teams   Call in progress                 │  │
│  │           "Q4 planning" · started 2 min ago│  │  ← window title from AX if available
│  │           [ Not for this call ]  [ Record ]│  │
│  └────────────────────────────────────────────┘  │
│  …search, Recent, footer unchanged…              │
```

`Not for this call` suppresses further prompts until this Teams call window disappears. `Record` starts immediately; the card morphs into the recording card (§2.4) without the popover closing.

### 2.4 Popover, recording

```
┌──────────────────────────────────────────────────┐
│  ┌────────────────────────────────────────────┐  │
│  │ ●  Recording           23:41               │  │  ← red dot pulses; timer 13 pt tabular
│  │ ▁▂▄▆▇▆▄▂▁▂▄▆▇▆▄▂▁▂▄▆▇▆▄▂▁▂▄▆▇▆▄▂▁▂▄▆▇▆▄  │  │  ← 32 pt waveform, Voice Memos style
│  │                                            │  │
│  │ Priya   …so if we move the launch to the   │  │  ← last two finalised segments, 13 pt
│  │         second week we lose the overlap    │  │     speaker in secondaryLabel
│  │ Me      Right, and the EU team is out that │  │
│  │         week anyway                        │  │
│  │ ▸ Sam is speaking                          │  │  ← live AX speaker, 11 pt, accent
│  │                                            │  │
│  │ 14 snapshots · last 0:12 ago       Teams   │  │
│  │                                            │  │
│  │ [ Open Live Transcript ]      [ ⏸ ] [ ■ ]  │  │  ← Stop is red-tinted on hover only
│  └────────────────────────────────────────────┘  │
│  …search, Recent, footer unchanged…              │
```

- The two transcript lines are the last two **finalised** segments, not the partial. Partials jitter; the popover is for a glance, not for reading along. The "is speaking" line is where the live feeling comes from.
- `Open Live Transcript` opens the Review window in live mode (§2.8). The popover closes.
- Pause (`⏸`) pauses capture and the timer; the red dot in the menu bar becomes an amber dot, the card title becomes "Paused". Stop (`■`) ends the meeting. No confirmation for Stop: stopping is not destructive, the meeting is saved. If the recording is under 60 s, the card briefly offers `Discard` for 5 s after stopping (the one and only destructive shortcut, and it is reversible for 5 s).
- Snapshot line reads "last 0:12 ago" live; it is the user's confirmation that screen share is being captured. If nothing is shared it reads "No screen shared".

### 2.5 Popover, finishing

Teams call ended, recorder stopped, diarization pass running.

```
┌──────────────────────────────────────────────────┐
│  ┌────────────────────────────────────────────┐  │
│  │ ◌  Finishing up                   42:07    │  │  ← ring is the same one as the menu bar
│  │    Identifying speakers…        ▰▰▰▰▱▱▱▱  │  │
│  │    You can open it now; names will fill in.│  │
│  │                                 [ Review ] │  │
│  └────────────────────────────────────────────┘  │
```

Review is available immediately. Diarization results stream into the open Review window as cluster labels get replaced by names (§4).

### 2.6 Popover, search

Typing in the search field replaces the Recent group with results. Results come from FTS5 across all meetings. Debounce 120 ms, results appear in place with a crossfade of 120 ms, never a layout jump (the group keeps its height for the first 200 ms, then resizes with a layout spring).

```
┌──────────────────────────────────────────────────┐
│  …status card…                                   │
│  ┌────────────────────────────────────────────┐  │
│  │ 🔍 launch date                          ⊗  │  │
│  └────────────────────────────────────────────┘  │
│  7 RESULTS                                       │
│  ┌────────────────────────────────────────────┐  │
│  │ Q4 planning with Priya          Today      │  │
│  │ Priya  …if we move the ‹launch› to the     │  │  ← snippet, match in bold labelColor
│  │        second week…                 14:02  │  │     offset right, 11 pt tabular
│  ├────────────────────────────────────────────┤  │
│  │ Q4 planning with Priya          Today      │  │
│  │ Me     …the ‹launch date› is the only      │  │
│  │        thing legal cares about      31:48  │  │
│  ├────────────────────────────────────────────┤  │
│  │ Vendor demo: Northwind          Yest.      │  │
│  │ Dana   …their ‹launch› was in March…       │  │
│  └────────────────────────────────────────────┘  │
│  Show all in Library                      ⚙      │
└──────────────────────────────────────────────────┘
```

Clicking a result opens the Review window scrolled to that segment, with the segment flashed (§5). Enter opens the first result. Escape clears the field first, closes the popover second.

### 2.7 HUD: Teams call detected

The primary prompt. An `NSPanel` with `.nonactivatingPanel`, `.hudWindow` style, level `.statusBar`, ignores ⌘-Tab, no Dock presence, joins all Spaces. Positioned 8 pt below the menu bar, right-aligned to the menu bar glyph (the glyph's x centre is known from the status item). 320 × 76 pt. Material `.hudWindow`. 12 pt radius. Corner-matches macOS notifications but is narrower and shorter, so it is never mistaken for one.

```
                                              ▂▅▇▅▂◉  ← menu bar glyph
                              ┌────────────────────────────────┐
                              │ ▣  Teams call detected         │  13 pt semibold labelColor
                              │    "Q4 planning"               │  11 pt secondaryLabel (AX title, or
                              │                                │  "Microsoft Teams" if none)
                              │        [ Not now ]  [ Record ] │  Record = default, accent filled
                              └────────────────────────────────┘
```

Behaviour:
- Appears when the Teams call window is detected (see §3 for the signal). Spring in from the glyph (§5).
- **Does not take focus.** Typing in Teams keeps going to Teams. The buttons are clickable without activating our app.
- **Keyboard**: the global shortcut `⌃⌥⌘R` acts as "Record" while the HUD is visible. Escape does nothing because we are not focused; that is deliberate.
- **Auto-dismiss after 20 s** if neither button is clicked and the cursor has not entered the panel. On dismiss the glyph stays in the `detected` state so the offer is still one click away in the popover (§2.3). Hovering pauses the timer.
- **Not now** dismisses immediately and suppresses re-prompting for this call.
- **Record** morphs the HUD into a confirmation flash: the panel shrinks to a 160 × 36 pill reading `● Recording` for 1.2 s, then flies into the menu bar glyph (§5). That flight is the only "where did it go" cue the user needs.
- If the user ignores three consecutive prompts for Teams calls, the popover's status card gets a one-time footnote: "Prompting a lot? Switch to auto-record or turn off detection in Settings." Shown once, ever.

### 2.8 HUD: countdown (auto-record mode)

When Settings → Recording → "When a Teams call starts" is set to **Record automatically**, the HUD is a countdown instead of a question.

```
                              ┌────────────────────────────────┐
                              │ ●  Recording in 3…             │  the digit counts down 3, 2, 1
                              │    "Q4 planning"               │
                              │                     [ Cancel ] │
                              └────────────────────────────────┘
```

At 0 it becomes the `● Recording` pill and flies to the glyph. Cancel suppresses for this call. Three seconds is enough to react and short enough that nothing of the meeting is lost that matters (the first seconds of a Teams call are "can you hear me").

### 2.9 HUD: meeting ready

Appears after the finishing pass completes, only if the Review window for this meeting is not already open.

```
                              ┌────────────────────────────────┐
                              │ ✓  Meeting ready               │  check draws in (§5)
                              │    42 min · Priya, Sam, Me ·   │
                              │    14 snapshots                │
                              │                     [ Review ] │
                              └────────────────────────────────┘
```

Auto-dismiss 8 s. Review opens the Review window. Since the meeting just ended, the user is usually about to leave their desk or start the next call; this HUD is informational and shows only that the work was saved. The glyph's unseen dot persists until the meeting is opened.

### 2.10 HUD: problem

Same shell, `systemOrange` icon, one action. Used for: permission revoked mid-recording, disk full, model missing, sidecar crashed. Does not auto-dismiss. Examples in §6.

### 2.11 Review window

The one real window. Opens on a meeting from the popover, the ready HUD, a search result, or `⌘O`-style reopen from the context menu ("Open Library"). Default 960 × 640, minimum 720 × 480. Titlebar transparent with full-size content view; traffic lights overlay the header. Window background `windowBackgroundColor`; the optional list column uses `.sidebar` material.

**Review, list column hidden (default when opened on a meeting):**

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ ○ ○ ○     ⊟                                                           🔍  ⤢  ⋯        │  toolbar: toggle list, search, fit, more
├──────────────────────────────────────────────────────────────────────────────────────┤
│                                                                                      │
│  Q4 planning with Priya                                              Today, 14:02   │  title 22 pt semibold, editable on click
│  42 min · Microsoft Teams · Priya · Sam · Me                                         │  13 pt secondaryLabel; names are chips
│                                                                                      │
│ ┌────────────────────────────────────────────────┐ ┌────────────────────────────────┐ │
│ │ 00:00  Priya   Okay, I think we can start.     │ │                                │ │
│ │                Sam, are you on?                │ │                                │ │
│ │                                                │ │   ┌────────────────────────┐   │ │
│ │ 00:14  Sam     Yep, I'm here. Sharing my       │ │   │                        │   │ │
│ │                screen now.                     │ │   │   [ slide image ]      │   │ │
│ │                                                │ │   │                        │   │ │
│ │ 00:31  Priya   Great. So the question for      │ │   │   "Q4 launch plan"     │   │ │
│ │                today is really the launch      │ │   └────────────────────────┘   │ │
│ │                date.                           │ │   Q4 launch plan.pptx — Slide 3│ │  window title at capture
│ │                                                │ │   00:28 · 3 of 14              │ │  11 pt secondaryLabel
│ │ 00:52  Me      Right, and the EU team is out   │ │                                │ │
│ │  ▌             that week anyway, so if we      │ │ ┌──┐┌──┐┌──┐┌──┐┌──┐┌──┐┌──┐ │ │  filmstrip, 64 pt tall,
│ │                move the launch to the second   │ │ │  ││  ││▣▣││  ││  ││  ││  │ │ │  current has 2 pt accent ring
│ │                week we lose the overlap.       │ │ └──┘└──┘└──┘└──┘└──┘└──┘└──┘ │ │
│ │                                                │ │  ◂                          ▸  │ │
│ │ 01:20  Sam     Can we push the vendor instead? │ │                                │ │
│ │                                                │ └────────────────────────────────┘ │
│ └────────────────────────────────────────────────┘                                   │
│                                                                                      │
│ ├──┬────┬─┬──────┬─────┬┬────┬──────┬─┬────────┬┬───┬──────────────────────────────┤  │  scrubber: ticks = snapshots
│ 00:00            ▲ 00:52                                                      42:07  │  playhead follows transcript
└──────────────────────────────────────────────────────────────────────────────────────┘
```

- **Transcript column**: fills remaining width, min 420 pt. Segments are grouped: consecutive segments from the same speaker merge into one block with one speaker label, like iMessage grouping. Timestamp 11 pt tabular `tertiaryLabel` in a 48 pt gutter. Speaker 13 pt medium `labelColor` in a 72 pt column, truncating with ellipsis. Text 13 pt / 18 pt line height `labelColor`, max measure 68 ch. "Me" is rendered in `secondaryLabel` so other people's words stand out; this is the one typographic opinion in the transcript.
- The **current segment** has a 3 pt accent bar in the left margin (`▌`). It is the segment whose time range contains the playhead.
- **Snapshot pane**: fixed 360 pt wide (320 content + padding), hides below 760 pt window width behind a toolbar toggle. Current frame letterboxed at 16:9 inside a 10 pt radius `quaternaryLabel` frame. Caption = window title at capture, offset, index. Filmstrip of all frames; current has accent ring; frames before the playhead are at full opacity, frames after at 60%.
- **Scrubber**: 24 pt tall strip across the full width. A tick per snapshot (1 pt `tertiaryLabel`, 3 pt tall). Playhead is a 2 pt accent line with a 13 pt tabular timestamp above it. Click or drag anywhere to seek both columns. Speaker runs are drawn as a 4 pt coloured band above the ticks when `Show speaker lanes` is on (off by default: it adds colour the rest of the UI does not have).
- **Header title** edits in place: click turns it into a text field with no border change; Enter commits, Escape reverts. Participants are chips; clicking one opens the rename popover (§2.13).
- **Toolbar `⋯`**: Export Markdown…, Copy transcript, Reveal in Finder, Re-run speaker identification, Delete Meeting…
- **Toolbar `⤢`**: toggles a focused transcript mode: snapshot pane and scrubber collapse, measure widens to 76 ch. For reading.

**Review, live mode** (opened during recording): same layout, title is "Recording · 23:41" in red until the user names it, the transcript auto-follows the tail with a partial segment rendered in `secondaryLabel` italic at the bottom. Auto-follow disengages when the user scrolls up more than 80 pt and a `↓ Jump to live` pill appears bottom-centre of the transcript (Messages style). The scrubber's right end grows as time passes. The snapshot pane shows the most recent frame with a tiny `LIVE` tag.

**Review, list column shown (⌘⇧L, or opened via All Meetings…):**

```
┌───────────────────────────────────────────────────────────────────────────────────────────────┐
│ ○ ○ ○   ⊟   🔍 Search                        │                                   🔍  ⤢  ⋯     │
├───────────────────────────────────────────────┼───────────────────────────────────────────────┤
│ TODAY                                         │                                               │
│ ┌───────────────────────────────────────────┐ │  Q4 planning with Priya          Today, 14:02 │
│ │ Q4 planning with Priya          14:02 ◉   │ │  42 min · Teams · Priya · Sam · Me            │
│ │ 42 min · Priya, Sam, Me · 14 snapshots    │ │                                               │
│ ├───────────────────────────────────────────┤ │  …transcript + snapshots as above…            │
│ │ Weekly 1:1 — Sam                11:00     │ │                                               │
│ │ 28 min · Sam, Me · 2 snapshots            │ │                                               │
│ └───────────────────────────────────────────┘ │                                               │
│ YESTERDAY                                     │                                               │
│ ┌───────────────────────────────────────────┐ │                                               │
│ │ Vendor demo: Northwind          15:30     │ │                                               │
│ │ 61 min · Dana, Lee, +2 · 31 snapshots     │ │                                               │
│ ├───────────────────────────────────────────┤ │                                               │
│ │ Design review                   10:00     │ │                                               │
│ └───────────────────────────────────────────┘ │                                               │
│ LAST WEEK                                     │                                               │
│ …                                             │                                               │
│                                   128 meetings│                                               │
└───────────────────────────────────────────────┴───────────────────────────────────────────────┘
```

List column 300 pt, `.sidebar` material, groups by relative day (Today, Yesterday, weekday names for the last week, then "October 2026" months). Selected row uses `selectedContentBackgroundColor` with white text when the window is key, `unemphasizedSelectedContentBackground` otherwise, exactly as Notes does. Up/Down arrows move selection; the detail updates after 80 ms settle so key-repeat does not thrash the transcript render. The sidebar search field searches titles and participants instantly and full text after 300 ms.

### 2.12 Snapshot lightbox

Click the current frame (or press Space with the snapshot pane focused) to view it full-window.

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ ✕                                                                     3 / 14   ⤓     │
│                                                                                      │
│                   ┌──────────────────────────────────────────────┐                  │
│                   │                                              │                  │
│                   │              [ slide at display size ]       │                  │
│                   │                                              │                  │
│                   └──────────────────────────────────────────────┘                  │
│                                                                                      │
│           Q4 launch plan.pptx — Slide 3 · 00:28                                      │
│           Priya: "So the question for today is really the launch date."              │  segment at that offset
│                                                                                      │
│ ◂                                                                                  ▸ │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

Backdrop is `windowBackgroundColor` at 92% over the window, not black; this is Quick Look, not a photo viewer. ←/→ step frames and the transcript behind seeks along. `⤓` saves the JPEG to Downloads. Escape or ✕ returns; the image shrinks back to the pane position (shared-element spring, §5).

### 2.13 Speaker rename popover

Anchored to the speaker label clicked (in transcript or header chip). Material `.popover`. 260 pt wide.

```
            ┌──────────────────────────────┐
            │ Rename speaker               │  11 pt caption
            │ ┌──────────────────────────┐ │
            │ │ Speaker 2              ⊗ │ │  text field, prefilled, all selected
            │ └──────────────────────────┘ │
            │  Priya ▸  Sam ▸  Dana ▸      │  suggestions: names seen in this + last 30 meetings
            │                              │
            │ ☑ Apply to all 23 segments   │  checked by default
            │   by this speaker            │
            │                              │
            │            [ Cancel ] [Done] │
            └──────────────────────────────┘
```

- Opens with the name selected so typing replaces it. Enter = Done, Escape = Cancel.
- Unchecking "Apply to all" renames only the clicked block; that is how a misattributed segment gets fixed.
- Renaming a diarization cluster to a name that also exists from AX in the same meeting **merges** them; the popover says so inline: "Will merge with Priya (AX)". No confirmation dialog.
- Rename writes to `transcript.jsonl` (`speaker`, `speaker_source: "user"`) and `meeting.json` participants, and re-indexes FTS. The transcript re-renders with a 200 ms crossfade on the changed labels only.

### 2.14 Settings window

560 pt wide, content-height, toolbar tabs with SF Symbols and 11 pt labels, like Notes/Mail settings. Forms are System Settings grouped inset lists: 10 pt radius, `controlBackgroundColor` groups on `windowBackgroundColor`, 1 px `separatorColor` between rows, 11 pt section captions in `secondaryLabel`.

```
┌────────────────────────────────────────────────────────────────┐
│ ○ ○ ○                  Settings                                 │
│   ▣General  ▣Recording  ▣Models  ▣Storage  ▣Permissions  ▣Claude│
├────────────────────────────────────────────────────────────────┤
│                                                                 │
│  ┌───────────────────────────────────────────────────────────┐ │
│  │ Show in menu bar                                   [✓ ]  │ │  (always on; disabled, explanatory)
│  │ Show elapsed time next to icon while recording     [  ]  │ │
│  │ Show Dock icon                                     [  ]  │ │
│  │ Open at login                                      [✓ ]  │ │
│  └───────────────────────────────────────────────────────────┘ │
│                                                                 │
│  SHORTCUTS                                                      │
│  ┌───────────────────────────────────────────────────────────┐ │
│  │ Start or stop recording                       ⌃⌥⌘R  ✎   │ │
│  │ Open popover                                  ⌃⌥⌘M  ✎   │ │
│  └───────────────────────────────────────────────────────────┘ │
└────────────────────────────────────────────────────────────────┘
```

**Recording tab**
```
  WHEN A TEAMS CALL STARTS
  ┌───────────────────────────────────────────────────────────┐
  │ ◉ Ask me                                                  │  radio list, the macOS way
  │ ○ Record automatically (3-second cancel)                  │
  │ ○ Do nothing                                              │
  └───────────────────────────────────────────────────────────┘
  Also detect: ☑ Zoom  ☑ Google Meet (Chrome, Safari)  ☐ FaceTime      11 pt, below group

  CAPTURE
  ┌───────────────────────────────────────────────────────────┐
  │ Microphone                             MacBook Pro Mic ▾ │
  │ Capture shared screen                              [✓ ]  │
  │ Snapshot every                                   5 s  ▾  │  3 / 5 / 10 / 20
  │ Read speaker names from Teams                      [✓ ]  │  needs Accessibility; shows ⚠ if off
  │ Keep raw audio (FLAC)                              [  ]  │
  └───────────────────────────────────────────────────────────┘
  Stop recording automatically 10 seconds after the call ends.          11 pt footnote
```

**Models tab**
```
  TRANSCRIPTION
  ┌───────────────────────────────────────────────────────────┐
  │ ◉ Orukeet v0.1.0 (streaming)        670 MB  ✓ Installed  │
  │   Live transcript, fast, good punctuation.                │
  │ ○ Whisper large-v3-turbo            1.6 GB  [ Download ] │
  │   Better accuracy, not live: transcript appears at end.  │
  └───────────────────────────────────────────────────────────┘
  SPEAKER IDENTIFICATION
  ┌───────────────────────────────────────────────────────────┐
  │ pyannote segmentation 3.0 + CAM++      ✓ Installed       │
  │ Run during meeting (every 5 min)                   [  ]  │
  └───────────────────────────────────────────────────────────┘
  Models folder: ~/Library/Application Support/MeetingsTracker/models   [Reveal]
```

**Storage tab**: location row with `Change…`, "Used 2.4 GB · 128 meetings", a row "Delete meetings older than: Never ▾", `Reveal in Finder`. No "clear all" button; delete happens per meeting.

**Permissions tab**: three rows, same component as onboarding (§2.15): status pill (`Granted` green / `Not granted` orange / `Denied` red) and a `Open System Settings` button when not granted. Polls every 2 s while the tab is visible.

**Claude tab**
```
  CONNECT TO CLAUDE
  Claude reads your meetings through a local MCP server. Nothing leaves this Mac
  unless you ask Claude a question about a meeting.                               11 pt
  ┌───────────────────────────────────────────────────────────┐
  │ Claude Desktop                                            │
  │ ┌───────────────────────────────────────────────┐  [Copy] │
  │ │ {                                             │         │  11 pt SF Mono, controlBackground
  │ │   "mcpServers": {                             │         │
  │ │     "meetings": {                             │         │
  │ │       "command": "/Applications/Meetings Tr…" │         │
  │ │     }                                         │         │
  │ │   }                                           │         │
  │ │ }                                             │         │
  │ └───────────────────────────────────────────────┘         │
  ├───────────────────────────────────────────────────────────┤
  │ Claude Code                                               │
  │ ┌───────────────────────────────────────────────┐  [Copy] │
  │ │ claude mcp add meetings -- "/Applications/…"  │         │
  │ └───────────────────────────────────────────────┘         │
  ├───────────────────────────────────────────────────────────┤
  │ Status                       ● Server binary OK, v0.1.0   │
  │ Test connection                                [ Test ]   │  runs list_meetings against itself
  └───────────────────────────────────────────────────────────┘
```

### 2.15 Onboarding (first run)

A 640 × 480 window, centred, non-resizable, `windowBackgroundColor`, three steps with a page dot indicator at the bottom. This is the only time the app shows a window unprompted, and it does so once.

**Step 1, Welcome**
```
┌──────────────────────────────────────────────────────────┐
│                                                          │
│                      ┌──────────┐                        │
│                      │  ▂▅▇▅▂   │   app icon, 96 pt      │
│                      └──────────┘                        │
│                                                          │
│               Meetings Tracker lives up here  ──▸ ▂▅▇▅▂  │  arrow points to actual menu bar glyph,
│                                                          │  which is already visible
│     It records your Teams calls as a transcript with     │  13 pt, centred, 48 ch
│     speaker names and snapshots of what was shared.      │
│     Everything stays on this Mac.                        │
│                                                          │
│                                                          │
│                     [ Continue ]                         │
│                        ● ○ ○                             │
└──────────────────────────────────────────────────────────┘
```

**Step 2, Permissions**
```
┌──────────────────────────────────────────────────────────┐
│  Three permissions                                       │  22 pt semibold
│  macOS asks for each one. Nothing is recorded until a    │  13 pt secondaryLabel
│  meeting starts and you say so.                          │
│  ┌────────────────────────────────────────────────────┐  │
│  │ ▣ Microphone                                       │  │
│  │   Your voice.                       [ Allow… ]     │  │  → system prompt
│  ├────────────────────────────────────────────────────┤  │
│  │ ▣ Screen Recording                                 │  │
│  │   Other people's voices and shared  [ Allow… ]     │  │  → system prompt (macOS 14 shows its own)
│  │   screens. macOS groups both here.                 │  │
│  ├────────────────────────────────────────────────────┤  │
│  │ ▣ Accessibility                                    │  │
│  │   Who is speaking, read from the    [ Open Settings ]│ │  → deep link to Privacy pane
│  │   Teams window. Optional.                          │  │
│  └────────────────────────────────────────────────────┘  │
│                                                          │
│         [ Set up later ]           [ Continue ]          │  Continue enabled once Mic + Screen granted
│                        ○ ● ○                             │
└──────────────────────────────────────────────────────────┘
```

Each row's button becomes a green `✓ Granted` pill when the permission lands (polled every second; the checkmark draws in, §5). Accessibility is labelled Optional and does not block Continue. If Screen Recording requires relaunch (it does on first grant on some versions), the row says "Relaunch to apply" with a `Relaunch` button, and the app relaunches straight back into this step.

**Step 3, Models**
```
┌──────────────────────────────────────────────────────────┐
│  Speech model                                            │
│  Found Orukeet and speaker models already on this Mac    │  if ~/.cache/openwhispr exists
│  from OpenWhispr.                                        │
│  ┌────────────────────────────────────────────────────┐  │
│  │ ◉ Link the existing files (no copy, 0 MB)          │  │
│  │ ○ Copy them into Meetings Tracker (1.1 GB)         │  │
│  │ ○ Download fresh (1.1 GB)                          │  │
│  └────────────────────────────────────────────────────┘  │
│                                                          │
│  Then: start a Teams call, and a prompt will appear      │
│  under the menu bar.                                     │
│                                                          │
│                      [ Finish ]                          │
│                        ○ ○ ●                             │
└──────────────────────────────────────────────────────────┘
```

Finish closes the window. The menu bar glyph does a single attention bounce (§5) so the user's eye lands where the app now lives. Nothing else opens.

---

## 3. Teams call lifecycle, exactly

The signal chain and what the user sees at each step. Times are from the moment Teams enters a call.

| t | Backend | Menu bar | HUD | Popover (if opened) |
|---|---|---|---|---|
| 0 s | Teams window titled `… \| Microsoft Teams` gains a call surface: AX tree of the Teams process exposes a window whose role description is "call" or that contains `AXGroup` with description "Meeting controls"/"Leave". Fallback: a second Teams window appears whose title changes to a meeting name within 3 s. Confirmed when CoreAudio shows Teams has an active output stream. | `idle` → `detected` (accent dot fades in) | **Detected** HUD springs in from the glyph | Status card = Detected (§2.3) |
| 0–20 s | Waiting on the user. | `detected` | Visible; auto-dismiss timer runs unless hovered | same |
| user clicks Record (or `⌃⌥⌘R`) | `mt-capture` starts mic + system tap + screen keyframes; `mt-transcribe` opens two recognizer streams; AX speaker poller starts. Meeting folder created, `meeting.json` written with `app: "teams"`, title = AX window title. | `recording` (red dot appears, bars start) | HUD morphs to `● Recording` pill, flies into the glyph | Card = Recording (§2.4) |
| user clicks Not now / ignores | Detection for this call window is suppressed; the detector arms again when the call window disappears. | `detected` for as long as the call lasts (dot stays, the offer stands in the popover); back to `idle` when the call ends | dismissed | Card = Detected until call ends |
| during | Segments finalised by endpointing are appended to `transcript.jsonl` and pushed to the UI over a Tauri event channel (`transcript://segment`). Frames kept after phash dedupe are pushed on `frames://kept`. AX speaker events on `speaker://active`. | red dot pulses, bars follow audio | none. Nothing appears during a call unless something is wrong. | Card updates live |
| user glances | — | glance test: red dot = recording; amber dot = paused; nothing = not recording | — | one click shows timer, last two lines, who is speaking, snapshot freshness |
| Teams call ends | Call surface disappears from AX and Teams output stream goes silent. Start 10 s grace (covers "oops, rejoin"). | red dot keeps pulsing during grace | none | Card shows "Call ended · stopping in 10 s   [Keep recording]" |
| +10 s | Recorder stops. Audio buffers flushed. `ended_at` written. Diarization pass starts over the system-audio buffer. | `finishing` (ring fills) | none yet | Card = Finishing (§2.5) with Review available |
| diarization done (typically 5–30 s) | Clusters labelled; AX names override clusters; `transcript.jsonl` rewritten; `transcript.md` exported; FTS indexed. | `ready` (accent dot, static) | **Ready** HUD, 8 s, unless Review window already open on this meeting | Card returns to idle; new row at top of Recent with unseen dot |
| user opens the meeting | — | `idle` | — | unseen dot clears |

What the user sees **while busy in Teams and glancing at the app**, in priority order:

1. Menu bar glyph: red dot means recording. This is the only thing most glances need.
2. If they click: the popover status card shows the timer, the last two things said with names, who is speaking right now, and how fresh the latest snapshot is. They can confirm in two seconds that capture is healthy and go back to the call. The popover closes on click-outside; the next click into Teams is the dismissal.
3. If something is wrong (permission revoked, disk full, tap died): the glyph gets an orange dot and a Problem HUD appears once with a single action. The popover card says the same thing. Recording continues with whatever streams still work (mic only, no snapshots, etc.), and the card says which.

Manual recording (non-Teams, ad hoc): Option-click the glyph or `⌃⌥⌘R` from idle. Same recording state, title "Recording" until renamed, `app: "manual"`. Stop from popover, context menu or shortcut.

Edge cases:
- **Two Teams calls back-to-back**: the grace period absorbs a quick rejoin into the same meeting. A new call surface appearing after the recorder has stopped is a new detection, a new HUD.
- **Call starts while already recording manually**: no prompt. The popover card gets a footnote "Teams call joined" and `meeting.json` app becomes `teams`.
- **Mac sleeps during recording**: on wake, recording continues if the call surface still exists; otherwise the meeting ends at the sleep timestamp and the Finishing step runs.
- **App launched while a Teams call is already in progress**: detection fires immediately; HUD says "Teams call in progress" instead of "detected".

---

## 4. Transcript + snapshot sync

One clock, three views (transcript, snapshot pane, scrubber), one source of truth: `playhead_ms`.

**Mapping rules**
- Snapshot for a given time `t` = the kept frame with the greatest `offset_ms ≤ t`. Before the first frame: a placeholder tile reading "Nothing shared yet". Frames are a step function, never interpolated.
- Segment for a given time `t` = the segment with `offset_ms ≤ t < offset_ms + duration_ms`; if `t` falls in a gap, the previous segment stays current.

**Who drives the playhead**
- **Scrolling the transcript** sets `playhead_ms` to the offset of the segment whose top edge is nearest to 35% down the viewport (the natural reading line, not the top edge, so the snapshot matches what you are reading, not what you just finished). Throttled to animation frames. The snapshot pane swaps when the mapped frame changes; the filmstrip scrolls the current frame into view; the scrubber playhead moves.
- **Clicking a filmstrip frame or ◂ ▸** sets `playhead_ms` to that frame's `offset_ms`. The transcript scrolls so the mapped segment sits at the 35% line and the segment flashes (§5). Scroll-driven updates are suppressed during the programmatic scroll (300 ms) so the two views do not fight.
- **Clicking or dragging the scrubber** sets `playhead_ms` directly; both columns follow. Dragging is live: frames step as you cross ticks, the transcript scrolls continuously.
- **Clicking a timestamp in the gutter** sets the playhead to that segment and selects it (for copy).
- **Search result or MCP deep link** (`meeting://id?t=61230`) sets the playhead and flashes the segment.

**Snapshot pane header hint**: when the current frame is older than 60 s relative to the playhead, the caption gains "· shown since 00:28" so the user knows the screen was static, not that sync broke.

**Live mode**: the playhead is pinned to "now" while auto-follow is engaged. New frames slide into the filmstrip's right end; the current frame swaps with a crossfade. Disengaging auto-follow (scroll up) freezes the playhead to the reading position and the pane shows the historical frame; `↓ Jump to live` re-pins.

**Diarization streaming**: when the end-of-meeting pass replaces `Speaker 2` with `Priya`, blocks keep their positions; only the label text crossfades. Blocks never re-group during the swap even if adjacent speakers become identical; re-grouping happens on next open. Visual stability beats correctness for the 30 s that matters.

**Copy behaviour**: selecting across blocks and copying yields `[00:52] Me: …` lines; the snapshot in view is not included. ⌘⇧C copies the current segment with a frame reference `(frame 3, 00:28)` for pasting into Claude.

---

## 5. Motion spec

Every primary motion is a framer-motion spring. Two spring presets, used everywhere, no custom curves per component:

```ts
export const spring = {
  ui:     { type: "spring", stiffness: 400, damping: 30, mass: 1 },   // ~250 ms settle; buttons, cards, HUD, popover contents
  layout: { type: "spring", stiffness: 170, damping: 26, mass: 1 },   // ~450 ms settle; column show/hide, list reflow, resize
  snap:   { type: "spring", stiffness: 700, damping: 40, mass: 0.8 }, // ~150 ms; selection highlights, toggles, chips
} as const;

export const fade = { duration: 0.12, ease: [0.25, 0.1, 0.25, 1] };   // crossfades only
```

Opacity is the only property that uses a timed ease; everything positional uses a spring. Durations below are the spring's visual settle time, for reference.

| Element | What animates | Spec |
|---|---|---|
| Menu bar glyph: state dot | opacity 0→1, scale 0.6→1 | `snap`. Red dot pulse while recording: opacity 1→0.55→1 over 1.6 s, `ease-in-out`, infinite. Pulse off under Reduce Motion. |
| Menu bar glyph: bars | height per bar from live RMS | not framer; Rust-side at 12 fps, quantised to 4 levels. Reduce Motion: static. |
| Menu bar glyph: finishing ring | stroke-dashoffset to progress | linear, driven by real progress; never fake-eases ahead of the data. |
| Menu bar glyph: attention bounce (after onboarding, once) | translateY 0→-3→0 | `ui`, single. |
| Popover open | NSPopover's own animation | native. Contents inside do a staggered 20 ms per-group opacity 0→1 + y 4→0 with `ui`. Stagger capped at 3 groups (card, search, list). |
| Popover status card state change | `layout` on height, crossfade of inner content | AnimatePresence, `mode="popLayout"`; outgoing content fades 80 ms, incoming springs in with `ui`. Card border-radius is constant, never animates. |
| Popover Recent → Search results | opacity crossfade of list; height with `layout` | hold height 200 ms, then spring. |
| Recent list: new meeting inserted at top | existing rows push down with `layout`; new row scale 0.98→1 + opacity | `ui`. Only happens when the popover is open at the moment of insertion. |
| HUD appear | from 0.6 scale at glyph position, opacity 0, to final rect | `ui`, transform-origin top-right. |
| HUD dismiss (timeout / Not now) | opacity 1→0, y 0→-6 | `fade`. No spring on exit; exits are quiet. |
| HUD → Recording pill → glyph | width 320→160, height 76→36, content crossfade, 1.2 s hold, then scale to 0.2 at glyph centre, opacity 0 | `ui` for the morph, `ui` for the flight. Total ≈ 1.8 s. Under Reduce Motion: morph is a crossfade, flight is a fade. |
| HUD countdown digit | old digit y 0→-8 opacity 1→0; new digit y 8→0 opacity 0→1 | `ui`, per second. |
| Ready HUD checkmark | stroke-dashoffset draw 0→1 | 320 ms, `ease-out`. Not a spring; strokes do not overshoot. |
| Review window open | NSWindow's own zoom from the clicked row | native (`animationBehavior = .documentWindow`). |
| Transcript segment flash (seek target) | background accent 18% → 0 | 900 ms, `ease-out`. Segment does not move. |
| Transcript current-segment bar | translateY to the current block | `ui`. It is one element that moves, not many that toggle. |
| Transcript scroll to segment (programmatic) | scrollTop | `layout`-equivalent via `scrollTo` with smooth; disabled under Reduce Motion (instant). |
| Snapshot pane frame swap | crossfade, no movement | `fade`. The image never slides; frames are not a carousel. |
| Filmstrip current ring | accent ring translateX to the current thumb | `snap`. |
| Filmstrip scroll-into-view | scrollLeft | smooth; instant under Reduce Motion. |
| Scrubber playhead | left | `snap` when set by click; direct (no spring) when driven by scroll or drag. |
| Lightbox open/close | shared-element: image rect from pane to centre | `ui` using `layoutId`. Backdrop opacity with `fade`. |
| List column show/hide (⌘⇧L) | width 0↔300, content opacity | `layout`; transcript reflows with `layout`. |
| Focused transcript mode (⤢) | snapshot pane width 360→0, scrubber height 24→0, measure widens | `layout`. |
| Speaker rename popover | native NSPopover | native. Label text crossfade after rename: `fade`. |
| Settings tab change | content crossfade + y 6→0 | `ui`. Window height resizes with NSWindow's own animator (native). |
| Toggles, radios, checkmark pills | native look; our implementation springs the knob | `snap`. |
| Onboarding step change | outgoing x 0→-24 opacity→0; incoming x 24→0 opacity→1 | `ui`. Page dots: active dot width 6→16 `snap`. |
| Onboarding permission granted | button → `✓ Granted` pill: width with `layout`, check draws in 320 ms | one-time per row. |
| Hover states | background colour | 80 ms linear. Never spring hover. |
| Button press | scale 1→0.97 | `snap` on down, `ui` on release. |

**What never animates**
- Transcript text content, word by word or otherwise. Partials appear as text replacing text. Reading must not be disturbed by motion.
- The timer digits. Tabular figures, text swap only.
- The waveform in the popover card and the menu bar bars (they are data, drawn each frame, not tweened).
- Waveform/bar heights when paused: freeze, do not decay to zero.
- Window chrome: titles, toolbar items, traffic lights.
- Anything in a context menu or system dialog.
- Layout of the Recent list below a state-changing status card: the card changes height, the list moves with it via `layout`, but rows do not restyle.

**Reduce Motion** (`prefers-reduced-motion: reduce`, also mirrored from `NSWorkspace.accessibilityDisplayShouldReduceMotion` via Tauri so the WKWebView and native panels agree): all springs become `fade` crossfades; HUD flight becomes a fade; pulse becomes a static dot; smooth scrolling becomes instant; the checkmark draw becomes an appear. Hover and press feedback stay (they are under 100 ms).

**Reduce Transparency**: materials fall back to the opaque `windowBackgroundColor`/`controlBackgroundColor` equivalents; the popover and HUD gain a 1 px `separatorColor` border to keep their edge.

---

## 6. States

### 6.1 Empty

- **Popover, no meetings yet**: Recent group is replaced by a single centred block, 88 pt tall, inside the same group frame: waveform glyph in `tertiaryLabel`, "No meetings yet" 13 pt `secondaryLabel`, "Start a Teams call and a prompt will appear up here, or press ⌃⌥⌘R to record now." 11 pt `tertiaryLabel`. The search field is hidden until the first meeting exists.
- **Review window, meeting with no snapshots**: snapshot pane shows a 16:9 placeholder tile with `rectangle.dashed` symbol and "Nothing was shared" 13 pt `secondaryLabel`. Filmstrip hidden. Scrubber has no ticks. The pane does not collapse automatically; stability over cleverness.
- **Review window, meeting with no transcript** (model missing, or pure silence): transcript column shows "No speech was transcribed" with a secondary line explaining why if known ("The speech model was not installed when this was recorded"). Snapshots still work.
- **Search, no results**: group shows "No matches for 'launch date'" 13 pt `secondaryLabel`, keeping the group height from the previous state so the popover does not jump.
- **Library list column, filtered to nothing**: "No meetings match" in the list; detail keeps showing the last selected meeting.

### 6.2 Loading

- **Popover opening**: the Recent list is rendered from an in-memory cache that the Rust side keeps warm (last 5 meetings' `meeting.json`). There is no spinner in the popover, ever. If the cache is cold (first launch), rows render as three skeleton lines in `quaternaryLabel` for at most one frame.
- **Review window opening a long meeting**: header and the first 50 segments render immediately from `transcript.jsonl` streamed line by line; the rest fills within the scroll container with no placeholder (virtualised list; 2000-segment meeting opens in under 150 ms). Snapshot thumbnails load lazily; a thumb is a `quaternaryLabel` rect until its JPEG decodes, then crossfades in.
- **Finishing (diarization)**: progress ring in the menu bar and the popover card are the only indicators. The Review window, if open, shows a one-line banner above the transcript: "Identifying speakers…" with the same ring; it slides away (`fade`) when done.
- **Model download** (Settings → Models): row button becomes a determinate progress bar with "412 MB of 1.6 GB", and a `✕` to cancel. The menu bar glyph is not involved; downloads are not a meeting state.
- **FTS indexing** after rename or import: silent. If a search runs while indexing is incomplete, results carry a footnote "Still indexing 3 meetings".

### 6.3 Permission denied

Each permission has a specific consequence, and the UI says the consequence, not the permission.

| Missing | Where it shows | Copy | Action |
|---|---|---|---|
| Microphone | Detected HUD gets an orange footnote before Record is pressed; Recording card shows "Your voice isn't being recorded" | "Your voice won't be recorded. Microphone access is off." | `Open System Settings` deep-links `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone` |
| Screen Recording | Detected HUD becomes a Problem HUD: recording cannot meaningfully start | "Can't record other people or the shared screen. Screen Recording is off." | `Open System Settings` → `Privacy_ScreenCapture`. Record button disabled with the explanation inline, not a dialog. |
| Accessibility | Recording card speaker line reads "Speaker names off" in `tertiaryLabel`; transcript uses Speaker 1/2 | Tooltip / Settings row: "Names are read from the Teams window. Turn on Accessibility to see who said what." | `Open System Settings` → `Privacy_Accessibility`. Never blocks recording. |
| Revoked mid-recording | Problem HUD once; glyph gets orange dot; recording continues with remaining streams | "Screen Recording was turned off. Recording your microphone only." | `Open System Settings`. When re-granted, streams resume without restarting the meeting; HUD "Back to full recording" for 3 s. |

The Permissions tab and onboarding step show live status pills polled every 1–2 s; granting in System Settings and switching back shows the change without a relaunch wherever macOS allows it.

### 6.4 Errors

Errors are surfaced where the user is going to look next, with one action, and never as modal alerts except for destructive confirmations.

| Error | Surface | Copy | Action |
|---|---|---|---|
| Audio tap sidecar crashed | Problem HUD + card footnote; auto-restart attempted twice | "Lost system audio. Trying to reconnect…" → "Couldn't reconnect to system audio. Your microphone is still recording." | `Open Log` |
| Screen keyframes sidecar crashed | Card snapshot line turns orange: "Snapshots stopped" | — | Click → restarts; if it fails, "Snapshots unavailable for the rest of this meeting" |
| Disk below 500 MB | Problem HUD at recording start or when crossed | "Running out of disk space. Recording will stop at 200 MB free." | `Open Storage settings` |
| Disk full | Recording stops cleanly; Finishing runs; Ready HUD says "Saved what fit" | — | `Review` |
| Model missing or failed to load | Detected HUD's Record is still enabled; card shows "Transcription off: speech model not installed. Snapshots and audio layout are still recorded." | — | `Open Models settings` |
| Diarization failed | Finishing card → "Couldn't separate speakers this time; names from Teams were kept." | — | Review `⋯` → `Re-run speaker identification` |
| Meeting folder unreadable (moved/deleted externally) | Row stays in Recent with `tertiaryLabel` text and a ⚠; clicking opens a sheet in the Review window | "This meeting's files were moved or deleted." | `Reveal expected location` · `Remove from list` |
| MCP binary missing / not executable | Claude tab status row red | "Server binary not found at …" | `Reinstall` (copies from bundle) |
| Delete meeting | Native `NSAlert` sheet, the only modal in the app | "Delete 'Q4 planning with Priya'? The transcript and 14 snapshots are moved to the Trash." | `Delete` (destructive red) · `Cancel`. Files go to `~/.Trash`, recoverable. |

Error text uses the DESIGN.md tone: state what happened, what still works, what to do. No exclamation marks, no "Oops".

---

## 7. Keyboard shortcuts

Global (registered via `tauri-plugin-global-shortcut`, rebindable in Settings → General):

| Keys | Action |
|---|---|
| `⌃⌥⌘R` | Start recording now / Stop recording. While a Detected HUD is visible: Record. |
| `⌃⌥⌘M` | Open the popover (focus goes to the search field). Press again to close. |

Popover (when open; it is key while open):

| Keys | Action |
|---|---|
| Type any character | Starts searching |
| `↓ ↑` | Move through Recent / results |
| `↩` | Open selected (or first) meeting |
| `⌘↩` | Open selected meeting with list column shown |
| `Esc` | Clear search if non-empty, else close popover |
| `Space` | Pause / resume (while recording) |
| `⌘.` | Stop recording |
| `⌘,` | Settings |
| `⌘Q` | Quit (asks only if recording: "Stop recording and quit?") |

Review window:

| Keys | Action |
|---|---|
| `⌘⇧L` | Show / hide list column (Library) |
| `⌘F` | Search within this meeting (filters transcript, highlights, `↩`/`⇧↩` to step) |
| `⌘⇧F` | Search all meetings (shows list column with search focused) |
| `⌘⌥T` | Focused transcript mode (hide snapshots) |
| `← →` | Previous / next snapshot (when snapshot pane or lightbox focused) |
| `⌥← ⌥→` | Previous / next speaker change in transcript |
| `Space` | Open / close snapshot lightbox |
| `J K` | Next / previous segment (vim-style, because the hands are already on the keyboard) |
| `⌘L` | Jump to live (live mode) |
| `⌘R` | Rename selected speaker |
| `⌘⇧C` | Copy current segment with frame reference |
| `⌘⌥C` | Copy whole transcript as Markdown |
| `⌘E` | Export Markdown… |
| `⌘⌫` | Delete meeting (sheet) |
| `⌘1…9` | Select nth meeting in list column |
| `⌘W` | Close window |

Settings: `⌘1…6` switch tabs; `⌘W` closes.

Onboarding: `↩` = primary button; `Esc` on step 2 = Set up later.

---

## 8. Component inventory

React + TypeScript, framer-motion, no component library. Each component maps to a macOS control it imitates. Native-looking primitives are shared; surfaces compose them.

**Primitives (`ui/`)**
- `Material` — wraps a region whose window has an NSVisualEffectView behind it; sets `background: transparent` and the appropriate text colours. Props: `kind: "popover" | "hud" | "sidebar" | "window"`.
- `Group` — inset grouped list container: 10 pt radius, `controlBackgroundColor`, 1 px separators between children. Used by Recent, Settings, Onboarding permissions, rename popover.
- `Row` — 44/56 pt row with leading icon slot, title, subtitle, trailing slot; hover and selected styles; `onContextMenu`.
- `Caption` — 11 pt uppercase-free section header (macOS no longer uppercases; System Settings uses sentence case in secondaryLabel). Kept lowercase-sentence for fidelity.
- `Button` — variants `default` (accent filled, white text), `secondary` (bezel), `destructive`, `link`. Press scale with `snap`.
- `Toggle`, `Radio`, `Checkbox`, `Select` (NSPopUpButton look), `SearchField`, `TextField`, `SegmentedControl`.
- `StatusPill` — Granted / Not granted / Denied / Installed with coloured dot.
- `Symbol` — SF Symbol by name via the system `SF Pro` glyph font fallback, with a bundled SVG subset for the ~30 symbols used.
- `Kbd` — keyboard shortcut rendering with proper glyphs `⌃⌥⇧⌘`.
- `Spinner`/`Ring` — determinate ring (finishing) and indeterminate (never shown in popover).
- `Tooltip` — native-timing (1 s delay), 11 pt.

**Live (`live/`)**
- `Waveform` — canvas, 32 pt tall, 60 bars, fed by `audio://level` events at 20 Hz; Voice Memos styling, `labelColor` bars, red tint while recording.
- `RecordingTimer` — tabular 13 pt, `hh:mm:ss` collapsing to `mm:ss` under an hour.
- `LiveSpeakerLine` — "▸ Sam is speaking" with speaker crossfade.
- `LastSegments` — two-line tail of finalised segments.

**Popover (`popover/`)**
- `StatusCard` — state machine renderer: `Idle | Detected | Countdown | Recording | Paused | Finishing | Problem`. Owns the `layout` spring.
- `RecentList` — 5 rows from cache; `MeetingRow`.
- `SearchResults` — FTS hits; `HitRow` with snippet highlighting.
- `PopoverFooter`.

**HUD (`hud/`)**
- `HudShell` — 320 × 76 panel content, icon slot, two text lines, up to two buttons.
- `DetectedHud`, `CountdownHud`, `ReadyHud`, `ProblemHud`.
- `RecordingPill` — the 160 × 36 morph target.

**Review (`review/`)**
- `ReviewWindow` — layout grid, list column toggle, focused mode.
- `MeetingHeader` — editable title, meta line, `ParticipantChip`.
- `Transcript` — virtualised (`@tanstack/react-virtual`), `SpeakerBlock`, `Segment`, `PartialSegment`, `CurrentBar`, `JumpToLive`.
- `SpeakerLabel` — click → `RenamePopover`.
- `SnapshotPane` — `CurrentFrame`, `FrameCaption`, `Filmstrip`, `FilmstripThumb`.
- `Scrubber` — ticks, playhead, drag handling, optional `SpeakerLanes`.
- `Lightbox` — shared-element with `layoutId`.
- `MeetingList` — sidebar column: `DayGroup`, `MeetingRow` (shared with popover), `ListSearch`.
- `PlayheadProvider` — context holding `playhead_ms`, `driver: "scroll" | "frame" | "scrubber" | "live" | "seek"`, and `setPlayhead`.

**Settings (`settings/`)**
- `SettingsWindow`, `TabBar`, `GeneralPane`, `RecordingPane`, `ModelsPane` (`ModelRow` with download progress), `StoragePane`, `PermissionsPane` (`PermissionRow`), `ClaudePane` (`CodeBlock` with copy, `ConnectionTest`).
- `ShortcutRecorder` — click, press keys, shows `Kbd`.

**Onboarding (`onboarding/`)**
- `OnboardingWindow`, `StepWelcome`, `StepPermissions` (reuses `PermissionRow`), `StepModels`, `PageDots`.

**Infrastructure (`app/`)**
- `useSystemAppearance` — mirrors light/dark, accent colour name, Reduce Motion and Reduce Transparency from Rust (`NSApp.effectiveAppearance`, `NSColor.controlAccentColor`, `NSWorkspace` accessibility flags) into `data-*` attributes on `<html>`.
- `useTauriEvents` — typed subscriptions: `state://changed`, `transcript://segment`, `transcript://partial`, `frames://kept`, `speaker://active`, `audio://level`, `permissions://changed`.
- `motion.ts` — the spring presets in §5 and a `useReducedMotion`-aware `m()` wrapper that swaps springs for fades.

Native (Rust/Swift, not React) pieces that the UI depends on: `NSStatusItem` with custom view for the glyph; `NSPopover` hosting a Tauri webview; `NSPanel` HUD hosting a second webview; context `NSMenu`; `NSAlert` for delete; `NSVisualEffectView` via `window-vibrancy`; global shortcuts via `tauri-plugin-global-shortcut`.

---

## 9. Design tokens

### 9.1 Colours

Mapped to macOS semantic colours. WebKit exposes `-apple-system-*` named colours in WKWebView; the standard `AccentColor` system colour follows the user's accent setting. Hard-coded fallbacks are the Sonoma light values and are only hit outside WebKit (dev in a browser).

```css
:root {
  /* text */
  --label:            -apple-system-label;              /* #000000 d9 */
  --label-2:          -apple-system-secondary-label;    /* #3c3c43 99 */
  --label-3:          -apple-system-tertiary-label;     /* #3c3c43 4d */
  --label-4:          -apple-system-quaternary-label;   /* #3c3c43 2e */
  --label-on-accent:  -apple-system-alternate-selected-text; /* white */

  /* surfaces */
  --bg-window:        -apple-system-window-background;      /* #ececec */
  --bg-control:       -apple-system-control-background;     /* #ffffff */
  --bg-text:          -apple-system-text-background;        /* #ffffff */
  --bg-under-page:    -apple-system-under-page-background;
  --bg-selected:      -apple-system-selected-content-background;             /* accent */
  --bg-selected-weak: -apple-system-unemphasized-selected-content-background;/* #dcdcdc */
  --separator:        -apple-system-separator;              /* #000000 1a */
  --grid:             -apple-system-grid;

  /* accent, follows System Settings → Appearance */
  --accent:           AccentColor;
  --accent-text:      AccentColorText;
  --accent-weak:      color-mix(in srgb, AccentColor 18%, transparent);  /* flash, hover on accent rows */

  /* semantic status, system palette so they match other apps */
  --red:              -apple-system-red;      /* recording */
  --orange:           -apple-system-orange;   /* warning, paused-ish problems */
  --amber:            -apple-system-yellow;   /* paused */
  --green:            -apple-system-green;    /* granted, ok */
  --gray:             -apple-system-gray;

  /* materials: the webview is transparent over NSVisualEffectView; these are
     the fallbacks when Reduce Transparency is on (data-reduce-transparency) */
  --material-popover: transparent;
  --material-hud:     transparent;
  --material-sidebar: transparent;
  --hairline:         0.5px solid var(--separator);
}

:root[data-reduce-transparency="true"] {
  --material-popover: var(--bg-window);
  --material-hud:     var(--bg-window);
  --material-sidebar: var(--bg-window);
}

/* Dark mode comes from the semantic colours automatically. Only hard fallbacks change. */
@supports not (color: -apple-system-label) {
  :root {
    --label: rgba(0,0,0,.85); --label-2: rgba(60,60,67,.6); --label-3: rgba(60,60,67,.3);
    --label-4: rgba(60,60,67,.18); --bg-window: #ececec; --bg-control: #fff; --separator: rgba(0,0,0,.1);
    --accent: #007aff; --accent-text: #fff; --red: #ff3b30; --orange: #ff9500; --amber: #ffcc00; --green: #34c759;
  }
  @media (prefers-color-scheme: dark) {
    :root {
      --label: rgba(255,255,255,.85); --label-2: rgba(235,235,245,.6); --label-3: rgba(235,235,245,.3);
      --label-4: rgba(235,235,245,.18); --bg-window: #1e1e1e; --bg-control: #2a2a2a; --separator: rgba(255,255,255,.1);
      --accent: #0a84ff; --red: #ff453a; --orange: #ff9f0a; --amber: #ffd60a; --green: #30d158;
    }
  }
}
```

Usage rules:
- `--accent` appears on: default buttons, selection, the current-segment bar, filmstrip ring, scrubber playhead, unseen dots, links. Nowhere else. In particular, no accent in the transcript text, no accent in the glyph bars.
- `--red` means recording and destructive, nothing else.
- The HUD and popover text is `--label` over the material; never set a background on text in material surfaces.
- "Me" in the transcript is `--label-2`. All other speakers `--label`.

### 9.2 Type scale

`font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui;` `font-feature-settings: "tnum"` on anything numeric.

| Token | Size / line | Weight | Use |
|---|---|---|---|
| `--t-large-title` | 22 / 28 | 600 | Review header title, onboarding headings |
| `--t-title` | 15 / 20 | 600 | HUD first line (13 semibold at 76 pt panel, 15 if panel grows), settings group titles |
| `--t-body` | 13 / 18 | 400 | everything: transcript, rows, buttons, settings |
| `--t-body-medium` | 13 / 18 | 500 | row titles, speaker labels |
| `--t-body-semibold` | 13 / 18 | 600 | HUD headline, status card headline |
| `--t-caption` | 11 / 14 | 400 | captions, subtitles, timestamps, footnotes, menu-bar timer |
| `--t-caption-medium` | 11 / 14 | 500 | section captions, tab labels |
| `--t-mono` | 11 / 16 | 400 | `ui-monospace, "SF Mono"` for the Claude config block only |

Letter-spacing is left to the system font. No uppercase transforms anywhere.

### 9.3 Spacing

4 pt base. `--s-1: 4px; --s-2: 8px; --s-3: 12px; --s-4: 16px; --s-5: 20px; --s-6: 24px; --s-8: 32px`.

- Popover outer padding 12; gap between card / search / list 12; row horizontal padding 12; row vertical 8 (56 pt rows), 10 (44 pt rows).
- HUD padding 12 / 14; button gap 8.
- Review header padding 20 horizontal, 16 top; columns gap 16; transcript gutter 48 + speaker column 72 + 12 gap.
- Settings form: 20 horizontal, groups gap 20, row height 40 (text) / 44 (with control), caption margin-bottom 6.

### 9.4 Radii

| Token | Value | Use |
|---|---|---|
| `--r-group` | 10px | inset grouped lists, status card, snapshot frame, code block |
| `--r-hud` | 12px | HUD panel, popover corner (NSPopover sets its own; content radius matches) |
| `--r-control` | 6px | buttons, text fields, search field, segmented |
| `--r-thumb` | 4px | filmstrip thumbs |
| `--r-pill` | 999px | status pills, recording pill, jump-to-live |
| `--r-row` | 6px | hover/selection inside groups (System Settings uses ~5–6) |

### 9.5 Materials and shadows

| Surface | NSVisualEffectMaterial | Blending | Notes |
|---|---|---|---|
| Popover | `.popover` | behindWindow | NSPopover supplies it; our webview is transparent. |
| HUD | `.hudWindow` | behindWindow | plus `NSWindow.hasShadow = true`; corner 12 via `NSPanel` mask. |
| Review list column | `.sidebar` | behindWindow | only the column; detail area is `windowBackgroundColor`. |
| Review detail, Settings, Onboarding | none | — | opaque `--bg-window`; groups `--bg-control`. |
| Lightbox backdrop | none | — | `--bg-window` at 92% opacity via CSS; no blur, keeps the slide crisp. |

Shadows: none drawn in CSS except `0 0 0 0.5px var(--separator)` hairlines on groups when Reduce Transparency is on, and `0 1px 2px rgba(0,0,0,.08)` on the floating `↓ Jump to live` pill. Windows and panels get their shadows from AppKit.

### 9.6 Iconography

SF Symbols, 16 pt in rows and toolbar, 20 pt in HUD, 13 pt inline. Names used: `waveform` (app glyph, custom-drawn 5-bar variant), `record.circle`, `pause.fill`, `stop.fill`, `checkmark.circle.fill`, `exclamationmark.triangle.fill`, `magnifyingglass`, `gearshape`, `sidebar.left`, `arrow.up.left.and.arrow.down.right`, `ellipsis.circle`, `rectangle.dashed`, `person.2`, `mic`, `rectangle.inset.filled.and.person.filled`, `accessibility`, `square.and.arrow.down`, `doc.on.doc`, `xmark.circle.fill`, `chevron.left/right`.

---

## 10. Decisions this concept makes that DESIGN.md left open

- **Detection default: Ask, via HUD**, with Auto-record (3 s cancel) one radio button away. "Do nothing" exists for people who want manual only.
- **No Dock icon by default** (`LSUIElement`). Toggle in General for people who want ⌘-Tab access to the Review window; when on, the Dock icon's badge shows nothing, ever.
- **Stop auto-ends 10 s after the Teams call surface disappears.** The grace period is visible and cancellable in the popover card.
- **Library is a column in the Review window**, not a window of its own. Three-column Notes layout is therefore reached by `⌘⇧L`, and the default opening state is two-column (transcript + snapshots).
- **The popover never shows a spinner and never shows the partial transcript.** Finalised segments and a "who is speaking" line are what you glance at.
- **Audio off by default**, as DESIGN.md says; the popover card never mentions audio files.
- **Speaker rename is per meeting**; cross-meeting suggestions come from recent participant names, not voice matching.
- **Deletion goes to Trash** and is the only modal in the app.
- **Orukeet is the default model**; whisper is a download row in Models, with the honest caveat that it is not live.

The point of the whole concept: on a normal workday Mihir should touch this app zero times, see a red dot in the corner of his eye when it matters, and find the meeting waiting for him when he asks Claude about it.
