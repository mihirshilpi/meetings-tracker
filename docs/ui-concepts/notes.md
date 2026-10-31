# UI Concept: "Shelf"

A Notes / Voice Memos style three-column app for Meetings Tracker. Browse-first. The app is a shelf of meetings you flip through; recording is a thing that happens to the shelf, not a mode you enter.

Status: concept v1, 2026-10-31. Companion to `docs/DESIGN.md` §3.1.

---

## 0. Thesis

The owner has 99% of his meetings in Teams, and the app's only job during a call is to stay out of the way. The work happens afterwards: "what did Priya say about the deadline", "which slide had the numbers", "who was in that call last Tuesday". So the UI is optimised for the *after*: finding, scanning, and re-reading. Everything about live capture is compressed into one row at the top of the list and one pill in the menu bar.

Three rules, in priority order:

1. **Find in under two seconds.** Search is one keystroke away from everywhere (`⌘F`), results are grouped by meeting, and a hit lands you on the exact transcript line with its snapshot showing.
2. **Nothing moves unless you moved it.** Live transcript grows, the duration ticks, the waveform breathes. Everything else is still. No toasts inside the window, no badges that pulse, no auto-scroll that fights you.
3. **Looks like Apple shipped it.** If a control exists in System Settings or Notes we draw it the way they draw it, including the parts people forget: the 1 px hairline separators, the 10 px inset-group radius, the `-apple-system` 13/11 type pair, the sidebar material that lets the wallpaper through.

---

## 1. Information architecture

```
Meetings Tracker (window)
├── Sidebar (column 1, material)
│   ├── Library
│   │   ├── All Meetings
│   │   ├── Today
│   │   ├── This Week
│   │   └── Starred
│   ├── People                      ← one row per known speaker, count badge
│   │   ├── Priya
│   │   ├── Daniel
│   │   └── …
│   └── Trash                        ← 30-day auto-purge
├── Meeting list (column 2)
│   ├── Live row (only while recording / detected)
│   ├── Section headers: Today, Yesterday, This Week, Last Week, Month names
│   └── Meeting rows
├── Detail (column 3)
│   ├── Toolbar: title (editable), date/duration, participants chips, ★, share/export, ⋯
│   ├── Filmstrip (snapshots, horizontal, pinned under toolbar)
│   └── Transcript (speaker-grouped, timestamps, follows filmstrip)
├── Search (⌘F, inline in list column; scope: current sidebar selection)
├── Settings window (⌘,): General · Transcription · Storage · Permissions · Connect to Claude
├── Onboarding window (first run only): Welcome · Microphone · Screen Recording · Accessibility · Models · Done
├── Meeting-detected HUD (separate borderless NSPanel, top-right, non-activating)
└── Menu bar item (status icon + menu)
```

Navigation model: the sidebar filters the list; the list selects the detail. Selection is persistent across launches (last meeting reopens where you left it, including transcript scroll offset). There is no "live view" screen: the live meeting is a row in the list and a detail that happens to be growing.

Data the UI needs that DESIGN.md does not yet name:
- `starred: bool` on `meeting.json`
- `trashed_at: Option<ISO8601>` on `meeting.json`
- `speakers` map on `meeting.json`: `{ "cluster_2": { "name": "Priya", "colour_index": 3 } }` so renames are per-meeting but offered as defaults globally (People view)
- Per-meeting `last_scroll_offset_ms` in a UI-only `~/Library/Application Support/MeetingsTracker/ui-state.json`, never inside the meeting folder

---

## 2. Screens

Window minimum 980 × 600. Default 1240 × 780. Columns: sidebar 220 (resizable 180–300, collapsible with `⌥⌘S`), list 320 (resizable 260–420), detail fills. Unified titlebar (`titleBarStyle: Overlay`, traffic lights inset at 20,20), toolbar content drawn by us at 52 px high.

### 2.1 Main window, idle, a meeting selected

```
┌─────────────────────────────────────────────────────────────────────────────────────────────┐
│ ●●●    ▢ Sidebar      │ 🔍 Search                  ⊕ │ Weekly sync — Platform      ★  ⤓  ⋯  │
│──────────────────────│──────────────────────────────│─────────────────────────────────────────│
│                       │ TODAY                        │ Fri 31 Oct 2026 · 14:02 · 48 min        │
│ Library               │ ┌──────────────────────────┐ │ Priya · Daniel · Me   +2                │
│  ▣ All Meetings   142 │ │ Weekly sync — Platform   │ │                                         │
│  ▣ Today            2 │ │ 14:02  48 min       ▮▮▮▮ │ │ ┌────┐┌────┐┌────┐┌────┐┌────┐┌────┐   │
│  ▣ This Week       11 │ │ Priya, Daniel, Me        │ │ │ ▓▓ ││ ▒▒ ││ ░░ ││ ▓▓ ││ ▒▒ ││ ░░ │ → │
│  ★ Starred          6 │ └──────────────────────────┘ │ │02:10││08:44││12:03││19:30││27:16││41:0│   │
│                       │   1:1 with Daniel            │ └────┘└────┘└────┘└────┘└────┘└────┘   │
│ People                │   10:30  22 min              │  Q3 roadmap.pptx — slide 4              │
│  ◉ Priya           31 │   Daniel, Me                 │─────────────────────────────────────────│
│  ◉ Daniel          27 │ YESTERDAY                    │                                         │
│  ◉ Sam             12 │   Vendor review              │  02:10  Priya                           │
│  ◉ Me             142 │   16:00  35 min              │  So the thing I wanted to flag on the   │
│                       │   Sam, Alex, Me              │  roadmap is the migration date. We said │
│ ─────────────────     │   Design crit                │  mid-November but infra needs two more  │
│  🗑 Trash            3 │   11:00  58 min              │  weeks.                                 │
│                       │   Priya, Sam, Me, +4         │                                         │
│                       │ THIS WEEK                    │  02:31  Me                              │
│                       │   Planning                   │  That pushes QA into the holiday freeze.│
│                       │   …                          │                                         │
│                       │                              │  02:38  Daniel                          │
│                       │                              │  We could split it. Ship the read path  │
│                       │                              │  first, then writes in January.         │
│                       │                              │                                         │
│                       │                              │  ⋮                                      │
│                       │                              │                                         │
│                       │                              │  ─ 08:44 ─ screen changed ─────────── ◧ │
│                       │                              │  08:46  Priya                           │
│                       │                              │  Here's the dependency graph…           │
│ ⚙                     │ 142 meetings · 31.2 GB       │                                    ▲ ▼  │
└─────────────────────────────────────────────────────────────────────────────────────────────┘
```

