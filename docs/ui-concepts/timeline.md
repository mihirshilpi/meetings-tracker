# UI Concept: "Lockstep" — a timeline-first Meetings Tracker

Concept name: **Lockstep**
Angle: a single-window app where the meeting *is* a horizontal strip of screen snapshots, and the transcript scrolls underneath it in lock-step. The library is a sheet you summon, not a column you live in. Everything is tuned for one job: reliving a meeting fast, then handing it to Claude.

References, in priority order: Final Cut Pro (scrub bar, skimmer, playhead), Voice Memos (transport, waveform, title-in-place), Freeform (one canvas, chromeless), FaceTime (HUD pill), Notes (text density and search), System Settings (settings forms only). Granola's "transcript is a document" instinct, but with the snapshots as the spine.

Status: concept v1, 2026-10-31. Companion to `docs/DESIGN.md`.

---

## 0. The three opinions this concept is built on

1. **Time is the primary axis, not the folder.** You never browse transcripts; you scrub a meeting. The horizontal filmstrip is the only persistent navigation surface. The transcript, the speaker list and the window titles are all projections of the playhead position.
2. **One window, one meeting at a time.** There is no sidebar. The library is a sheet that slides down from the toolbar (like Safari's tab overview or Final Cut's media browser) and dismisses the moment you pick a meeting. The window title *is* the meeting title, editable in place like a Voice Memo.
3. **The app is quiet while you are in Teams.** During a call the window may be hidden entirely; the menu bar item and a FaceTime-style HUD carry all the live state. The full window exists for reviewing, not for watching yourself be recorded.

---

## 1. Information architecture

```
Menu bar item (always, NSStatusItem)
 ├─ idle:        ●  "Meetings Tracker"       → click: popover (last 3 meetings, Record Now, Open)
 ├─ detected:    ◐  pulsing                   → click: popover with Record / Not this one
 └─ recording:   ●  red dot + mm:ss            → click: popover with live mini transcript + Stop

Detection HUD (NSPanel, non-activating, top-right, over Teams)
 └─ "Teams call detected" · Record · Not now · ⌘⇧R

Main window (one, remembers frame; closes to menu bar, does not quit)
 ├─ Toolbar (unified, transparent, titlebar merged)
 │    ├─ Library button (⌘L) ─────────────────► Library sheet (slides from toolbar)
 │    ├─ Title (editable in place)               ├─ Search field (FTS over everything)
 │    ├─ Date · duration · app glyph             ├─ Grouped-by-day list
 │    ├─ Record button / live state pill         └─ Pick ⇒ sheet closes, filmstrip loads
 │    └─ Share / Reveal in Finder / Copy for Claude
 ├─ Filmstrip (the timeline, 136 px tall, horizontal, the spine of the app)
 │    ├─ Snapshot thumbnails placed at their true offsets
 │    ├─ Speaker lanes (thin coloured bars under the strip, one per speaker)
 │    ├─ Playhead (accent-coloured, draggable; skimmer follows pointer)
 │    └─ Time ruler (mm:ss ticks every 60 s, adaptive on zoom)
 ├─ Stage (big current snapshot, left ~60%)  │  Transcript (right ~40%, lock-stepped)
 │    ├─ Window title + app at that moment    │    ├─ Speaker runs (name, colour chip, text)
 │    └─ Prev / Next snapshot arrows          │    ├─ Current segment highlighted
 │                                            │    └─ Find in transcript (⌘F) inline bar
 └─ Transport bar (bottom, 44 px)
      ├─ ⏮ ⏪ ▶/⏸ ⏩ ⏭  (snapshot-step, 15 s, play, 15 s, snapshot-step)
      ├─ Current time / total
      ├─ Speed (1×, 1.5×, 2×)  — playback is "transcript playback": playhead moves, text reveals
      └─ Zoom slider for the filmstrip (⌘= / ⌘-)

Speaker rename ──► popover anchored to a speaker name chip (anywhere: lane, transcript, stage)
Settings (⌘,) ──► separate small window, System Settings style, 5 panes
First-run onboarding ──► replaces the window content until permissions are granted
```

Why no list-detail: the Notes layout spends 240–300 px of permanent width on a list you look at for two seconds per session. Final Cut and Voice Memos don't do that; they give the whole window to the one thing you are reviewing. The library sheet is one keystroke away and shows twice as many meetings as a sidebar column could, with search.

What "playback" means here: there is no audio by default (DESIGN.md §3.2). Playback moves the playhead at 1× real-time, the transcript reveals segment by segment at their original offsets, and the stage swaps snapshots at their offsets. It feels like a silent replay of the meeting. If audio was saved (optional FLAC), the same transport plays it and nothing in the UI changes.

---

## 2. Screens

Legend for wireframes: `▣` snapshot thumb, `│` playhead, `≡` transcript text, `●` dot, `◐` half dot, `[ ]` button, `( )` toggle/segmented, `⌕` search.

### 2.1 Main window — Review state (the default)

Window 1180 × 760 default, min 880 × 560. Full-size content view, `titlebarAppearsTransparent`, traffic lights inset 12/12, unified toolbar height 52.

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ ● ● ●   [☰ Library]      Weekly Platform Sync                           [⏺ Record]  │
│                          Thu 30 Oct · 14:02 · 47:12 · Teams          [⇪] [⌕] [⋯]     │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ 00:00     05:00     10:00     15:00     20:00     25:00     30:00     35:00  40:00    │
│ ▣▣  ▣     ▣▣▣▣     ▣      ▣▣     ▣▣▣▣▣▣       ▣   ▣▣▣      ▣▣         ▣  ▣▣▣  ▣ │
│                                 │                                                    │
│ Me      ━━━━     ━━       ━━━━━━│━      ━━━━            ━━━━━━━━         ━━━━       │
│ Priya        ━━━━━━━━━━━━      │  ━━━━━━━━━━━━━━   ━━━━         ━━━━━━━            │
│ Daniel  ━━            ━━━━━━━━━│━━━━                     ━━━━━━━━       ━━━━━━━━━   │
├─────────────────────────────────────────────────┬────────────────────────────────────┤
│                                                 │ 15:58  Priya                       │
│  ┌───────────────────────────────────────────┐  │ ≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡ │
│  │                                           │  │ ≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡               │
│  │                                           │  │                                    │
│  │        Q4 roadmap.pptx — slide 7          │  │ 16:21  Me                          │
│  │           (1920×1080 JPEG, fit)           │  │ ≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡          │
│  │                                           │  │                                    │
│  │                                           │  │ 16:40  Daniel          ◀ current  │
│  └───────────────────────────────────────────┘  │ ▌≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡ │
│   ‹  Microsoft Teams · "Q4 roadmap.pptx"  ›     │ ▌≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡          │
│      16:32 · snapshot 23 of 41                  │                                    │
│                                                 │ 17:05  Priya                       │
│                                                 │ ≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡    │
├─────────────────────────────────────────────────┴────────────────────────────────────┤
│   ⏮   ⏪15   ▶   15⏩   ⏭        16:40 / 47:12          1× ▾        ⊖ ────●──── ⊕    │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