Details that matter:
- **Sidebar** rows: 16 px icon in a 20 px coloured rounded square (System Settings style), label 13 px, trailing count 11 px secondary. People rows use a 20 px circular avatar with initials in the speaker's colour. Selection: full-width 6 px radius fill in `--fill-selected` (accent at 100% when window focused, `--fill-tertiary` when not), as Notes does.
- **List rows**: 2-line (title 13 px semibold, meta 11 px secondary "14:02 · 48 min", participants 11 px secondary truncated with "+N"). Right side of row 1: a 4-bar mini "density" glyph showing how much talking happened in each quarter of the meeting. It is decorative but useful: a flat meeting looks different to a dense one. Starred meetings show ★ in accent before the title. Row height 64, 10 px horizontal inset, 6 px radius selection like Notes. Section headers are 11 px semibold uppercase secondary with 0.06 em tracking, sticky.
- **Detail toolbar**: title is an inline-editable text field (click to edit, as Notes does with the first line). Below the title: date, start time, duration; then participant chips (avatar + name, 11 px, click → filter People). ★ toggles starred, ⤓ opens Export menu (Markdown, Transcript only, Frames folder, Reveal in Finder), ⋯ opens Rename speakers…, Re-run diarization, Move to Trash.
- **Filmstrip**: 96 × 60 thumbnails, 6 px radius, 8 px gap, horizontally scrolling, pinned under the toolbar. Timestamp caption under each. The current frame (the one whose range contains the transcript line nearest the top of the viewport) gets a 2 px accent ring with 2 px inset. Below the strip, one line: the window title recorded with the current frame ("Q3 roadmap.pptx — slide 4"), 11 px secondary.
- **Transcript**: speaker-grouped. A group is consecutive segments by the same speaker with <4 s gap. Group header: `mm:ss` in 11 px tabular secondary, speaker name 13 px semibold in the speaker's colour (muted variants, see tokens). Body 13 px, line-height 20, max measure 68 ch, left gutter 72 px holding timestamps. Hover a paragraph: it lifts to `--fill-quaternary` and a small `⧉` copy button appears at right. Screen-change markers are inline hairline rows with the frame time and a thumbnail glyph; clicking scrolls the filmstrip.
- **Status bar** under the list: "142 meetings · 31.2 GB" 11 px secondary. Under the sidebar: ⚙ opens Settings.

### 2.2 Main window, recording in progress

```
┌─────────────────────────────────────────────────────────────────────────────────────────────┐
│ ●●●    ▢            │ 🔍 Search                   ⊕ │ ● REC  12:41   ▁▃▅▂▇▃▁▂▅▃▁    ■ Stop  ⋯  │
│─────────────────────│───────────────────────────────│─────────────────────────────────────────│
│ Library             │ ┌───────────────────────────┐ │ Microsoft Teams · started 14:02           │
│  ▣ All Meetings 143 │ │ ● Recording          12:41│ │ Priya · Daniel · Me                       │
│  ▣ Today          3 │ │ Microsoft Teams           │ │                                           │
│  ▣ This Week     12 │ │ Priya, Daniel, Me         │ │ ┌────┐┌────┐┌────┐┌────┐               │
│  ★ Starred        6 │ └───────────────────────────┘ │ │ ▓▓ ││ ▒▒ ││ ░░ ││ ▓▓ │  4 snapshots  │
│                     │ TODAY                         │ │02:10││08:44││10:03││12:30│               │
│ People              │   Weekly sync — Platform      │ └────┘└────┘└────┘└────┘               │
│  …                  │   …                           │  Q3 roadmap.pptx — slide 6                │
│                     │                               │───────────────────────────────────────────│
│                     │                               │  ⋮                                        │
│                     │                               │  12:03  Speaker 2                         │
│                     │                               │  I think the read path is fine but the    │
│                     │                               │  write path needs the new schema first.   │
│                     │                               │                                           │
│                     │                               │  12:30  Priya                             │
│                     │                               │  Right, and that's what slide six is      │
│                     │                               │  sho▍                                     │
│                     │                               │                                           │
│                     │                               │                              ┌──────────┐ │
│                     │                               │                              │ ↓ Latest │ │
│                     │                               │                              └──────────┘ │
└─────────────────────────────────────────────────────────────────────────────────────────────┘
```