Details that matter:
- **Filmstrip thumbs are placed at true time**, not evenly spaced. A dense cluster at 20–25 min *looks* dense; that's the information. Thumbs are 56 px tall, aspect-preserving, 4 px radius, 1 px `--separator` border. When thumbs would overlap at the current zoom they stack with a 6 px offset and a count badge ("+3"). Zooming in unstacks them.
- **Speaker lanes** are 4 px tall bars, one lane per speaker, sorted by total talk time, max 5 lanes (6th+ collapsed into "Others"). Lane colour = speaker colour (see tokens). Hovering a lane segment shows a tooltip with the first sentence. Clicking jumps the playhead.
- **Playhead** is a 2 px accent line with a 10 px teardrop handle at the ruler. A second, lighter **skimmer** line follows the pointer across the filmstrip (Final Cut). Skimming updates the stage image and a ghosted transcript position *without* moving the playhead; clicking commits.
- **Stage** shows the snapshot active at the playhead (latest snapshot with `offset_ms <= playhead`). Below it the window title and app at capture time in `--label-secondary`, 11 px. `‹ ›` step between snapshots. Double-click or Space-bar-hold on the stage → Quick Look-style lightbox at full resolution.
- **Transcript** is a single continuous document, grouped into speaker runs (consecutive segments by the same speaker merge visually, timestamps every run). The current segment has a 3 px accent bar on the left and `--fill-selected` background. Text is selectable like Notes; selection copies as `[16:40] Daniel: …`.
- **Title** is a real text field styled as the window title (Voice Memos). Click to edit, Return to commit, Esc to revert. Default title comes from the Teams window title at detection (e.g. "Weekly Platform Sync | Microsoft Teams" with the suffix stripped).
- **Toolbar right**: `⇪` Share (exports `transcript.md`, or "Copy for Claude" which copies the markdown with frame references), `⌕` opens Find in transcript, `⋯` menu: Reveal in Finder, Re-run speaker detection, Delete Meeting.

### 2.2 Main window — Live recording state

The window is usually hidden during a call. If the user brings it up (clicks the menu bar item → Open, or ⌘Tab to it), it shows the same layout, recording-flavoured. Nothing is rearranged; the filmstrip simply grows from the left and the transcript appends. The playhead is pinned to the right edge ("live") unless the user drags it back.

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ ● ● ●   [☰ Library]      Weekly Platform Sync              [● REC 12:41 ▁▃▅▂▆▃ ■ Stop] │
│                          Recording · Teams · 3 speakers                               │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ 00:00     02:00     04:00     06:00     08:00     10:00     12:00                     │
│ ▣    ▣▣   ▣      ▣▣▣▣          ▣     ▣▣▣     ▣▣▣▣       ▣   │                       │
│                                                             │  LIVE                  │
│ Me      ━━     ━━━━        ━━━━━━     ━━━        ━━━━━━━━━  │                        │
│ Speaker 1   ━━━━━━━━━━━       ━━━━━━━━━     ━━━━━━     ━━━━━│                        │
│ Speaker 2         ━━━                ━━━━━━━━━       ━━━━━━━│                        │
├─────────────────────────────────────────────────┬────────────────────────────────────┤
│  ┌───────────────────────────────────────────┐  │ 11:58  Speaker 1                   │
│  │                                           │  │ ≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡  │
│  │   live: last snapshot (12:30)             │  │                                    │
│  │   Microsoft Teams · "Sprint board"        │  │ 12:20  Me                          │
│  │                                           │  │ ≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡              │
│  └───────────────────────────────────────────┘  │                                    │
│      Nothing shared right now                   │ 12:38  Speaker 2                   │
│      (stage dims to 60% when no share active)   │ ▌≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡ ≡≡≡ ▍            │
│                                                 │   ^ partial segment, grey, caret   │
├─────────────────────────────────────────────────┴────────────────────────────────────┤
│   ⏮   ⏪15   ⏸   15⏩   ⏭ ▸LIVE     12:41           —            ⊖ ────●──── ⊕      │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

- The Record button becomes a **live pill**: red dot (1 Hz pulse, opacity 1→0.4), elapsed time, a 6-bar level meter driven by mic+system RMS, and a Stop square. This is the same component that appears in the menu bar popover and the HUD (see 2.6).
- Speaker labels are `Speaker 1`, `Speaker 2` until an AX name or the end-of-meeting diarization pass resolves them; the labels then **morph** (text crossfade, 160 ms) in place, in the lane, the transcript, everywhere.
- The in-progress segment renders in `--label-tertiary` with a blinking caret; when sherpa endpoints it, it snaps to `--label` and gets its final timestamp.
- A **LIVE** tag sits at the playhead when it is pinned to the end. Dragging the playhead back un-pins it and the tag becomes a `▸LIVE` button in the transport that re-pins.

### 2.3 Library sheet (⌘L)

Slides down from under the toolbar, covers the filmstrip and stage, leaves 24 px of the window visible at the bottom so it reads as a sheet, not a new screen. Dismiss with Esc, clicking outside, or picking a meeting.

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ ● ● ●   [☰ Library]      Weekly Platform Sync                           [⏺ Record]  │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ ╭──────────────────────────────────────────────────────────────────────────────────╮ │
│ │  ⌕ Search transcripts, titles, speakers, window titles                    47 meetings │
│ │                                                                                  │ │
│ │  Today                                                                           │ │
│ │  ┌──────────────────────────────────────────────────────────────────────────┐   │ │
│ │  │ ▣▣▣▣▣▣▣▣▣▣▣▣  Weekly Platform Sync                  14:02  47 min   ✓   │   │ │
│ │  │               Me · Priya · Daniel · 41 snapshots                          │   │ │
│ │  ├──────────────────────────────────────────────────────────────────────────┤   │ │
│ │  │ ▣▣▣▣▣        1:1 with Priya                        11:30  28 min        │   │ │
│ │  │               Me · Priya · 6 snapshots                                   │   │ │
│ │  └──────────────────────────────────────────────────────────────────────────┘   │ │
│ │                                                                                  │ │
│ │  Yesterday                                                                       │ │
│ │  ┌──────────────────────────────────────────────────────────────────────────┐   │ │
│ │  │ ▣▣▣▣▣▣▣▣     Vendor demo — Acme                     16:00  52 min        │   │ │
│ │  │               Me · Speaker 1 · Speaker 2 · 33 snapshots      ⚠ 2 unnamed │   │ │
│ │  └──────────────────────────────────────────────────────────────────────────┘   │ │
│ │                                                                                  │ │
│ │  Last week                                                                       │ │
│ │  ┌──────────────────────────────────────────────────────────────────────────┐   │ │
│ │  │ ▣▣          Standup                                 Mon 09:15  12 min    │   │ │
│ │  ├──────────────────────────────────────────────────────────────────────────┤   │ │
│ │  │ …                                                                        │   │ │
│ ╰──────────────────────────────────────────────────────────────────────────────────╯ │
│                        (24 px of the review view peeks out here)                      │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

- Each row has a **micro-filmstrip**: up to 12 thumbs, 28 px tall, placed proportionally across the row's time span. It is the same component as the main filmstrip at a fixed small scale, so a meeting's shape is recognisable before you read its title.
- Rows are grouped by day in inset grouped lists (10 px radius, `--fill-grouped`). Group headers are 11 px caps in `--label-secondary`, sticky.
- **Search** is instant (FTS5, debounced 120 ms). Results replace the grouping with a flat list where each row shows the matching snippet with the hit in bold and a timestamp; picking a result opens the meeting *with the playhead at that offset*. This is the fast path for "what did Daniel say about the migration?".
- `✓` marks the meeting currently open. `⚠ n unnamed` nudges speaker renaming.
- Arrow keys move, Return opens, ⌫ (with confirm) deletes, Space previews (lightbox of the first snapshot + first 3 lines).

### 2.4 Speaker rename popover

Anchored to whatever speaker chip was clicked (lane label, transcript run header, or library row). Width 280.

```
             ┌────────────────────────────────┐
             │  ● Speaker 2                   │
             │  ┌──────────────────────────┐  │
             │  │ Daniel Okafor            │  │   ← text field, autofocus, autocompletes
             │  └──────────────────────────┘  │     from names seen in previous meetings
             │  Daniel Okafor · Dana Lin      │   ← AX names seen in this call, tap to pick
             │                                │
             │  Colour  ● ● ● ● ● ● ●         │
             │                                │
             │  Apply to                       │
             │  (● This meeting  ○ Always)     │   ← "Always" maps this diarization voice-
             │                                │     print to the name in future meetings
             │  Merge into…  ▾                 │   ← fix over-segmentation: fold into Priya
             └────────────────────────────────┘
```

- Return applies. The new name propagates everywhere simultaneously; every chip crossfades (no layout jump because chip width is fixed at the longest-name width per meeting, recomputed once).
- "Merge into…" is the escape hatch when diarization split one person into two clusters. It re-labels and re-colours the lane, which animates out (height 4→0, 200 ms, then the lanes below shift up with a layout spring).
- Speaker colours are 7 fixed hues (see tokens), assigned in order of first appearance; "Me" is always the system accent.

### 2.5 Detection HUD

A non-activating `NSPanel` (Tauri window with `decorations: false`, `alwaysOnTop`, `focus: false`, `visibleOnAllWorkspaces`), 360 × 72, top-right of the display Teams is on, 12 px below the menu bar. HUD material (`--material-hud`), 16 px radius, 1 px hairline border, shadow 0 8 32 rgba(0,0,0,.28).

```
         ┌────────────────────────────────────────────────────┐
         │  ◐   Teams call detected                            │
         │      "Weekly Platform Sync" · 3 participants        │
         │                            [ Not now ]  [ Record ]  │
         └────────────────────────────────────────────────────┘
                                                   ⌘⇧R to record
```

- It never steals focus. Keyboard works through a global shortcut (⌘⇧R record, ⌘⇧N not now) because Teams has focus.
- Auto-dismiss after 20 s if ignored; the menu bar item keeps pulsing `◐` so the choice is still one click away for the whole call.
- Hovering pauses the auto-dismiss. The panel is click-through outside its two buttons? No: the whole panel is clickable (click anywhere on the left half = Record). Buttons exist for discoverability; the big target exists for speed.
- If "Auto-record Teams calls" is on in Settings, this panel still appears but reads **"Recording Weekly Platform Sync"** with a single `[ Stop ]` button, and dismisses after 4 s. The user always sees that a recording started.

### 2.6 Menu bar item and popover

`NSStatusItem`, template icon: a rounded rectangle with a horizontal line through it (a filmstrip glyph) at 18 pt. States: idle (plain), detected (`◐` badge, pulses), recording (red dot + `mm:ss` text, monospaced digits, SF 11).

```
   idle                detected            recording
   ▭                   ▭◐                  ▭ ● 12:41
```

Popover (320 wide, popover material):

```
   recording:                                   idle:
   ┌─────────────────────────────────┐          ┌─────────────────────────────────┐
   │ ● REC 12:41  ▁▃▅▂▆▃   [■ Stop]  │          │ Meetings Tracker                │
   │ Weekly Platform Sync · Teams     │          │ ─────────────────────────────── │
   │ ─────────────────────────────── │          │ Weekly Platform Sync   47 min › │
   │ 12:38 Speaker 2                 │          │ 1:1 with Priya         28 min › │
   │ ≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡    │          │ Vendor demo — Acme     52 min › │
   │ 12:20 Me                        │          │ ─────────────────────────────── │
   │ ≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡≡                │          │ ⏺ Record Now                    │
   │ ─────────────────────────────── │          │ Open Meetings Tracker       ⌘O  │
   │ Open Meetings Tracker       ⌘O  │          │ Settings…                   ⌘,  │
   └─────────────────────────────────┘          └─────────────────────────────────┘
```

The recording popover's mini transcript shows the last 3 runs, auto-scrolling, and is the "glance" surface during a call (see §3).

### 2.7 Settings window (⌘,)

Separate 720 × 520 window, System Settings style: sidebar (translucent, 180 px) + grouped forms. Five panes. No tabs in the main window.