- The live row sits above TODAY in its own unlabelled section, with a solid `--accent-red` 8 px dot and a tabular-digit timer. It is not selected by default when the app is opened mid-meeting (rule 2: don't move what the user didn't move). It is selected only if nothing else is.
- The detail toolbar becomes the **HUD pill**: red dot, `REC`, timer, a 120 × 20 live waveform (24 bars, rendered from the mic+system RMS envelope at 20 fps, no spring, no interpolation — bars just follow the signal), and `■ Stop`. The pill is the FaceTime HUD: `--material-hud` with 999 radius, 32 px tall, floating 10 px below the titlebar, centred. The filmstrip and transcript render beneath it unchanged.
- **Partial text** (the recogniser's unfinalised tail) renders in `--label-tertiary` with a 1 px-wide `▍` caret in the speaker colour that blinks at 1 Hz (opacity 1 → 0 with a 0.1 s step, no fade; it is a caret). When the segment finalises the text snaps to `--label-primary` with no transition.
- **Auto-follow**: the transcript auto-scrolls to the bottom only while the user is already at the bottom (within 24 px). The moment they scroll up, following stops and a `↓ Latest` capsule button appears bottom-right (fades in 150 ms). Clicking it or pressing `End` resumes following.
- New snapshot: a thumbnail appends to the filmstrip's right end and the strip scrolls to show it only if the strip's scroll position was already at the end.
- Unnamed clusters show as `Speaker 2` in `--label-secondary` until diarization or AX gives a name; the name replaces the label in place (crossfade 200 ms, the only crossfade in the transcript).

### 2.3 Meeting-detected HUD (separate panel)

A borderless, non-activating `NSPanel` (Tauri window with `decorations: false`, `alwaysOnTop`, `focus: false`, `visibleOnAllWorkspaces`), 360 × 76, positioned 12 px below the menu bar and 12 px from the right edge of the screen that currently has the Teams window. It never steals focus from Teams. It uses `--material-hud` (NSVisualEffectView `.hudWindow`) with a 14 px radius and the standard macOS notification shadow.

```
┌──────────────────────────────────────────────────────────┐
│ ◧  Teams call started                       ┌──────────┐ │
│    Record this meeting?                     │  Record  │ │
│    Mic + system audio + screen snapshots    └──────────┘ │
│                                                 Not now  │
└──────────────────────────────────────────────────────────┘
```

- Icon: the app icon at 32 px, left. Title 13 px semibold, body 11 px secondary, two lines maximum.
- `Record` is a 28 px tall default-style button (accent fill, white text, 6 px radius). `Not now` is 11 px plain text button under it.
- Hover over the panel reveals an `✕` at top-left like a notification.
- **Auto-dismiss after 20 s** if ignored, sliding up and out. It does not nag. The menu bar icon keeps a small dot to say "a meeting is detected and not being recorded"; clicking the menu bar item offers `Record Teams call…` at the top.
- If "Auto-start recording" is enabled in Settings, the HUD instead shows `Recording Teams call` with a `Stop` button and dismisses itself after 4 s.
- `⌘R` while the HUD is visible = Record (the panel is non-activating, so this is a global shortcut registered only while the HUD is showing). `Esc` = Not now.

### 2.4 Menu bar item

Template icon: a 16 px outlined "transcript" glyph (three lines with a dot). States: idle (plain), detected (small accent dot, bottom-right), recording (glyph filled, red when system accent isn't red; otherwise a red dot). While recording, an 11 px tabular `12:41` sits to the right of the glyph (user can hide in Settings).

```
┌─────────────────────────────────┐
│ ● Recording · Teams · 12:41     │   ← title row, disabled, 11 px
│   Priya, Daniel, Me             │
│   4 snapshots                   │
│─────────────────────────────────│
│ Stop Recording            ⌘⇧R   │
│ Open Live Transcript            │
│─────────────────────────────────│
│ Recent                          │
│   Weekly sync — Platform  14:02 │
│   1:1 with Daniel         10:30 │
│   Vendor review     yesterday   │
│─────────────────────────────────│
│ Open Meetings Tracker      ⌘O   │
│ Settings…                  ⌘,   │
│ Quit                       ⌘Q   │
└─────────────────────────────────┘
```

Idle variant: the title row reads `Not recording` and the first action is `Start Recording Manually`. Detected variant: title `Teams call detected`, first action `Record Teams Call  ⌘R`.

### 2.5 Search

`⌘F` focuses the search field at the top of the list column (it is always visible; focusing just gives it the ring). Scope is the current sidebar selection ("Search in Starred"), with a scope segmented control appearing below the field once there is text: `This selection · All`.

```
│ 🔍 migration date                  ✕ │
│ ( This selection ) ( All )           │
│──────────────────────────────────────│
│ 3 MEETINGS · 7 RESULTS               │
│ ┌──────────────────────────────────┐ │
│ │ Weekly sync — Platform  Fri      │ │
│ │ 02:10 Priya  …flag on the roadmap│ │
│ │   is the **migration date**. We… │ │
│ │ 19:30 Daniel …if the **migration**│ │
│ │   **date** slips we…             │ │
│ └──────────────────────────────────┘ │
│   Planning                 Mon      │
│   04:12 Me   …**migration** can't… │
│   …                                  │
```

- Results are grouped by meeting; each group shows up to 3 hits with speaker, time and a snippet with the match bolded (FTS5 `snippet()`), plus "+N more" expanding inline.
- Selecting a hit opens the meeting, scrolls the transcript so the hit is at 1/3 viewport height, highlights the matched words with `--fill-highlight` (yellow at 35%, like Safari find), and scrolls the filmstrip to the frame active at that time. `⌘G` / `⇧⌘G` step through hits in the current meeting; the detail toolbar shows `3 of 7` with ‹ › while a search is active.
- Search also matches titles, participant names, and frame window titles (so "roadmap.pptx" finds the meeting where that file was shared, landing on that frame).
- Escape clears search and restores the list to the previous scroll position.

### 2.6 People view

Selecting a person in the sidebar filters the list to meetings they appear in, and the detail gains a header strip:

```
│ ◉ Priya                                        Rename…  Merge…  │
│ 31 meetings · 14 h 20 min speaking · first seen 12 Mar 2026     │
```

- `Rename…` applies to the global name (every meeting where cluster → "Priya" is mapped). `Merge…` lets you say "Speaker 3 in these 4 meetings is Priya" by picking from a list of unnamed clusters, with a 1-line transcript sample per cluster so you can recognise the voice by what it said.
- The list rows in a People view show that person's first line in the meeting as the preview instead of the participant list.

### 2.7 Speaker rename (popover)

Click a speaker name anywhere in the transcript → popover anchored to the name:

```
┌────────────────────────────────┐
│ Speaker 2                      │
│ ┌────────────────────────────┐ │
│ │ Priya                    ↩ │ │   ← text field, prefilled suggestions below
│ └────────────────────────────┘ │
│ Suggestions                    │
│  ◉ Priya        in 31 meetings │
│  ◉ Priyanka     in 2 meetings  │
│────────────────────────────────│
│ ( This meeting ) ( Everywhere )│
│ 14 segments · 6 min 12 s       │
└────────────────────────────────┘
```

- Suggestions come from AX names seen in this meeting that aren't yet assigned, then from the global People list by frequency.
- `Everywhere` is only shown if the voice embedding (CAM++ centroid) matches a cluster in other meetings above threshold; the count shows what it would touch.
- Enter commits. All matching speaker labels in the open transcript change in place with the 200 ms crossfade; nothing scrolls.

### 2.8 Trash

Same list layout. Rows show `Deleted 3 days ago · purges in 27 days` as the second line. Detail shows the meeting read-only with a banner bar under the toolbar: `This meeting is in the Trash.  [ Put Back ]  [ Delete Now ]`. `Empty Trash…` is a button in the list status bar, confirmed by a standard sheet.

### 2.9 Settings (⌘,)

A separate 720 × 520 window styled as System Settings: sidebar on the left (material), scrolling inset grouped forms on the right. Five panes.

```
┌─────────────────────────────────────────────────────────────────────┐
│ ●●●  Settings                                                       │
│──────────────┬──────────────────────────────────────────────────────│
│ ⚙ General    │ General                                              │
│ ▤ Transcrip… │ ┌──────────────────────────────────────────────────┐ │
│ ▣ Storage    │ │ When a Teams call starts     ( Ask ▾ )           │ │
│ ◐ Permissions│ │─────────────────────────────────────────────────│ │
│ ✦ Connect to │ │ Also watch                  Zoom ☐ Meet ☐ FaceTime☐│ │
│   Claude     │ │─────────────────────────────────────────────────│ │
│              │ │ Show timer in menu bar                      (●)  │ │
│              │ │─────────────────────────────────────────────────│ │
│              │ │ Launch at login                             (●)  │ │
│              │ └──────────────────────────────────────────────────┘ │
│              │ SNAPSHOTS                                            │
│              │ ┌──────────────────────────────────────────────────┐ │
│              │ │ Capture shared screen                       (●)  │ │
│              │ │ Check every                 ( 5 seconds ▾ )      │ │
│              │ │ Sensitivity           Fewer ─────●───── More     │ │
│              │ └──────────────────────────────────────────────────┘ │
│              │ Only frames that look different from the last one   │
│              │ are kept. "More" keeps subtler changes.             │
└──────────────┴──────────────────────────────────────────────────────┘
```

**Transcription**
```
│ ENGINE                                                             │
│ ┌────────────────────────────────────────────────────────────────┐ │
│ │ ◉ Orukeet v0.1.0 (streaming)        Installed · 670 MB  ✓     │ │
│ │ ○ Whisper large-v3-turbo            Not installed · 1.6 GB  ⤓ │ │
│ └────────────────────────────────────────────────────────────────┘ │
│ Orukeet transcribes live. Whisper is slower and not live, but      │
│ punctuates better; it runs after the meeting if selected.          │
│ SPEAKERS                                                           │
│ ┌────────────────────────────────────────────────────────────────┐ │
│ │ Read speaker names from Teams                            (●)   │ │
│ │ Separate voices (diarization)                            (●)   │ │
│ │ Models: pyannote 3.0 · CAM++ · Silero VAD      Installed  ✓    │ │
│ └────────────────────────────────────────────────────────────────┘ │
│ ┌────────────────────────────────────────────────────────────────┐ │
│ │ Found models from OpenWhispr          [ Link ]  [ Copy 1.1 GB ]│ │
│ └────────────────────────────────────────────────────────────────┘ │
```

**Storage**
```
│ ┌────────────────────────────────────────────────────────────────┐ │
│ │ Location   ~/Library/Application Support/MeetingsTracker       │ │
│ │                                     [ Change… ] [ Show in Finder ]│
│ │─────────────────────────────────────────────────────────────── │ │
│ │ ▓▓▓▓▓▓▓▓▓▓▓▓▓▓░░░░░░░░░░░░  31.2 GB used of 494 GB free        │ │
│ │ ■ Snapshots 28.1 GB  ■ Transcripts 0.4 GB  ■ Audio 2.7 GB      │ │
│ └────────────────────────────────────────────────────────────────┘ │
│ ┌────────────────────────────────────────────────────────────────┐ │
│ │ Keep audio recordings                                   ( )    │ │
│ │ Empty Trash automatically after        ( 30 days ▾ )           │ │
│ └────────────────────────────────────────────────────────────────┘ │
```

**Permissions**
```
│ ┌────────────────────────────────────────────────────────────────┐ │
│ │ 🎤 Microphone              Your voice                Granted ✓ │ │
│ │ 🖥 Screen Recording        Others' audio + snapshots Granted ✓ │ │
│ │ ♿ Accessibility           Speaker names        [ Open Settings ]│ │
│ └────────────────────────────────────────────────────────────────┘ │
│ macOS asks for these once. If you denied one, open System Settings │
│ › Privacy & Security and turn on Meetings Tracker.                 │
```
Status re-checks every 2 s while the pane is visible and when the window regains focus, so flipping the toggle in System Settings is reflected without relaunch (for Screen Recording macOS may still require a relaunch; we say so inline when `CGPreflightScreenCaptureAccess` disagrees with the TCC db).

**Connect to Claude**
```
│ Claude can read your meetings through MCP. Nothing is uploaded      │
│ until Claude asks for a specific meeting.                           │
│ ┌────────────────────────────────────────────────────────────────┐ │
│ │ Claude Desktop                                     [ Copy ]    │ │
│ │ {                                                              │ │
│ │   "mcpServers": { "meetings": {                                │ │
│ │     "command": "/Applications/Meetings Tracker.app/…/meetings-mcp"│
│ │ } } }                                                          │ │
│ │─────────────────────────────────────────────────────────────── │ │
│ │ Claude Code                                        [ Copy ]    │ │
│ │ claude mcp add meetings -- "/Applications/…/meetings-mcp"      │ │
│ └────────────────────────────────────────────────────────────────┘ │
│ ┌────────────────────────────────────────────────────────────────┐ │
│ │ Status    Claude Desktop connected · last read 2 min ago  ●    │ │
│ └────────────────────────────────────────────────────────────────┘ │
```
Code blocks use SF Mono 11 px on `--fill-quaternary` with 6 px radius. `Copy` turns into `Copied ✓` for 1.5 s. Status is derived from a heartbeat file the MCP binary touches.

### 2.10 First-run onboarding

A fixed 560 × 440 window, no sidebar, one idea per page, `Continue` bottom-right, page dots bottom-centre. Pages slide horizontally (see motion). The window is the only place we ever use a hero illustration: a 160 px app-icon-style glyph.

```
Page 1  Welcome
┌────────────────────────────────────────────────────┐
│                                                    │
│                     [ icon ]                       │
│          Meetings Tracker records your             │
│          Teams calls as searchable text.           │
│                                                    │
│   Everything stays on this Mac. No account, no     │
│   cloud. Claude can read meetings if you let it.   │
│                                                    │
│                  · · · · ·          [ Continue ]   │
└────────────────────────────────────────────────────┘

Page 2  Microphone
┌────────────────────────────────────────────────────┐
│  🎤                                                │
│  Microphone                                        │
│  To transcribe what you say.                       │
│                                                    │
│  ┌──────────────────────────────────────────────┐  │
│  │ Microphone                   [ Allow Access ]│  │   ← triggers the system prompt
│  └──────────────────────────────────────────────┘  │
│                                                    │
│  Skip for now                 · ● · · ·  [ Continue ]│
└────────────────────────────────────────────────────┘

Page 3  Screen Recording       (same layout; copy: "To hear the other people and
                                capture what they share. macOS bundles both under
                                Screen Recording.")  Button → opens System Settings
                                pane directly; row flips to Granted ✓ when TCC changes.
Page 4  Accessibility          ("To read who is speaking from the Teams window.
                                Without it, speakers are labelled Speaker 1, 2, …
                                and you can name them later.")
Page 5  Models                 Found Orukeet + diarization models in OpenWhispr →
                                [ Link ] [ Copy ]  or  [ Download 670 MB ] with inline
                                progress bar. Continue disabled until an engine exists.
Page 6  Done                   "Join a Teams call and we'll ask to record."
                                [ Open Meetings Tracker ]
```

`Continue` is always enabled on permission pages (skipping is allowed; Permissions in Settings catches up). The Done page's primary button also offers a `Start a test recording` secondary action that records 10 s and shows the transcript in place, so the user sees it work before the first real meeting.

---

## 3. Teams call lifecycle, exactly

Detection source: `NSWorkspace` running-apps + the Teams AX tree (a window whose AX title matches `/\| Microsoft Teams$/` and contains a "Leave" button, or whose CoreAudio process starts outputting). Polled at 1 Hz; detection latency target ≤ 3 s from the call connecting.

| # | Phase | Backend event | Menu bar | HUD panel | Main window (if open) | Sound |
|---|---|---|---|---|---|---|
| 1 | Idle | — | plain glyph | hidden | normal library | — |
| 2 | Detected | `call_detected{app, title, participants?}` | glyph + accent dot | slides in from top edge (y −20 → 0, spring 400/30) with `Record` default | nothing changes except a new list row above TODAY: `◧ Teams call detected · Record`, grey dot, no timer | none (Teams already made a sound) |
| 3 | Prompt ignored 20 s | — | dot stays | slides out | row stays with `Record` button | — |
| 4 | Record pressed (HUD, row, menu bar, or `⌘R`) | `recording_started{id}` | filled glyph + timer | morphs: `Record` → `■ Stop`, copy → `Recording Teams call`, then slides out after 4 s | row becomes live row: dot turns red, timer starts at 00:00; detail (if this row is selected) shows HUD pill | one soft tick (the system "Tink" at −12 dB); off by default in Settings |
| 5 | Recording | `segment{…}`, `frame{…}`, `speaker{…}` at their natural rates | timer ticks | hidden | live row title updates when a title can be inferred (first AX window title that isn't "Microsoft Teams"); transcript grows; filmstrip appends | — |
| 6 | Permission missing mid-flow | `permission_required{kind}` | glyph + red `!` | re-appears: `Screen Recording needed to hear others · [Open Settings]`, no auto-dismiss | live row shows `⚠ Mic only` sub-label; detail shows an inline banner under the pill | — |
| 7 | Teams call ends (Leave button gone / audio process stops for 10 s) | `call_ended` → recording stops automatically, `recording_finished{id}` | timer disappears, glyph shows a small progress ring while diarization runs | `Meeting saved · 48 min · 6 snapshots · [Open]`, auto-dismiss 8 s | live row moves into TODAY as a normal row with a transient `Processing…` meta line and a 2 px indeterminate bar under the row; the HUD pill in detail collapses into the normal toolbar | — |
| 8 | Diarization done (typically 5–30 s) | `meeting_ready{id}` | plain glyph | hidden | `Processing…` becomes `48 min`; speaker labels in the transcript update in place; participants line populates | — |
| 9 | Stop pressed manually while call continues | `recording_finished` | as 7 | as 7 | as 7, plus the detected row reappears (grey) because Teams is still in a call; no re-prompt HUD | — |

What the user sees when they are busy in Teams and glance at the app:

- **At the menu bar** (most common glance): a filled glyph and `12:41`. That is the whole promise: "it's recording, it's been 12 minutes". If the glyph is plain and has a dot, it isn't recording and it noticed a call. If there is a red `!`, something needs them.
- **At the main window on another display**: the live row at the top with a red dot and a timer, and if it's selected, the transcript's last few lines plus the current slide thumbnail. Everything is legible from across a desk: the HUD pill timer is 13 px semibold tabular, the transcript is 13 px, the thumbnail is 96 px wide. Nothing animates to attract attention except the waveform and the caret.
- **If they `⌘Tab` to the app mid-call**: the window opens where it was. If the live row wasn't selected, it stays unselected; a 1-line capsule `● Recording · 12:41 · Show` sits at the bottom of the detail column so they can jump without losing their place.

Decision defaults (override in Settings › General):
- `When a Teams call starts`: Ask (HUD) · Always record · Never (menu bar dot only)
- Auto-stop when the call ends: always on; the only choice is a 10 s grace so a dropped-and-rejoined call continues the same meeting (we merge if the same Teams window title reappears within 60 s).

---

## 4. Transcript + snapshot sync

The model: frames have `offset_ms`; segments have `offset_ms` and `duration_ms`. A frame *covers* the interval from its offset to the next frame's offset. The transcript is the master timeline; the filmstrip follows it.

**Reading (idle)**
- As the transcript scrolls, the "anchor line" is the segment whose top edge is nearest to 1/3 of the viewport height. The filmstrip's active thumbnail is the frame covering `anchor.offset_ms`. Active ring moves with a spring (see motion); the strip scrolls horizontally so the active thumbnail is fully visible, scrolling by the minimum distance, never centring (centring makes the strip jitter on every paragraph).
- Inline screen-change markers in the transcript (`─ 08:44 ─ screen changed ─ ◧`) are the frames rendered in the flow, so you can see where the slide changed while reading. Hover a marker: a 240 × 150 preview pops above it (popover, 120 ms fade, no spring).
- Clicking a thumbnail scrolls the transcript so the first segment at or after that frame's offset is at 1/3 viewport, with the matched segment group flashing `--fill-highlight` once (300 ms fade out). The filmstrip does not re-scroll in response to its own click.
- Clicking a thumbnail twice (or pressing `Space` with it focused) opens Quick Look-style lightbox: the frame at full size on `--material-hud` scrim, with `‹ ›` and the transcript lines from that frame's interval rendered in a 320 px panel on the right. `Esc` closes. Arrow keys step frames; the transcript panel updates.
- Timestamps in the gutter are clickable: `⌥`-click copies a Markdown link `[02:10](meeting://id?t=130000)` for pasting into Claude.

**Live**
- New frames append; the active ring stays on the frame covering the anchor line. While auto-following, the anchor is the last finalised segment, so the ring sits on the newest frame; when the user scrolls up and following stops, the ring goes back to the frame their reading position is in, and the newest frame simply sits at the right end with a subtle 4 px accent dot under its timestamp to say "new since you looked". The dot clears when that frame becomes active once.
- Frames arrive with `window_title`; the caption under the strip shows the active frame's title, truncated middle.

**Scrubbing**
- A thin 2 px timeline bar runs across the bottom of the filmstrip spanning the meeting duration, with frame ticks and speaker-coloured talk bands (same data as the list row's density glyph, at full width). Dragging a playhead on it scrolls the transcript live (throttled to animation frames) and snaps the filmstrip. This is the fastest way to "go to minute 30".

**Export fidelity**
- `transcript.md` keeps `![08:44](frames/000123.jpg)` lines at the same positions as the inline markers, so what you see in the app is what Claude reads over MCP.

---

## 5. Motion spec

Principle: springs for things that move position or size; short linear-ish fades for things that appear in place; nothing for things that update their text.

Two springs, defined once in `motion.ts`:

```ts
export const spring = {
  ui:     { type: "spring", stiffness: 400, damping: 30, mass: 1 },         // ≈ 320 ms settle; buttons, rings, popovers, HUD slide
  layout: { type: "spring", stiffness: 170, damping: 26, mass: 1 },         // ≈ 550 ms settle; column resize, list reflow, sheet
  fade:   { duration: 0.15, ease: [0.25, 0.1, 0.25, 1] },                    // appear/disappear in place
  fadeSlow: { duration: 0.2, ease: [0.25, 0.1, 0.25, 1] },
};
```

| Element | Animates | Spring / duration | Notes |
|---|---|---|---|
| Meeting-detected HUD | y: −20 → 0, opacity 0 → 1 | `ui` + `fade` | Exit: y 0 → −12, opacity → 0 over `fade`. Button → Stop morph uses `layout` on width. |
| Sidebar selection pill | `layoutId="sidebar-selection"` shared layout | `ui` | The pill slides between rows like Notes; the row text does not move. |
| List row selection | `layoutId="list-selection"` | `ui` | Same technique. |
| List row insert (new meeting, live row) | height 0 → 64, opacity | `layout` for height, `fade` for opacity | Rows below slide down via `layout` prop on the list. Never on initial render. |
| List row remove (trash) | height → 0, x → −24, opacity → 0 | `layout`/`fade` | |
| Section header stick | none | — | Position sticky, no animation. |
| Detail switch (meeting A → B) | opacity 0 → 1 only | `fade` | No slide. Notes doesn't slide; neither do we. Scroll position restores before paint. |
| Filmstrip active ring | `layoutId="frame-ring"` | `ui` | Slides between thumbnails. If distance > 4 thumbnails, jump with `fade` instead (a ring flying across the strip is noise). |
| Filmstrip scroll-to-active | `scrollTo({behavior:"smooth"})` | native | Browser smooth scroll; respects reduced motion automatically. |
| Thumbnail append (live) | scale 0.92 → 1, opacity | `ui` + `fade` | |
| Transcript new segment group | opacity 0 → 1 | `fade` | No height animation: text appears at its final size. |
| Partial → final text | none | — | Colour snaps. Animating this makes the transcript feel laggy. |
| Speaker label rename | crossfade | `fadeSlow` | Old label out, new in, same box. |
| HUD pill (toolbar → recording) | height 52 → pill 32, radius 0 → 999, background to material | `layout` | The toolbar content fades out `fade` first, then the pill appears. |
| Waveform bars | height follows RMS | none (20 fps direct) | Bars are `transform: scaleY` on 24 `div`s; no CSS transition. |
| REC dot | none | — | It does not pulse. A pulsing dot is the "look at me" we are avoiding. |
| Timer digits | none | — | `font-variant-numeric: tabular-nums` so they don't jitter. |
| Popovers (rename, frame preview) | scale 0.96 → 1 from anchor, opacity | `ui` + `fade` | Exit `fade` only. |
| Sheets (Empty Trash, Delete) | y: −40 → 0 from under titlebar | `layout` | Dim behind: `fade` to `--scrim`. |
| Settings pane switch | opacity | `fade` | System Settings doesn't slide; neither do we. |
| Onboarding page | x: ±40, opacity | `layout` + `fade` | Forward goes left. |
| Lightbox open | thumbnail → full frame shared element `layoutId` | `layout` | Exit reverses. |
| Column resize drag | none during drag; `layout` on release snap | — | |
| Search results appear | opacity | `fade` | List rows are replaced, not animated out, to keep typing responsive. |
| Find highlight on jump | background `--fill-highlight` → transparent | 300 ms ease-out | |
| `Copied ✓` label swap | crossfade | `fade` | |
| Hover states | background colour | 80 ms linear | Fast enough to feel instant, slow enough to not flicker. |
| Window material tint on focus/blur | none (native) | — | |

Never animates: text content changes, timer, counts, section headers, scrollbars, colour of REC dot, initial render of any list (no staggered entrance), anything while the user is dragging.

Reduced motion (`prefers-reduced-motion: reduce`): `MotionConfig reducedMotion="user"`; all springs become `fade` (150 ms opacity), shared-layout transitions are disabled (selection pill just appears on the new row), smooth scroll becomes instant, the waveform still moves (it is data, not decoration), the caret still blinks.

Performance budget: the live transcript renders through a virtualised list (`@tanstack/react-virtual`) with segments as rows; only the last group re-renders on partial updates. The filmstrip uses `content-visibility: auto` and `<img loading="lazy" decoding="async">` on 2× thumbnails pre-generated by the backend at 192 × 120.

---

## 6. States

### 6.1 Empty

| Where | Copy and treatment |
|---|---|
| All Meetings, first launch | Detail column: centred, 96 px muted glyph (transcript icon in `--label-quaternary`), title 17 px semibold "No meetings yet", body 13 px secondary "Join a Teams call and we'll ask to record it. Or start one now." Button `Record Now` (standard, not default). List column: just the search field and a quiet "0 meetings" status. |
| Today / This Week | "Nothing today" / "Nothing this week". No button. Sidebar count shows 0 rather than hiding. |
| Starred | "No starred meetings" + "Press ⌘D on a meeting to star it." |
| Person | "No meetings with Priya in this view" when a filter and a person combine to nothing. |
| Trash | "Trash is empty". |
| Search, no hits | "No results for “migration date”" + "Search in All Meetings" link if scoped. |
| Meeting with no snapshots | Filmstrip collapses to a single 32 px row: "No screen was shared" in secondary. Transcript takes the space. |
| Meeting with no transcript (e.g. mic only, nobody spoke) | "Nothing was said" with duration. |

### 6.2 Loading

- App launch: window appears with sidebar and list skeleton already structurally correct (section headers real, 8 rows as `--fill-quaternary` 6 px radius blocks at the exact row geometry), no shimmer. Real rows replace skeletons in one paint, no fade (rule: initial render never animates). Target: list painted < 150 ms from window show (SQLite index, not folder scan).
- Opening a meeting: transcript and frames come from local disk, so no spinner for < 200 ms. If longer (very long meeting), a 2 px indeterminate bar at the top of the detail column (`--accent`, 1.2 s cycle). Never a centred spinner.
- Thumbnails: `--fill-quaternary` placeholder at exact size until decoded.
- Diarization after a meeting: `Processing…` meta line in the row plus 2 px bar; detail shows a banner under the toolbar: `Separating speakers… this takes about 20 s`. The transcript is readable throughout with `Speaker N` labels.
- Model download (Settings › Transcription, onboarding): a standard macOS-style determinate progress bar inside the group row, 11 px "412 MB of 1.6 GB · 2 min left", `✕` to cancel. Rate limited to 2 updates/s.

### 6.3 Permission denied

- Microphone denied: live row sub-label `⚠ No microphone`; detail banner `Microphone access is off. Your voice won't be transcribed. [Open System Settings]`. Recording continues with system audio only.
- Screen Recording denied: this blocks system audio *and* snapshots, so it is the serious one. HUD (if detected) shows `Can't hear the call — Screen Recording is off  [Open Settings]`, no auto-dismiss. Menu bar glyph gets a red `!`. If the user records anyway, the live row says `⚠ Mic only` and the filmstrip shows "Screen Recording is off" instead of "No screen was shared".
- Accessibility denied: no banners during recording (it is a nice-to-have). After the meeting, the first time speakers are all `Speaker N`, the detail shows a one-time dismissible banner `Want names instead of Speaker 1, 2? Allow Accessibility.  [Allow]  [Not now]`. Remembered as dismissed per Settings.
- All banners are the same component: 36 px tall, `--fill-tertiary` background, 8 px radius, 13 px text, trailing standard button. They sit under the toolbar and push content down (`layout` spring), never overlay it.
- Permissions pane rows mirror the state with `Granted ✓` / `Off` + `[Open Settings]` and never say "Denied" (Apple's word is simply the toggle being off).

### 6.4 Errors

| Error | Where | Treatment |
|---|---|---|
| Model missing / failed to load | Record attempt | Sheet from titlebar: "Transcription model isn't installed" + "Install Orukeet (670 MB)" default / "Record audio only" / "Cancel". |
| Audio tap failed (CoreAudio) | Live | Banner: "Can't capture Teams audio. Try leaving and rejoining the call." Recording continues with mic. Logged to `~/Library/Logs/MeetingsTracker/`. |
| Disk nearly full (< 2 GB) | Live / launch | Banner in detail + Storage pane highlight: "Less than 2 GB free. Snapshots paused." Snapshots pause; audio and transcript continue. |
| Meeting folder unreadable / corrupt | Opening meeting | Detail: glyph + "This meeting's files can't be read" + `[Show in Finder]`. Row shows a small `⚠`. |
| MCP binary missing | Connect to Claude | Status row: "meetings-mcp not found at expected path" + `[Locate…]`. |
| Teams AX adapter broke (Teams update) | Live | Silent fallback to `Speaker N`; one-time banner post-meeting "Speaker names from Teams aren't available right now" with `[Report]` that opens a prefilled issue in the default browser. |
| Crash during recording | Next launch | Row for the partial meeting with `Recovered` chip; transcript up to the last flushed segment (we flush `transcript.jsonl` per segment, so loss ≤ one segment). No modal. |

Error copy rules: say what happened, what still works, and one action. Never "Something went wrong". Never a red icon larger than 16 px.

---

## 7. Keyboard shortcuts

Global (registered via Tauri global-shortcut, only when the app is running):
| Keys | Action |
|---|---|
| `⌃⌥⌘R` | Start / stop recording (configurable in General) |
| `⌘R` (only while HUD visible) | Record detected call |

In-window:
| Keys | Action |
|---|---|
| `⌘F` | Focus search |
| `⌘G` / `⇧⌘G` | Next / previous search hit |
| `Esc` | Clear search · close popover · close lightbox · dismiss banner |
| `⌘1`…`⌘4` | All · Today · This Week · Starred |
| `⌘5` | People (first person) |
| `⌥⌘S` | Toggle sidebar |
| `⌘N` | Start recording manually |
| `⌘.` | Stop recording |
| `⌘D` | Star / unstar |
| `⌘⌫` | Move to Trash (undo with `⌘Z` for 10 s via toast-less inline `Put Back` in the row's old position) |
| `⌘E` | Export as Markdown |
| `⇧⌘R` | Reveal in Finder |
| `⌘L` | Edit title |
| `↑` `↓` | Move list selection (detail follows, with `fade`) |
| `←` `→` (focus in filmstrip) | Previous / next frame |
| `Space` (focus in filmstrip) | Lightbox |
| `[` `]` | Previous / next screen-change marker in transcript |
| `⌥↑` `⌥↓` | Previous / next speaker change |
| `End` | Jump to latest and resume following (live) |
| `⌘C` with a transcript selection | Copies `[mm:ss] Speaker: text` lines, not raw DOM text |
| `⌥`-click timestamp | Copy deep link |
| `⌘,` | Settings |
| `⌘W` | Close window (app keeps running in menu bar) |
| `⌘Q` | Quit (confirm sheet if recording) |

Focus order: sidebar → search → list → filmstrip → transcript. `Tab` moves between columns; arrow keys move within. Focus ring: 3 px `--accent` at 50% outside the control, 2 px offset, only on `:focus-visible`.

---

## 8. Component inventory

Layout
- `AppWindow` (unified titlebar, traffic-light inset, three `ResizableColumn`s)
- `Sidebar`, `SidebarSection`, `SidebarRow` (icon tile or avatar, label, count), `SidebarSelectionPill`
- `ListColumn`, `SearchField`, `ScopeSegmentedControl`, `ListSectionHeader` (sticky), `MeetingRow`, `LiveMeetingRow`, `DetectedMeetingRow`, `SearchResultGroup`, `SearchHit`, `ListStatusBar`
- `DetailColumn`, `DetailToolbar` (editable `TitleField`, `MetaLine`, `ParticipantChips`), `RecordingPill` (dot, timer, `Waveform`, stop)
- `Filmstrip`, `FrameThumb`, `FrameCaption`, `TimelineScrubber` (talk bands + frame ticks + playhead)
- `Transcript` (virtualised), `SegmentGroup`, `SpeakerLabel`, `Timestamp`, `PartialText` with `Caret`, `ScreenChangeMarker`, `LatestButton`
- `Lightbox` (frame + side transcript)
- `PersonHeader`

Overlays
- `DetectedHUD` (separate window), `Popover` (generic, anchored, arrow-less like Sonoma), `SpeakerRenamePopover`, `FramePreviewPopover`, `Sheet`, `Banner`, `ContextMenu` (native via Tauri menu API, not HTML)

Settings / onboarding
- `SettingsWindow`, `SettingsSidebar`, `GroupedForm`, `FormRow` (label, description, trailing control), `Toggle`, `PopUpButton`, `SegmentedControl`, `Slider`, `Checkbox`, `PushButton` (default / standard / plain), `ProgressBar` (determinate / indeterminate 2 px), `StorageBar`, `CodeBlock` with `CopyButton`, `PermissionRow`, `ModelRow`
- `OnboardingWindow`, `OnboardingPage`, `PageDots`

Primitives
- `Icon` (SF-Symbol-like SVG set, 16/20/32, `currentColor`), `Avatar` (initials, speaker colour), `IconTile` (System Settings coloured square), `CountBadge`, `Kbd`, `DensityGlyph`, `Hairline`, `Material` (wrapper mapping to `background: var(--material-*)` + `-webkit-backdrop-filter`), `MotionConfig` provider, `useSpringPresets`, `useReducedMotion`

Menu bar
- Native `TrayIcon` + `Menu` through Tauri; no web content.

---

## 9. Design tokens

All colours are CSS variables resolved from macOS semantic colours. Light values are defaults; dark values under `@media (prefers-color-scheme: dark)`. Where WKWebView exposes a system colour via `-apple-system-*` keywords we use it so the accent follows the user's choice; where it doesn't, we ship the Sonoma hex values and the Rust side pushes `NSColor.controlAccentColor` into `--accent` at launch and on `NSSystemColorsDidChangeNotification`.

```css
:root {
  /* Accent (overwritten at runtime from NSColor.controlAccentColor) */
  --accent:            -apple-system-control-accent;            /* fallback #007AFF */
  --accent-text:       #FFFFFF;
  --accent-red:        #FF3B30;   /* REC dot, destructive; dark #FF453A */
  --accent-yellow:     #FFCC00;   /* star; dark #FFD60A */

  /* Labels (NSColor.labelColor family) */
  --label-primary:     rgba(0,0,0,0.85);
  --label-secondary:   rgba(0,0,0,0.50);
  --label-tertiary:    rgba(0,0,0,0.25);
  --label-quaternary:  rgba(0,0,0,0.10);

  /* Fills (NSColor.*Fill) */
  --fill-primary:      rgba(0,0,0,0.10);
  --fill-secondary:    rgba(0,0,0,0.08);
  --fill-tertiary:     rgba(0,0,0,0.05);
  --fill-quaternary:   rgba(0,0,0,0.03);
  --fill-selected:     var(--accent);                   /* focused window */
  --fill-selected-inactive: rgba(0,0,0,0.10);           /* unfocused window */
  --fill-highlight:    rgba(255,204,0,0.35);            /* find match */

  /* Backgrounds */
  --bg-window:         #ECECEC;    /* NSColor.windowBackgroundColor */
  --bg-content:        #FFFFFF;    /* list + detail; textBackgroundColor */
  --bg-grouped:        #F2F2F7;    /* settings form canvas */
  --bg-group-cell:     #FFFFFF;    /* inset group cells */
  --separator:         rgba(0,0,0,0.10);
  --separator-opaque:  #D9D9D9;
  --scrim:             rgba(0,0,0,0.20);

  /* Materials (set as background on the column; the Rust side enables
     NSVisualEffectView behind the webview so the wallpaper shows through) */
  --material-sidebar:  rgba(236,236,236,0.60);  /* + backdrop-filter: blur(40px) saturate(1.8) */
  --material-hud:      rgba(30,30,30,0.70);     /* always dark, white text; blur(30px) */
  --material-popover:  rgba(255,255,255,0.80);  /* blur(30px) */
  --material-toolbar:  rgba(255,255,255,0.80);

  /* Speaker colours: 8 muted hues, picked by cluster index mod 8,
     "Me" is always index 0 (accent-adjacent blue). Each has a label
     variant (for the name) and a band variant (for timeline bars). */
  --speaker-0: #0A84FF; --speaker-1: #30B0C7; --speaker-2: #FF9F0A; --speaker-3: #BF5AF2;
  --speaker-4: #34C759; --speaker-5: #FF375F; --speaker-6: #AC8E68; --speaker-7: #5E5CE6;
  --speaker-band-alpha: 0.55;
}

@media (prefers-color-scheme: dark) {
  :root {
    --label-primary:     rgba(255,255,255,0.85);
    --label-secondary:   rgba(255,255,255,0.55);
    --label-tertiary:    rgba(255,255,255,0.25);
    --label-quaternary:  rgba(255,255,255,0.10);
    --fill-primary:      rgba(255,255,255,0.10);
    --fill-secondary:    rgba(255,255,255,0.08);
    --fill-tertiary:     rgba(255,255,255,0.05);
    --fill-quaternary:   rgba(255,255,255,0.03);
    --fill-selected-inactive: rgba(255,255,255,0.10);
    --fill-highlight:    rgba(255,214,10,0.30);
    --bg-window:         #1E1E1E;
    --bg-content:        #1E1E1E;
    --bg-grouped:        #1C1C1E;
    --bg-group-cell:     #2C2C2E;
    --separator:         rgba(255,255,255,0.10);
    --separator-opaque:  #3A3A3C;
    --scrim:             rgba(0,0,0,0.40);
    --material-sidebar:  rgba(40,40,40,0.55);
    --material-popover:  rgba(44,44,46,0.80);
    --material-toolbar:  rgba(30,30,30,0.80);
    --accent-red:        #FF453A;
    --accent-yellow:     #FFD60A;
  }
}
```

Type scale (`font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui`; mono `"SF Mono", ui-monospace, Menlo`):

| Token | Size / line | Weight | Use |
|---|---|---|---|
| `--type-title` | 17 / 22 | 600 | Empty-state titles, onboarding headers |
| `--type-headline` | 15 / 20 | 600 | Detail title field |
| `--type-body` | 13 / 20 (transcript), 13 / 16 (controls) | 400 | Everything |
| `--type-body-strong` | 13 / 16 | 600 | Row titles, speaker names, section labels in settings |
| `--type-caption` | 11 / 14 | 400 | Meta, counts, captions, status bar |
| `--type-caption-strong` | 11 / 14 | 600 + uppercase + 0.06 em | List section headers |
| `--type-mono` | 11 / 16 | 400 | Code blocks, timestamps (`tabular-nums`) |
| `--type-timer` | 13 / 16 | 600 `tabular-nums` | HUD pill, menu bar |

Letter-spacing: 0 everywhere except caption-strong. `-webkit-font-smoothing: antialiased` only in dark mode (matches AppKit).

Spacing (4 px base): `--s-1: 4`, `--s-2: 8`, `--s-3: 12`, `--s-4: 16`, `--s-5: 20`, `--s-6: 24`, `--s-8: 32`, `--s-10: 40`. Column insets 10 px for list rows and sidebar rows (Notes), 20 px for settings form canvas, 16 px inside group cells. Row heights: sidebar 28, list 64, settings form row 36 (44 with description), filmstrip thumb 60 + caption 14 + gap 6 = 80 strip height, toolbar 52, HUD pill 32, banner 36.

Radii: `--r-control: 6` (buttons, text fields, selection pills, thumbnails), `--r-group: 10` (inset grouped lists, popovers), `--r-hud: 14` (detected HUD panel), `--r-sheet: 12`, `--r-pill: 999` (recording pill, capsule buttons), `--r-avatar: 50%`.

Shadows: `--shadow-popover: 0 8px 24px rgba(0,0,0,0.18), 0 0 0 0.5px rgba(0,0,0,0.12)`; `--shadow-hud: 0 10px 30px rgba(0,0,0,0.30), 0 0 0 0.5px rgba(255,255,255,0.10) inset`; `--shadow-thumb: 0 0 0 0.5px var(--separator)`; dark mode popover shadow uses 0.5 px white inset hairline instead of outer dark ring.

Hairlines: always `0.5px` on Retina via `box-shadow: 0 0 0 0.5px` or `border: 0.5px`, never 1 px, in `--separator`.

Materials implementation note: Tauri 2 `window-vibrancy` crate applies `NSVisualEffectMaterial::Sidebar` to the window; the webview background is transparent; each column paints its own `--bg-content` except the sidebar, which paints `--material-sidebar` so the vibrancy shows through only there. HUD windows use `NSVisualEffectMaterial::HudWindow`.

---

## 10. Decisions this concept makes that DESIGN.md left open

- Detection prompt: HUD panel that auto-dismisses after 20 s, plus a persistent grey "detected" row in the list and a menu bar dot. The user is never nagged twice for the same call.
- Auto-stop when Teams call ends: on, with 60 s rejoin merge. Manual stop keeps the detected row so re-recording is one click.
- No dedicated live screen: the live meeting is a list row and a detail that grows; the only recording-specific chrome is the 32 px pill.
- Speaker colours are per cluster, 8 hues, "Me" always blue; names in colour, body text never.
- Transcript is master, filmstrip is slave, except when the user clicks the strip.
- Search scope defaults to the current sidebar selection with a one-click widen.
- Trash with 30-day purge rather than immediate delete, because the data cannot be regenerated.

Things to prototype first, in order: (1) the filmstrip ring + transcript anchor sync at 60 fps on a 90-minute meeting, (2) the sidebar/list shared-layout selection pills with `layoutId`, (3) the detected HUD as a non-activating panel that doesn't steal focus from Teams, (4) the toolbar → recording pill morph.