```
┌──────────────────────────────────────────────────────────────────────────┐
│ ● ● ●                       Transcription                                │
├──────────────┬───────────────────────────────────────────────────────────┤
│ ■ General    │  Speech model                                              │
│ ■ Transcript.│  ┌─────────────────────────────────────────────────────┐  │
│ ■ Capture    │  │ Engine                  Orukeet v0.1.0 (streaming) ▾│  │
│ ■ Storage    │  │ Model folder            ~/Library/…/models/  [Show] │  │
│ ■ Claude     │  │ Status                  ● Loaded · 670 MB           │  │
│              │  └─────────────────────────────────────────────────────┘  │
│              │  Orukeet runs on-device and streams. Whisper large-v3-     │
│              │  turbo gives better punctuation but is not streaming.      │
│              │                                                            │
│              │  Speakers                                                  │
│              │  ┌─────────────────────────────────────────────────────┐  │
│              │  │ Read speaker names from Teams            (●━━)      │  │
│              │  │ Separate voices (diarization)            (●━━)      │  │
│              │  │   Run every                              5 min ▾    │  │
│              │  │ Remembered speakers                      12   [Edit]│  │
│              │  └─────────────────────────────────────────────────────┘  │
│              │                                                            │
│              │  Permissions                                               │
│              │  ┌─────────────────────────────────────────────────────┐  │
│              │  │ 🎤 Microphone                       ✓ Allowed        │  │
│              │  │ 🖥 Screen Recording                 ✓ Allowed        │  │
│              │  │ ♿ Accessibility                     Not allowed [Open]│  │
│              │  └─────────────────────────────────────────────────────┘  │
└──────────────┴───────────────────────────────────────────────────────────┘
```

Panes:
- **General**: Launch at login; Show in menu bar; "When a Teams call starts" (`Ask ▾` / Record automatically / Do nothing); keyboard shortcut recorder for Record/Stop; Appearance follows system (no override; this is deliberate).
- **Transcription**: as drawn.
- **Capture**: Snapshot every `5 s ▾`; Similarity threshold slider (labelled "Fewer snapshots ← → More snapshots", not a hash number); Max width 1920; Keep audio (off) with a note on disk cost per hour; Which display (Presenting / Under cursor / Main).
- **Storage**: Location (path + Change… + Show in Finder); total size with a bar per meeting-year; "Delete meetings older than" (`Never ▾`); Export all as Markdown.
- **Claude**: the "Connect to Claude" pane. Two cards: *Claude Desktop* (JSON snippet in a monospaced inset box, `[Copy]`, and an "Open claude_desktop_config.json" button) and *Claude Code* (`claude mcp add meetings -- /Applications/Meetings Tracker.app/Contents/MacOS/meetings-mcp`, `[Copy]`). Below: a live status line "● meetings-mcp reachable · 47 meetings indexed" produced by actually spawning the binary with `--check`. A third row: "Try it: ask Claude *what did we decide in yesterday's vendor demo?*".

### 2.8 First-run onboarding

Replaces the main window content; same window, same traffic lights, no toolbar. Three steps, each one permission, each a grouped card. Uses the real system prompt where the API allows (Microphone), and deep-links to the Privacy pane where it does not (Screen Recording, Accessibility). Polls permission state every 1 s so the card flips to ✓ the moment the user toggles it in System Settings; no "I've done it" button.

```
┌──────────────────────────────────────────────────────────────────────────────┐
│ ● ● ●                                                                        │
│                                                                              │
│                              ▭                                               │
│                      Meetings Tracker                                        │
│          Records your Teams calls locally. Nothing leaves this Mac.          │
│                                                                              │
│   ┌──────────────────────────────────────────────────────────────────────┐   │
│   │ 🎤  Microphone                                           ✓ Allowed    │   │
│   │     Your side of the conversation.                                   │   │
│   ├──────────────────────────────────────────────────────────────────────┤   │
│   │ 🖥  Screen Recording                                  [Allow…]  ●     │   │
│   │     Other people's voices (system audio) and shared-screen snapshots.│   │
│   │     macOS asks for this once; you may need to relaunch the app.      │   │
│   ├──────────────────────────────────────────────────────────────────────┤   │
│   │ ♿  Accessibility                                     [Allow…]        │   │
│   │     Reads who is speaking from the Teams window. Optional; without    │   │
│   │     it speakers are "Speaker 1, 2…" and you can rename them.          │   │
│   └──────────────────────────────────────────────────────────────────────┘   │
│                                                                              │
│   Speech model                                                               │
│   ┌──────────────────────────────────────────────────────────────────────┐   │
│   │ Found Orukeet v0.1.0 in ~/.cache/openwhispr        [Link it] [Copy]  │   │
│   └──────────────────────────────────────────────────────────────────────┘   │
│                                                                              │
│                                                        [ Continue ]  (dim    │
│                                                         until mic+screen)    │
└──────────────────────────────────────────────────────────────────────────────┘
```

- Continue enables when Microphone and Screen Recording are granted. Accessibility can be skipped; the app then shows a one-time inline banner on the first meeting with unnamed speakers.
- The model row offers to symlink or copy (DESIGN.md §3.3). Copy shows an inline determinate progress bar in the row.
- If the user quits onboarding, the menu bar item still appears and the next launch resumes at the same step.

---

## 3. Teams call lifecycle — exact interaction flow

Detection source: `mt-capture` watches for a Teams process with a window whose AX role is a call window (title contains the meeting name, has the in-call toolbar elements) *and* the CoreAudio process tap sees Teams producing audio. Both signals for ≥3 s → `detected`.

| Phase | Backend event | Menu bar | HUD | Main window (if open) | Sound |
| --- | --- | --- | --- | --- | --- |
| **Idle** | — | `▭` | hidden | Review state, last meeting | — |
| **Detected** | `call.detected {title, participants}` | `▭◐` pulsing 1.2 s cycle | slides in from top-right, 20 s auto-dismiss | Record button gains a `◐` badge and a tooltip "Teams call detected"; nothing else changes | none (Teams is already ringing) |
| **Prompt answered: Record** | `recording.start` | `▭ ● 00:00` | morphs to "Recording Weekly Platform Sync · 00:03  [Stop]" for 2.5 s, then slides out | Window switches to Live state; filmstrip resets to empty with ruler at 00:00; title set from Teams | a short, quiet tick (system "Tink" at −20 dB) so you know it started without looking |
| **Prompt answered: Not now** | `call.ignored` | `▭` (no badge for this call) | slides out | badge removed | — |
| **Prompt ignored 20 s** | — | `▭◐` keeps pulsing until the call ends | slides out | badge stays | — |
| **Recording** | `segment.*`, `frame.added`, `speaker.named` | `▭ ● 12:41` | hidden | Live state, see 2.2 | — |
| **Teams call ends** (AX window gone or Teams audio silent 15 s) | `call.ended` → auto `recording.stop` after a 10 s grace | `▭` with a brief `✓` for 3 s | HUD returns: "Saved · Weekly Platform Sync · 47 min   [Review]  [Rename speakers]" for 8 s | Live pill → "Finishing… diarization" progress for ≈ (duration/60) s, then Review state with playhead at 00:00 | same tick, lower pitch |
| **Ready to review** | `meeting.ready {unnamed_speakers}` | `▭` | hidden | Review state. If unnamed speakers exist, an inline banner above the transcript: "2 speakers unnamed — Rename" | — |
| **Manual stop during call** | user clicks Stop | as above | as above | as above | as above |
| **Teams call detected while already recording** (user hops calls) | `call.detected` | `▭ ● mm:ss` with `◐` | "New Teams call. Stop current and record this one?  [Keep recording] [Switch]" | banner in Live state | — |

**What the user sees when busy in Teams and glances at the app:**
- They cannot see the main window (Teams is full-screen or in front). They see the **menu bar**: `▭ ● 12:41`. The red dot pulses once per second; the digits count. That alone answers "is it recording?" in a glance of < 300 ms.
- If they click the menu bar item, the **popover** (2.6) appears over Teams with the live pill, the last three transcript runs auto-scrolling, and Stop. It shows `Speaker 1` → `Priya` morphing live if AX names arrive. Clicking outside dismisses it; it never takes focus from Teams' input field more than the click itself.
- If they want more, "Open Meetings Tracker" brings the window up in Live state, playhead pinned live. They can drag the playhead back to re-read something said 5 minutes ago without pausing anything; pressing `▸LIVE` returns.
- They are **never** asked anything mid-call except the hop-calls case, and that panel does not steal focus either.

Edge: Teams detected but permissions missing → HUD reads "Teams call detected · Screen Recording is off  [Open Settings]"; no Record button is offered because it would fail. Menu bar shows `▭◐` with a red ⚠ dot.

---

## 4. Transcript ↔ snapshot sync behaviour

There is one source of truth: `playhead_ms`. Everything is a pure function of it.

- **Stage** shows `frames.last(f => f.offset_ms <= playhead_ms)`; before the first frame it shows a placeholder ("Nothing shared yet"). Changing snapshot crossfades 180 ms (no slide; slides imply direction and the user might be scrubbing backwards).
- **Transcript** highlights `segments.find(s => s.offset_ms <= playhead_ms < s.offset_ms + s.duration_ms)`; if the playhead is in silence, the previous segment stays highlighted at 60 % opacity.
- **Auto-scroll rule** (the lock-step): the transcript scrolls so the current segment sits at the 38 % line of the pane (the eye-rest line, slightly above centre, like Apple Music lyrics). It uses a layout spring so successive segments glide rather than jump. Auto-scroll is **disengaged** the moment the user scrolls the transcript manually (wheel, trackpad, scrollbar) and a small `⤓ Follow` pill fades in at the bottom of the pane. It re-engages on: clicking the pill, moving the playhead by any other means (filmstrip click, transport, keyboard), or 8 s of no transcript interaction while playing.
- **Reverse direction**: clicking a transcript segment sets `playhead_ms = segment.offset_ms`. The filmstrip scrolls horizontally so the playhead is at its 50 % line (spring), the stage swaps. Clicking a filmstrip thumb sets `playhead_ms = frame.offset_ms`.
- **Skimming** (pointer hovering the filmstrip) drives a separate `skim_ms`. The stage shows the skimmed frame and the transcript shows a ghost highlight (dashed left bar, no scroll) at the skimmed segment. Mouse-leave reverts to `playhead_ms` instantly (no animation, so skimming feels free). Holding ⌥ while skimming also scrolls the transcript (full preview).
- **Filmstrip auto-scroll**: during playback the strip scrolls continuously so the playhead stays at 50 %. If the user scrolls the strip manually, the playhead is allowed to leave the viewport and a `⤓` appears in the ruler; same re-engage rules.
- **Zoom**: pixels-per-second from 0.5 (whole 2 h meeting in ~900 px) to 40 (one minute fills the strip). ⌘= / ⌘- / pinch. Zoom anchors around the playhead if visible, else around the viewport centre. Ruler ticks adapt: 10 min / 5 min / 1 min / 15 s / 5 s. Thumbs unstack as space allows.
- **Snapshot-step** (⏮ ⏭ / ⌥← ⌥→) jumps the playhead to the previous/next `frame.offset_ms`. This is the fastest way to relive a deck: hold ⌥→ and watch slides and words flip together.
- **Transcript find** (⌘F) opens an inline bar at the top of the pane; hits are marked in the filmstrip ruler as small accent ticks (like Xcode's minimap), so you see *where* in the meeting a word was said before jumping.

---

## 5. Motion spec

Principles: springs for anything the user drives or that moves between places; short crossfades for content swaps; nothing animates that conveys data (the playhead position, the transcript highlight) except by following a spring on user input. Respect `prefers-reduced-motion`: all springs become 120 ms ease-out opacity-only crossfades, auto-scroll becomes instant, pulses become static.

Springs (framer-motion `transition={{ type: "spring", ... }}`):

| Token | stiffness | damping | mass | Used for |
| --- | --- | --- | --- | --- |
| `spring.ui` | 400 | 30 | 1 | Buttons, popovers, HUD slide-in, pill morphs, toggles |
| `spring.layout` | 220 | 28 | 1 | Lane reflow, list reorder, sheet slide, transcript auto-scroll, filmstrip auto-scroll |
| `spring.snap` | 700 | 40 | 0.8 | Playhead settling after drag release, zoom anchor correction |
| `spring.gentle` | 120 | 20 | 1 | Record button → live pill width morph, onboarding card completion |

Durations (tweens, `ease: [0.2, 0, 0, 1]` unless noted):

| What | Duration | Notes |
| --- | --- | --- |
| Stage snapshot crossfade | 180 ms | `opacity` only; old image stays mounted under new |
| Speaker name morph | 160 ms | crossfade old/new text, chip width fixed |
| Transcript segment highlight | 120 ms | background + left bar opacity |
| Library sheet in | spring.layout from `y: -24, opacity 0` | backdrop dims to 30 % over 160 ms |
| Library sheet out | 160 ms ease-in | faster out than in, always |
| HUD in | spring.ui from `y: -16, scale .98, opacity 0` | |
| HUD out | 180 ms ease-in to `y: -8, opacity 0` | |
| Popover | spring.ui from `scale .96, opacity 0` origin at status item | |
| Record → live pill | spring.gentle on `width`, contents crossfade 120 ms | the red dot scales in from 0 with spring.ui |
| Red dot pulse | 1000 ms loop, opacity 1→.4→1, `ease-in-out` | static at 1 with reduced motion |
| Level meter bars | 50 ms linear per frame | driven by RMS at 20 Hz; no spring (would lag) |
| In-progress caret | 530 ms blink, step | macOS caret cadence |
| Partial → final segment | 120 ms colour tween | `--label-tertiary` → `--label` |
| Lane remove (merge speakers) | 200 ms height 4→0, then spring.layout reflow | |
| Toast / banner | spring.ui in, 160 ms out | |
| Onboarding row ✓ | spring.ui scale 0→1 on the checkmark, row tint 240 ms | |
| Playhead drag | **none** | tracks pointer 1:1 at 120 Hz; spring.snap only on release to the nearest 100 ms |
| Skimmer | **none** | pointer-locked |
| Filmstrip thumb hover | 120 ms `scale 1→1.06`, border → accent | |
| Zoom | spring.snap on pixels-per-second | thumbs re-position via layout; ruler labels crossfade 80 ms |

Never animates:
- Text content of the transcript (no typewriter effects, no word-by-word reveal; a segment appears whole when sherpa commits it).
- Timestamps and the time readout (monospaced digits, instant).
- The window frame, titlebar, traffic lights.
- Toggles and segmented controls beyond what the native-look CSS does (knob slide 150 ms is fine; nothing else).
- Anything while the user is dragging (playhead, zoom slider, scrubbing): pointer wins, springs only on release.
- Colour-scheme switch (light↔dark): instant, like macOS.

Performance guardrails: the filmstrip is a single canvas-less DOM strip with `transform: translateX` for scrolling and `will-change` only while animating; thumbs are `<img loading="lazy" decoding="async">` at 2× DPR; the transcript is virtualised past 300 segments; stage images are pre-decoded for playhead ±2 frames.

---

## 6. Empty, loading, permission-denied, and error states

**Empty library (no meetings yet)** — main window, no sheet:
```
                              ▭
                   No meetings yet
     When a Teams call starts, you'll get a prompt to record it.
            Or start one now:  [⏺ Record Now]
                 Shortcut ⌘⇧R works from anywhere.
```
Filmstrip area shows a faint ruler 00:00–30:00 with no thumbs, so the user learns the layout before the first meeting.

**Empty library sheet with search miss**: "No results for *migration*" + "Search looks at transcripts, titles, speaker names and shared window titles." No illustration.

**Meeting with no snapshots** (nobody shared a screen): filmstrip shows only lanes and ruler; stage reads "Nothing was shared in this meeting" with the Teams glyph at 40 % opacity; the stage pane shrinks to 40 % width and the transcript takes 60 % (one-time layout spring on load). The library row shows a flat line where the micro-filmstrip would be.

**Meeting with no transcript** (audio tap failed but frames captured): transcript pane reads "No speech was transcribed" with the probable cause from the backend ("System audio tap could not start. Check Screen Recording permission.") and `[Open Settings]`.

**Loading**:
- Opening a meeting: filmstrip ruler and lanes render immediately from `meeting.json` (durations are known); thumbs fade in as they decode (opacity 0→1, 120 ms, staggered by arrival, not by index). Transcript renders from `transcript.jsonl` streamed; first 50 segments appear within one frame. No spinners anywhere in the main view. If `transcript.jsonl` takes > 400 ms, a thin indeterminate bar under the toolbar (like Safari's) appears.
- Library sheet: rows render from SQLite instantly; micro-filmstrip thumbs fade in. Search shows results per keystroke; a 2 px progress bar under the search field if a query exceeds 200 ms.
- Diarization after a meeting: live pill becomes "Finishing… ▰▰▰▱▱" determinate, with the time estimate "about 40 s". Review is available *during* this (speakers labelled `Speaker n` until it completes, then morph). Never block review on post-processing.
- Model loading at launch: Record button is disabled with tooltip "Loading speech model…" (≈2–4 s for Orukeet). The menu bar item is normal. If a Teams call is detected before the model is ready, the HUD still offers Record; the recording buffers audio and transcribes from the start once the model is up.

**Permission denied**:
- Microphone denied: Record button shows ⚠; clicking opens a popover: "Microphone access is off. Your side of calls won't be transcribed. [Open System Settings]". Recording still proceeds with system audio only, and the Live state shows a persistent `Me: muted (no permission)` lane label.
- Screen Recording denied: this blocks both system audio and snapshots, so recording is **not offered**. Record button disabled, HUD variant per §3 edge case, onboarding card re-shown as a banner at the top of the window: "Screen Recording is required to hear other participants. [Allow in System Settings]". Polls and clears itself.
- Accessibility denied: no blocking. Speakers are `Speaker n`. The first meeting with ≥2 unnamed speakers shows a one-time banner above the transcript: "Allow Accessibility to read names from Teams automatically. [Allow] [Not now]".
- Permission revoked mid-recording (user toggles it off in System Settings): the Live pill turns amber, the affected lane gets a `⚠` and the banner appears; recording continues with what remains. Logged into `meeting.json` as an `interruptions[]` entry and shown as a hatched band on the filmstrip at that time range.

**Errors**:
- Sidecar crash (audio tap or screen frames): auto-restart up to 3× within 30 s; filmstrip gets a hatched band for the gap; a toast "Screen capture restarted" slides from under the toolbar and goes away in 4 s. After 3 failures: banner "Screen capture stopped. Transcript continues. [Retry] [Details]".
- Disk full (< 500 MB free): toast at recording start "Low disk space: 420 MB free"; at < 100 MB the recording stops cleanly, saves what it has, and the Review state shows a banner with the reason.
- Model missing/corrupt: Record disabled; banner "Speech model not found. [Open Transcription Settings]". Settings pane highlights the model row with a 2 s accent pulse on arrival.
- Teams AX tree changed (adapter fails): silent fallback to `Speaker n`; Settings → Transcription shows "Speaker names from Teams: not available in this Teams version" with a `[Report]` that copies the AX dump to clipboard.
- MCP binary not found / not executable: Claude pane status reads "● meetings-mcp not reachable" in red with `[Reveal]`.
- Corrupt meeting folder: library row renders in `--label-secondary` with "Unreadable · [Show in Finder]"; opening it never crashes the window.
- All errors are *banners* (inline, inside the pane they concern) or *toasts* (transient, under the toolbar). No modal alerts except Delete Meeting confirmation.

---

## 7. Keyboard shortcuts

Global (work while Teams has focus, registered via Tauri global-shortcut):

| Keys | Action |
| --- | --- |
| ⌘⇧R | Record now / Stop recording |
| ⌘⇧N | "Not now" on the detection HUD |
| ⌘⇧M | Open Meetings Tracker window |

Main window:

| Keys | Action |
| --- | --- |
| Space | Play / pause transcript playback |
| ← / → | Playhead ±5 s |
| ⇧← / ⇧→ | Playhead ±30 s |
| ⌥← / ⌥→ | Previous / next snapshot |
| ⌥↑ / ⌥↓ | Previous / next speaker change |
| Home / End | Start / end (End re-pins LIVE when recording) |
| J / K / L | Rewind / pause / forward (Final Cut muscle memory; L repeats to speed up) |
| ⌘L | Library sheet |
| ⌘F | Find in transcript |
| ⌘G / ⌘⇧G | Next / previous find hit |
| ⌘= / ⌘- / ⌘0 | Zoom in / out / fit meeting |
| ⌘E | Edit title |
| ⌘R | Rename speaker at playhead |
| ⌘C (with transcript selection) | Copy as `[mm:ss] Speaker: text` |
| ⌘⇧C | Copy for Claude (whole meeting as Markdown with frame refs) |
| ⌘⇧E | Export transcript.md… |
| ⌘⇧F | Reveal meeting folder in Finder |
| ⌘⌫ | Delete meeting (confirm) |
| ⌘, | Settings |
| ⌘W | Close window to menu bar (does not quit) |
| ⌘Q | Quit (if recording: confirm sheet "Stop recording and quit?") |
| Esc | Dismiss sheet / popover / find bar / exit title edit |
| Space (hold) on stage | Quick Look the snapshot |
| 1 / 2 / 3 | Playback speed 1× / 1.5× / 2× |

Library sheet: ↑↓ move, Return open, Space preview, ⌫ delete, ⌘F focuses search (already focused on open), Esc closes.

---

## 8. Component inventory

Layout and chrome
- `AppWindow` — unified transparent titlebar, traffic-light inset, drag regions
- `Toolbar` — left group (Library), centre (TitleField, MetaLine), right group (RecordControl, ShareMenu, FindToggle, OverflowMenu)
- `TitleField` — editable window title, Voice Memos style
- `MetaLine` — date · time · duration · app glyph (or live meta)
- `LibrarySheet` — sheet container with backdrop, `SearchField`, `GroupedList`, `MeetingRow`
- `SettingsWindow` — sidebar + pane router; `SettingsSidebar`, `SettingsPane`
- `OnboardingView` — permission cards, model row

Timeline
- `Filmstrip` — the horizontal timeline; owns zoom, scroll, playhead, skimmer
- `TimeRuler` — adaptive ticks and labels
- `ThumbStrip` — true-time thumbs with stacking (`ThumbStack`, `ThumbBadge`)
- `SpeakerLanes` — up to 5 `SpeakerLane` rows + `OthersLane`
- `Playhead` — handle + line + LIVE tag
- `Skimmer` — pointer-follow line
- `GapBand` — hatched interruption/gap region
- `FindTicks` — accent ticks on ruler for search hits

Stage
- `Stage` — fitted image, crossfade layer, placeholder, prev/next
- `StageCaption` — app · window title · time · "n of m"
- `Lightbox` — Quick Look-style full-res overlay

Transcript
- `Transcript` — virtualised list, auto-scroll controller, selection → formatted copy
- `SpeakerRun` — run header (`SpeakerChip`, timestamp) + `Segment`s
- `Segment` — final / partial / current / ghost variants
- `FollowPill` — "⤓ Follow" re-engage
- `FindBar` — inline find with count and arrows
- `Banner` — inline, per-pane (unnamed speakers, permission, errors)

Recording
- `RecordControl` — morphs between RecordButton ↔ LivePill ↔ FinishingPill
- `LivePill` — red dot, timer, `LevelMeter`, Stop
- `LevelMeter` — 6 bars, 20 Hz
- `DetectionHUD` — standalone window; variants: detected / auto-recording / saved / hop-call / blocked
- `StatusItem` — menu bar icon states; `StatusPopover` with `MiniTranscript`

Speakers
- `SpeakerChip` — colour dot + name, fixed-width per meeting, click → rename
- `SpeakerRenamePopover` — field, suggestions, colour row, scope segmented, merge menu

Settings controls (native-look, CSS-only, no third-party kit)
- `GroupedForm`, `FormRow`, `Toggle`, `Segmented`, `PopUpButton`, `Slider`, `PathField`, `ShortcutRecorder`, `CodeBox` (with Copy), `PermissionRow`, `StatusDot`

Feedback
- `Toast` — under toolbar, 4 s
- `ConfirmSheet` — only for Delete and Quit-while-recording
- `ProgressBar` — thin indeterminate (toolbar) / determinate (pill, model copy)
- `Tooltip` — 11 px, 400 ms delay, native-looking

---

## 9. Design tokens

All colours map to macOS semantic colours. In the WKWebView, the Rust side injects the resolved system accent and appearance as CSS variables at launch and on `NSApp.effectiveAppearance` / accent change (Tauri event → `document.documentElement.style.setProperty`). Fallbacks below are the Sonoma defaults.

```css
:root {
  /* Accent — follows System Settings → Appearance → Accent colour */
  --accent:               var(--sys-accent, #0A84FF);        /* NSColor.controlAccentColor */
  --accent-text:          #FFFFFF;
  --accent-tint-12:       color-mix(in srgb, var(--accent) 12%, transparent);
  --accent-tint-24:       color-mix(in srgb, var(--accent) 24%, transparent);

  /* Labels — NSColor.labelColor family */
  --label:                rgba(0,0,0,.85);
  --label-secondary:      rgba(0,0,0,.50);
  --label-tertiary:       rgba(0,0,0,.26);
  --label-quaternary:     rgba(0,0,0,.10);

  /* Backgrounds */
  --bg-window:            #ECECEC;                          /* windowBackgroundColor */
  --bg-content:           #FFFFFF;                          /* textBackgroundColor (stage/transcript) */
  --bg-under-page:        #F5F5F5;                          /* underPageBackgroundColor (filmstrip well) */
  --fill-grouped:         rgba(255,255,255,.72);            /* inset grouped list cell */
  --fill-grouped-bg:      #F2F2F7;                          /* grouped form background */
  --fill-control:         rgba(0,0,0,.05);                  /* controlColor-ish */
  --fill-selected:        var(--accent-tint-12);            /* selectedContentBackgroundColor at low alpha */
  --fill-selected-strong: var(--accent);                    /* list selection when focused */
  --separator:            rgba(0,0,0,.10);                  /* separatorColor */
  --hairline:             rgba(0,0,0,.06);

  /* Semantic */
  --red:                  #FF3B30;  /* systemRed — recording */
  --orange:               #FF9500;  /* systemOrange — warnings, revoked permission */
  --green:                #34C759;  /* systemGreen — ✓ allowed, MCP reachable */
  --yellow:               #FFCC00;

  /* Speaker palette (7, fixed order; "Me" always = --accent) */
  --spk-1: #FF9F0A;  --spk-2: #BF5AF2;  --spk-3: #30B0C7;  --spk-4: #FF375F;
  --spk-5: #32D74B;  --spk-6: #64D2FF;  --spk-7: #AC8E68;

  /* Materials — applied via Tauri window effects; CSS variables are the fallback tints */
  --material-sidebar:     rgba(236,236,236,.80);  /* NSVisualEffectView .sidebar  */
  --material-hud:         rgba(40,40,40,.72);     /* .hudWindow, always dark      */
  --material-popover:     rgba(246,246,246,.85);  /* .popover                     */
  --material-sheet:       rgba(246,246,246,.90);  /* .sheet / .windowBackground   */
  --material-titlebar:    transparent;            /* titlebarAppearsTransparent   */
  --backdrop-dim:         rgba(0,0,0,.30);

  /* Type — SF Pro via -apple-system; SF Mono for timecodes */
  --font:        -apple-system, BlinkMacSystemFont, "SF Pro Text", "Helvetica Neue", sans-serif;
  --font-mono:   ui-monospace, "SF Mono", Menlo, monospace;
  --fs-title:    15px;  --lh-title:   20px;  --fw-title: 600;   /* window title, sheet headings */
  --fs-body:     13px;  --lh-body:    18px;  --fw-body:  400;   /* transcript, forms, rows */
  --fs-body-em:  13px;  --lh-body-em: 18px;  --fw-body-em: 600; /* speaker names, row titles */
  --fs-caption:  11px;  --lh-caption: 14px;  --fw-caption: 400; /* timestamps, meta, captions */
  --fs-caps:     11px;  --ls-caps:    .06em; --fw-caps:  600;   /* group headers, uppercase */
  --fs-time:     13px;  /* mono, tabular-nums */
  --fs-pill:     12px;  --fw-pill: 600;
  font-feature-settings: "tnum" 1;  /* on every element that shows time */

  /* Spacing — 4 px base */
  --sp-1: 4px;  --sp-2: 8px;  --sp-3: 12px;  --sp-4: 16px;  --sp-5: 20px;  --sp-6: 24px;  --sp-8: 32px;
  --toolbar-h: 52px;  --filmstrip-h: 136px;  --ruler-h: 18px;  --thumb-h: 56px;  --lane-h: 4px;  --lane-gap: 6px;
  --transport-h: 44px;  --row-h: 56px;  --row-h-compact: 36px;  --form-row-h: 40px;  --sidebar-w: 180px;

  /* Radii */
  --r-thumb: 4px;  --r-control: 6px;  --r-group: 10px;  --r-sheet: 12px;  --r-hud: 16px;  --r-pill: 999px;

  /* Shadows */
  --shadow-popover: 0 8px 32px rgba(0,0,0,.18), 0 0 0 1px rgba(0,0,0,.08);
  --shadow-hud:     0 8px 32px rgba(0,0,0,.28), 0 0 0 1px rgba(255,255,255,.08) inset;
  --shadow-sheet:   0 12px 40px rgba(0,0,0,.22);
  --shadow-thumb-hover: 0 2px 8px rgba(0,0,0,.18);

  /* Motion (mirrors §5; consumed by a tiny `useSpring(token)` hook) */
  --spring-ui:     400 30 1;
  --spring-layout: 220 28 1;
  --spring-snap:   700 40 .8;
  --spring-gentle: 120 20 1;
  --dur-xfade: 180ms;  --dur-fast: 120ms;  --dur-out: 160ms;
  --ease-out: cubic-bezier(.2,0,0,1);
}

@media (prefers-color-scheme: dark) {
  :root:not([data-theme="light"]) {
    --label:            rgba(255,255,255,.85);
    --label-secondary:  rgba(255,255,255,.55);
    --label-tertiary:   rgba(255,255,255,.25);
    --label-quaternary: rgba(255,255,255,.10);
    --bg-window:        #1E1E1E;
    --bg-content:       #1E1E1E;
    --bg-under-page:    #161616;
    --fill-grouped:     rgba(255,255,255,.06);
    --fill-grouped-bg:  #1C1C1E;
    --fill-control:     rgba(255,255,255,.08);
    --separator:        rgba(255,255,255,.10);
    --hairline:         rgba(255,255,255,.06);
    --red: #FF453A; --orange: #FF9F0A; --green: #30D158; --yellow: #FFD60A;
    --material-sidebar: rgba(30,30,30,.72);
    --material-popover: rgba(40,40,40,.80);
    --material-sheet:   rgba(36,36,36,.90);
    --backdrop-dim:     rgba(0,0,0,.45);
    --shadow-popover:   0 8px 32px rgba(0,0,0,.5), 0 0 0 1px rgba(255,255,255,.08);
  }
}
:root[data-theme="dark"] { /* same block as above, for explicit override from the Rust side */ }

@media (prefers-reduced-motion: reduce) {
  :root { --dur-xfade: 120ms; --dur-fast: 0ms; --dur-out: 0ms; }
  /* springs are replaced by opacity-only 120 ms ease-out in the hook */
}
```

Type usage rules: transcript body is 13/18 `--label`; speaker names 13/18 600 in the speaker colour; timestamps 11 mono tabular in `--label-secondary`; window title 15/20 600; ruler labels 11 mono `--label-tertiary`; group headers 11 caps `--label-secondary`; no font size other than 11, 12, 13, 15 anywhere, and 12 only inside pills.

Materials: window background uses Tauri `window.setEffects({ effects: ['underWindowBackground'] })` for the filmstrip well and `sidebar` for the Settings sidebar; HUD and popover windows use `hudWindow` and `popover`. The CSS variables above are what paints when effects are unavailable (e.g. screenshots in CI).

---

## 10. Why this beats a list-detail layout for this owner

He has one meeting app, several meetings a day, and one consumer of the output (Claude). He does not need to *manage* meetings; he needs to *re-enter* one quickly, confirm who said what next to what slide, fix a speaker name, and copy it out. Lockstep makes the time axis the whole UI: the filmstrip is the summary, the lanes are the participant list, the stage plus transcript is the content, and the only chrome is a title and a Record button. The library is a sheet because it is used for seconds, not minutes. While he is in Teams the app is a red dot and a counter in the menu bar, and that is all it should be.
