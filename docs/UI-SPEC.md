# Meetings Tracker — UI Specification

Status: authoritative v1, 2026-10-31. Supersedes `docs/ui-concepts/*.md`. Companion to `docs/DESIGN.md` §3.1. A React engineer builds from this document without asking questions; anything not stated here is decided by the nearest Apple reference (Notes for list/detail, System Settings for forms, FaceTime for the recording pill, Voice Memos for in-place title editing).

Lineage: the "Shelf" concept (Notes-style three-column, browse-first) won the judging. This spec is Shelf with the following grafts and cuts, all of which are already applied below:

- Grafted from "Glance": menu bar discipline (static glyph, red dot, optional timer, nothing animates in the menu bar), the status block at the top of the menu bar menu (last two finalised lines, who is speaking, snapshot freshness, visible and cancellable 10 s stop grace), the Problem HUD (one orange icon, one action, recording continues with whatever still works), permission re-grant resuming streams without restarting the meeting, Reduce Transparency and Reduce Motion mirrored from `NSWorkspace`, sentence-case section captions, "shown since mm:ss" caption on stale frames, diarization relabel without regrouping, Delete via a native `NSAlert` sheet to `~/.Trash` as the only modal in the app.
- Grafted from "Lockstep": `playhead_ms` as the single source of truth for transcript highlight, filmstrip ring, scrubber and caption; `⌥←`/`⌥→` snapshot stepping; find hits drawn as accent ticks on the scrubber; Record not offered when Screen Recording is off (a button that would fail is never shown); "hop calls" HUD (Keep recording / Switch); model-not-ready still records and catches up; nothing animates while the pointer is dragging.
- Cut from Shelf: People section and voice-embedding "Everywhere" rename; in-app Trash with 30-day purge; Starred; the 4-bar density glyph on list rows; sidebar count badges; the toolbar→pill morph (now a crossfade); the optional "Tink" sound; the global `⌘R` hijack while the HUD is visible; the speaker talk-band scrubber (the scrubber keeps frame ticks and find ticks only); the heartbeat-file "Claude connected" status (now a one-shot `meetings-mcp --check`); shared-layout selection pills (selection simply appears on the new row, as Notes actually does); the lightbox shared-element transition and side panel (plain Quick Look overlay).
- Never adopted from any concept: pulsing REC dot, animated menu bar glyph, HUD flight into the menu bar, pause/resume, countdown HUD, Option-click silent record, transport bar / silent transcript playback, zoomable true-time filmstrip, speaker lanes, LSUIElement (no Dock icon), NSPopover-hosted webview.

---

## 0. The three rules

Every decision below follows from these, in priority order.

1. **Find in under two seconds.** Search is one keystroke away from everywhere (`⌘F`), results are grouped by meeting, and a hit lands on the exact transcript line with its snapshot active.
2. **Nothing moves unless you moved it.** The live transcript grows, the timer ticks, the waveform follows the signal. Everything else is still. No in-window toasts, no pulsing, no auto-scroll that fights the reader, no staggered entrances, nothing animates on initial render.
3. **Looks like Apple shipped it.** If a control exists in System Settings or Notes we draw it the way they draw it, including the 0.5 px hairlines, the 10 px inset-group radius, the `-apple-system` 13/11 type pair and the sidebar material that lets the wallpaper through.

Copy rules used throughout: sentence case everywhere (System Settings no longer uppercases captions). Errors say what happened, what still works and offer one action. Never "Something went wrong", never "Oops", never "Denied" (Apple's word is the toggle being off). No exclamation marks. No red icon larger than 16 px.

---

## 1. Information architecture

```
Meetings Tracker (app, regular Dock icon, keeps running when the window is closed)
│
├── Main window  "Meetings Tracker"                 default 1240×780 · min 980×600
│   ├── Sidebar (column 1, sidebar material, 200 px, 180–280, collapsible ⌥⌘S)
│   │   ├── Library
│   │   │   ├── All Meetings
│   │   │   ├── Today
│   │   │   └── This Week
│   │   └── ⚙ Settings (bottom)
│   ├── List (column 2, 320 px, 260–420)
│   │   ├── Search field (always visible) + scope control (only while searching)
│   │   ├── Live / Detected / Processing row (own unlabelled section at top, when present)
│   │   ├── Sticky section headers: Today · Yesterday · <weekday> · Last week · <Month YYYY>
│   │   ├── Meeting rows
│   │   └── Status bar "142 meetings · 31.2 GB"
│   └── Detail (column 3, fills)
│       ├── Toolbar (52 px): editable title · meta line · participant chips · ⤓ · ⋯
│       │   └── while recording: RecordingPill (32 px) replaces the toolbar content (crossfade)
│       ├── Banner slot (0 or 1 banner, 36 px, pushes content down)
│       ├── Filmstrip (80 px) + FrameCaption (14 px) + Scrubber (2 px track, 24 px hit zone)
│       └── Transcript (virtualised, speaker-grouped, inline screen-change markers)
│           └── LatestButton capsule (live, only when not following)
│
├── Settings window (⌘,)  720×520, System Settings style
│   ├── General · Transcription · Storage · Permissions · Connect to Claude
│
├── Onboarding window (first run only)  560×440
│   ├── Welcome · Microphone · Screen Recording · Accessibility · Models · Done
│
├── HUD panel (one borderless non-activating NSPanel, reused for 5 variants)
│   ├── Detected · Recording (auto mode) · Saved · Problem · New call
│
├── Lightbox (overlay inside the main window, Quick Look style)
├── Popovers (inside the main window): SpeakerRename · FramePreview
├── Native sheets: Delete meeting (NSAlert) · Quit while recording (NSAlert)
│
└── Menu bar item (native TrayIcon + native Menu; no web content)
```

Navigation model: the sidebar filters the list; the list selects the detail. Selection, column widths, sidebar collapsed state and per-meeting transcript scroll position persist across launches in `ui-state.json` (never inside a meeting folder). There is no "live view" screen: the live meeting is a row in the list and a detail that happens to be growing. The only recording-specific chrome in the main window is the 32 px RecordingPill.

Windows in Tauri terms:

| Window label | Tauri config | Notes |
|---|---|---|
| `main` | `titleBarStyle: Overlay`, `hiddenTitle: true`, `transparent: true`, vibrancy `Sidebar` via `window-vibrancy`, traffic lights inset (20, 20) | Closing hides; app keeps running. Re-shown by Dock click, menu bar "Open Meetings Tracker", `⌃⌥⌘M`. |
| `settings` | `decorations: true`, fixed 720×520, not resizable, `titleBarStyle: Overlay` | Single instance; `⌘,` focuses it. |
| `onboarding` | fixed 560×440, not resizable, no minimise/zoom | Shown once; `settings.onboarding_complete` gates it. |
| `hud` | `decorations: false`, `alwaysOnTop: true`, `focus: false`, `visibleOnAllWorkspaces: true`, `skipTaskbar: true`, `transparent: true`, vibrancy `HudWindow`, 360×76 | Rust positions it 12 px under the menu bar, 12 px from the right edge of the display that holds the Teams window (else the main display). Hidden, never destroyed. |

---

## 2. Screens

Conventions in wireframes: `●●●` traffic lights; `[ Button ]` push button; `( Item ▾ )` pop-up button; `(●)` toggle on, `( )` off; `[✓]` checkbox; `◉` 20 px icon tile; `▮` thumbnail; `⋯` more menu; `⤓` export menu. All text shown is the exact copy to ship.

### 2.1 Main window, idle, a meeting selected

```
┌──────────────────────────────────────────────────────────────────────────────────────────────┐
│ ●●●   ▢              │ 🔍 Search                        │ Weekly sync — Platform        ⤓  ⋯   │
│──────────────────────│──────────────────────────────────│───────────────────────────────────────│
│                      │ Today                            │ Fri 31 Oct 2026 · 14:02 · 48 min       │
│ Library              │ ┌──────────────────────────────┐ │ Priya · Daniel · Me · +2               │
│  ◉ All Meetings      │ │ Weekly sync — Platform  14:02│ │                                        │
│  ◉ Today             │ │ 48 min · Priya, Daniel, Me   │ │ ┌────┐┌────┐┌────┐┌────┐┌────┐┌────┐  │
│  ◉ This Week         │ │ 6 snapshots                  │ │ │ ▮▮ ││ ▮▮ ││ ▮▮ ││ ▮▮ ││ ▮▮ ││ ▮▮ │ →│
│                      │ └──────────────────────────────┘ │ │02:10││08:44││12:03││19:30││27:16││41:0│  │
│                      │   1:1 with Daniel         10:30  │ └────┘└────┘└────┘└────┘└────┘└────┘  │
│                      │   22 min · Daniel, Me            │  Q3 roadmap.pptx — slide 4             │
│                      │                                  │ ─┼──┼───┼──────┼───────┼─────────┼──── │
│                      │ Yesterday                        │────────────────────────────────────────│
│                      │   Vendor review           16:00  │                                        │
│                      │   35 min · Sam, Alex, Me         │  02:10  Priya                          │
│                      │   11 snapshots                   │  So the thing I wanted to flag on the  │
│                      │   Design crit             11:00  │  roadmap is the migration date. We     │
│                      │   58 min · Priya, Sam, Me, +4    │  said mid-November but infra needs two │
│                      │   31 snapshots                   │  more weeks.                           │
│                      │                                  │                                        │
│                      │ Monday                           │  02:31  Me                             │
│                      │   Planning                09:00  │  That pushes QA into the holiday       │
│                      │   …                              │  freeze.                               │
│                      │                                  │                                        │
│                      │                                  │  02:38  Daniel                         │
│                      │                                  │  We could split it. Ship the read path │
│                      │                                  │  first, then writes in January.        │
│                      │                                  │                                        │
│                      │                                  │  ─ 08:44 · screen changed ──────── ▮   │
│                      │                                  │  08:46  Priya                          │
│                      │                                  │  Here's the dependency graph…          │
│ ⚙ Settings           │ 142 meetings · 31.2 GB           │                                        │
└──────────────────────────────────────────────────────────────────────────────────────────────┘
```

Sidebar
- Rows 28 px tall, 10 px horizontal inset, 13 px label, 16 px SF-Symbol-style icon in a 20 px rounded (5 px) coloured tile (All Meetings: grey `tray.full`, Today: red `calendar`, This Week: blue `calendar.badge.clock`). No count badges.
- Selection: full-row fill, 6 px radius, `--fill-selected` with `--accent-text` label when the window is key, `--fill-selected-inactive` with `--label-primary` when not. Selection appears on the new row without sliding.
- `▢` in the titlebar area toggles the sidebar (`⌥⌘S`). `⚙ Settings` row at the bottom opens the Settings window.

List
- Search field 28 px tall, 10 px inset, 6 px radius, `--fill-tertiary` background, placeholder "Search". Always visible.
- Section headers: 11 px semibold `--label-secondary`, sentence case ("Today", "Yesterday", "Wednesday", "Last week", "October 2026"), sticky, 24 px tall.
- Rows 64 px: line 1 title 13 px semibold `--label-primary` with start time right-aligned 11 px `--label-secondary` tabular; line 2 "48 min · Priya, Daniel, Me" 11 px `--label-secondary`, participants truncated with "+N", "Me" last; line 3 "6 snapshots" 11 px `--label-tertiary`, omitted when zero. Selection fill as the sidebar. Hover `--fill-quaternary`, 80 ms.
- Status bar 24 px: "142 meetings · 31.2 GB" 11 px `--label-secondary`, centred.
- Title fallback when the meeting has no title: "Teams call" (or "Recording" for manual recordings).

Detail toolbar (52 px)
- Title: 15 px semibold inline-editable. Click to edit (`⌘L`): same box becomes a text field with no border change; `Return` commits, `Esc` reverts. Empty commit reverts to the fallback title.
- Meta line 11 px `--label-secondary`: "Fri 31 Oct 2026 · 14:02 · 48 min". Participant chips: 20 px avatar with initials in the speaker colour + name 11 px; click → SpeakerRename popover for that speaker.
- `⤓` Export pop-up menu items: "Export as Markdown…", "Copy Transcript", "Copy for Claude" (Markdown with `![mm:ss](frames/…)` lines), "Reveal in Finder".
- `⋯` menu items: "Rename Speakers…" (opens the popover on the first unnamed speaker), "Re-run Speaker Identification", separator, "Delete Meeting…".

Filmstrip (80 px: 60 px thumb + 6 px gap + 14 px caption)
- Thumbnails 96×60, 6 px radius, 8 px gap, `--shadow-thumb` hairline, horizontal scroll, `scroll-snap-type: x proximity`. Caption under each: `mm:ss` 11 px tabular `--label-secondary`.
- Active thumb: 2 px `--accent` ring with 2 px inset (box-shadow, so no layout change).
- FrameCaption below the strip (14 px): the active frame's `window_title`, 11 px `--label-secondary`, middle-truncated, suffixed with " · shown since 08:44" when the frame is older than 60 s relative to the playhead.
- Scrubber under the caption: 2 px track `--fill-primary`, full width; 1 px × 4 px `--label-tertiary` tick per frame; accent 2 px playhead; find hits as 1 px × 6 px `--accent` ticks while a search is active. Hit zone 24 px tall. Hover shows a `mm:ss` tooltip at the pointer.

Transcript
- Speaker groups: consecutive segments with the same speaker and < 4 s gap. Group header: `mm:ss` 11 px tabular `--label-secondary` in a 72 px left gutter, speaker name 13 px semibold in the speaker colour. Body 13 px / 20 px `--label-primary`, max measure 68 ch. Groups separated by 16 px. Body text never carries colour.
- Current group (contains `playhead_ms`): 3 px `--accent` bar in the gutter at x = 64, full group height, 1.5 px radius. It moves when the playhead moves (see §5).
- Hover a group: background `--fill-quaternary`, 6 px radius, and a `⧉` 16 px icon button at the right edge ("Copy" tooltip) that copies `[02:10] Priya: …` for that group.
- Screen-change marker: 24 px row, hairline left and right, text "08:44 · screen changed" 11 px `--label-tertiary`, 24×15 thumbnail glyph at right. Hover → FramePreview popover (240×150). Click → sets `playhead_ms` to the frame offset. Markers are rendered at the same positions as `![08:44](frames/000123.jpg)` lines in `transcript.md`, so what the user sees equals what Claude reads over MCP.
- Timestamps are clickable (sets the playhead and selects the group). `⌥`-click copies `[02:10](meeting://<id>?t=130000)`.
- `⌘C` with a selection copies `[mm:ss] Speaker: text` lines, one per group, not raw DOM text.

### 2.2 Main window, recording in progress

```
┌──────────────────────────────────────────────────────────────────────────────────────────────┐
│ ●●●   ▢              │ 🔍 Search                        │   ╭───────────────────────────────╮    │
│                      │                                  │   │ ● REC  12:41  ▁▃▅▂▇▃▁▂▅▃  ■ Stop│    │
│──────────────────────│──────────────────────────────────│   ╰───────────────────────────────╯    │
│ Library              │ ┌──────────────────────────────┐ │ Microsoft Teams · started 14:02        │
│  ◉ All Meetings      │ │ ● Recording             12:41│ │ Priya · Daniel · Me                    │
│  ◉ Today             │ │ Microsoft Teams              │ │                                        │
│  ◉ This Week         │ │ Priya, Daniel, Me            │ │ ┌────┐┌────┐┌────┐┌────┐              │
│                      │ └──────────────────────────────┘ │ │ ▮▮ ││ ▮▮ ││ ▮▮ ││ ▮▮ │  4 snapshots │
│                      │ Today                            │ │02:10││08:44││10:03││12:30│              │
│                      │   Weekly sync — Platform  14:02  │ └────┘└────┘└────┘└────┘              │
│                      │   …                              │  Q3 roadmap.pptx — slide 6             │
│                      │                                  │────────────────────────────────────────│
│                      │                                  │  ⋮                                     │
│                      │                                  │  12:03  Speaker 2                      │
│                      │                                  │  I think the read path is fine but the │
│                      │                                  │  write path needs the new schema first.│
│                      │                                  │                                        │
│                      │                                  │  12:30  Priya                          │
│                      │                                  │  Right, and that's what slide six is   │
│                      │                                  │  sho▍                                  │
│                      │                                  │                                        │
│                      │                                  │                           ╭──────────╮ │
│ ⚙ Settings           │ 143 meetings · 31.2 GB           │                           │ ↓ Latest │ │
└──────────────────────────────────────────────────────────────────────────────────────────────┘
```

- Live row: sits in its own unlabelled section above "Today". 8 px solid `--accent-red` dot (static), "Recording" 13 px semibold, timer 13 px semibold tabular right-aligned, line 2 "Microsoft Teams" (or the inferred title once known), line 3 participants. It is **not** auto-selected when the window opens mid-meeting unless nothing else is selected.
- RecordingPill replaces the toolbar content with a 150 ms crossfade (toolbar content fades out, pill fades in; no size morph). Pill: 32 px tall, `--r-pill`, `--material-hud` (dark, white text), centred, 10 px below the titlebar. Contents: 8 px `--accent-red` dot (static), "REC" 11 px semibold, timer 13 px semibold tabular, Waveform 120×20 (24 bars, `transform: scaleY` from the RMS envelope at 20 fps, no transition), `■ Stop` plain button. Below the pill, the meta line reads "Microsoft Teams · started 14:02".
- Partial text (recogniser's unfinalised tail) renders in `--label-tertiary` followed by a 1 px × 14 px caret in the speaker colour blinking at the macOS cadence (530 ms on, 530 ms off, step, no fade). When the segment finalises the text snaps to `--label-primary` with no transition.
- Auto-follow: the transcript follows the tail only while the user is already within 24 px of the bottom. Scrolling up stops following and the `↓ Latest` capsule (28 px, `--r-pill`, `--material-popover`, `--shadow-popover`, 13 px) fades in bottom-right with 16 px margins. Click or `End` resumes following. The capsule fades out when following resumes.
- New snapshot: appends at the right end; the strip scrolls to show it only if it was already scrolled to the end. If not, a 4 px `--accent` dot under the new thumb's caption says "new since you looked"; it clears the first time that frame becomes active.
- Unnamed clusters show as "Speaker 2" in `--label-secondary` until AX or diarization gives a name; the name replaces the label in place (200 ms crossfade, the only crossfade in the transcript). Groups never re-group during a live relabel; regrouping happens on next open.
- Sub-label on the live row when a stream is missing: "Mic only" / "No microphone" / "Snapshots paused" in `--accent-orange` 11 px after the timer.
- If the main window is open mid-call and the live row is not selected, a 28 px capsule "● Recording · 12:41 · Show" sits bottom-centre of the detail column (same style as `↓ Latest`); "Show" selects the live row.

### 2.3 Main window, processing (after the call ends)

- The live row moves into "Today" as a normal row. Line 2 reads "Processing…" and a 2 px indeterminate `--accent` bar (1.2 s cycle) runs along the row's bottom edge. When `meeting://ready` arrives, line 2 becomes "48 min · Priya, Daniel, Me" and the bar disappears.
- Detail: the pill crossfades back to the normal toolbar. Banner: "Separating speakers… this takes about 20 s" with no button. The transcript is readable throughout with "Speaker N" labels; labels update in place when ready.
- If the call ended but the stop grace is running, the live row line 2 reads "Call ended · stopping in 10 s" counting down, with a plain "Keep Recording" button at the right of the row; the pill shows the same text in place of the waveform.

### 2.4 Search

`⌘F` focuses the search field from anywhere in the main window. Search scope defaults to the current sidebar selection; a segmented control appears under the field once there is text.

```
│ 🔍 migration date                    ✕ │
│  ( This selection ) ( All )            │
│────────────────────────────────────────│
│ 3 meetings · 7 results                 │
│ ┌────────────────────────────────────┐ │
│ │ Weekly sync — Platform      Fri    │ │
│ │ 02:10 Priya  …flag on the roadmap  │ │
│ │   is the **migration date**. We…   │ │
│ │ 19:30 Daniel …if the **migration** │ │
│ │   **date** slips we…               │ │
│ │ 41:02 Me     …before the **migra…  │ │
│ │   + 2 more                         │ │
│ └────────────────────────────────────┘ │
│   Planning                  Mon        │
│   04:12 Me   …**migration** can't…     │
│   …                                    │
```

- Debounce 120 ms. FTS5 across transcript text, titles, participant names and frame window titles (so "roadmap.pptx" finds the meeting where that file was shared and lands on that frame). Results replace list rows without animation.
- Groups by meeting, up to 3 hits per group, "+ N more" expands inline. Snippet from FTS5 `snippet()`, match in 13 px semibold `--label-primary`, rest `--label-secondary`.
- Selecting a hit: opens the meeting, sets `playhead_ms` to the hit's offset, scrolls the transcript so the group sits at 1/3 viewport, highlights matched words with `--fill-highlight`, flashes the group, and the scrubber shows all hits in that meeting as accent ticks. Detail toolbar shows "3 of 7" with `‹ ›` while a search is active; `⌘G` / `⇧⌘G` step.
- Frame-title hits render as "08:44 ▮ Q3 **roadmap.pptx** — slide 4" rows.
- `Esc` clears the search and restores the list to its previous scroll position. `✕` does the same.
- Empty: "No results for “migration date”" 13 px `--label-secondary`, centred in the list; when scoped: a link-style button below, "Search in All Meetings".

### 2.5 Speaker rename popover

Opens from a speaker name in the transcript, a participant chip, or `⋯ › Rename Speakers…`. Anchored to the clicked element, 280 px wide, `--material-popover`, `--r-group`, `--shadow-popover`, no arrow (Sonoma style).

```
┌────────────────────────────────┐
│ Rename speaker                 │  11 px caption, secondary
│ ┌────────────────────────────┐ │
│ │ Speaker 2                ⊗ │ │  text field, prefilled, all selected
│ └────────────────────────────┘ │
│ Suggestions                    │  11 px caption
│  ◉ Priya          in this call │  AX names seen in this meeting, unassigned
│  ◉ Sam            in this call │
│  ◉ Daniel         recent       │  names from the last 30 meetings, by frequency
│────────────────────────────────│
│ [✓] Apply to all 14 segments   │  6 min 12 s of speech
│     Will merge with Priya      │  shown only when the name already exists in this meeting
│                                │
│                [ Cancel ] [Done]│
└────────────────────────────────┘
```

- `Return` = Done, `Esc` = Cancel. Typing filters the suggestions; clicking a suggestion fills the field.
- "Apply to all 14 segments" is checked by default; unchecked, only the clicked group is renamed (how a misattributed segment is fixed). The second line shows total speech time.
- Renaming to a name that already exists in this meeting merges the clusters; the inline note "Will merge with Priya" appears, no dialog.
- Rename is per meeting. It writes `speaker` and `speaker_source: "user"` on affected segments and updates `meeting.json` participants. Labels in the open transcript change in place with the 200 ms crossfade; nothing scrolls, nothing regroups until next open.

### 2.6 Lightbox (Quick Look)

Double-click a thumbnail, or `Space` with the filmstrip focused.

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ ✕                                                                      3 of 14   ⤓   │
│                                                                                      │
│                 ┌──────────────────────────────────────────────────┐                 │
│                 │                                                  │                 │
│                 │                [ frame at display size ]         │                 │
│                 │                                                  │                 │
│                 └──────────────────────────────────────────────────┘                 │
│                                                                                      │
│            Q3 roadmap.pptx — slide 4 · 08:44                                         │
│            Priya: “Here's the dependency graph…”                                     │
│ ‹                                                                                  › │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

- Overlay inside the main window: backdrop `--bg-content` at 92 % (no blur, keeps the slide crisp). Image letterboxed with 48 px margins, `--r-group`. Caption 13 px `--label-secondary`; the quoted line is the first segment at or after the frame offset, 13 px `--label-primary`.
- `←` `→` step frames and set `playhead_ms` behind. `⤓` saves the JPEG to `~/Downloads` as `<meeting title> — 08-44.jpg`. `Esc` or `✕` closes. Opening and closing are 150 ms fades; there is no shared-element transition.

### 2.7 HUD panel

One 360×76 non-activating panel, `--material-hud`, `--r-hud` 14 px, `--shadow-hud`, 12 px inner padding, 32 px app icon at left (or a 20 px state symbol for Problem/Saved). Title 13 px semibold white, body 11 px `rgba(255,255,255,0.6)`, two lines max. Buttons: default style 28 px (`--accent` fill, white text, `--r-control`) and plain 11 px text buttons. Hover anywhere reveals an `✕` at top-left (16 px). It never takes focus; typing in Teams keeps going to Teams. `Esc` does nothing (not focused, by design). The global shortcut `⌃⌥⌘R` acts as the default button while a Detected or New-call HUD is visible.

Variant A — Detected (setting "When a Teams call starts" = Ask)
```
┌──────────────────────────────────────────────────────────┐
│ [icon]  Teams call started                   ┌────────┐  │
│         “Q4 planning” · 3 people             │ Record │  │
│         Mic, others' audio and snapshots     └────────┘  │
│                                                Not now   │
└──────────────────────────────────────────────────────────┘
```
Line 2 is the AX window title, or "Microsoft Teams" when none is readable yet; "· 3 people" only when the participant count is known. Auto-dismiss after 20 s (slides out); hovering pauses the timer. "Not now" dismisses and suppresses re-prompting until this call window disappears. The menu bar keeps the detected dot and the list keeps the grey Detected row, so the offer stays one click away without nagging.

Variant A′ — Detected, but Screen Recording is off (Record is not offered)
```
┌──────────────────────────────────────────────────────────┐
│ ⚠       Can't record this call                           │
│         Screen Recording is off, so others' audio and    │
│         the shared screen can't be captured.             │
│                               [ Open System Settings ]   │
└──────────────────────────────────────────────────────────┘
```
Orange `exclamationmark.triangle.fill` 20 px. No auto-dismiss. Dismiss via `✕`, or automatically the moment the permission is granted (the panel then becomes Variant A with the timer reset).

Variant B — Recording (setting = Always record, or Record pressed in A)
```
┌──────────────────────────────────────────────────────────┐
│ [icon]  Recording Teams call                 ┌────────┐  │
│         “Q4 planning”                        │  Stop  │  │
│                                              └────────┘  │
└──────────────────────────────────────────────────────────┘
```
Shown for 4 s then slides out. When reached from A, the panel's content crossfades (150 ms); the panel does not change size. "Stop" is a standard (not default) button.

Variant C — Saved
```
┌──────────────────────────────────────────────────────────┐
│ ✓       Meeting saved                        ┌────────┐  │
│         48 min · 6 snapshots · Priya, Daniel, Me │ Open │  │
│                                              └────────┘  │
└──────────────────────────────────────────────────────────┘
```
Shown when `meeting://ready` arrives, only if the main window is not already showing that meeting. Auto-dismiss 8 s. "Open" shows the main window on that meeting. Green `checkmark.circle.fill` 20 px.

Variant D — Problem (reused for every runtime failure; copy table in §2.12)
```
┌──────────────────────────────────────────────────────────┐
│ ⚠       Screen Recording was turned off                  │
│         Recording your microphone only.                  │
│                               [ Open System Settings ]   │
└──────────────────────────────────────────────────────────┘
```
Orange icon, exactly one action, no auto-dismiss. When the problem clears, the title crossfades to "Back to full recording" for 3 s then slides out.

Variant E — New call while recording (hop calls)
```
┌──────────────────────────────────────────────────────────┐
│ [icon]  New Teams call                       ┌────────┐  │
│         “Vendor review” started              │ Switch │  │
│         The current recording is 23:41 long  └────────┘  │
│                                           Keep recording │
└──────────────────────────────────────────────────────────┘
```
"Switch" stops the current recording (normal finish) and starts a new one. "Keep recording" dismisses. Auto-dismiss 20 s = Keep recording.

### 2.8 Menu bar item

Native `TrayIcon` + native `Menu` through Tauri. No web content. Glyph: 16 px template image of a "transcript" mark (three lines and a dot). States, all static:

| State | Glyph | Trailing text |
|---|---|---|
| Idle | plain template glyph | — |
| Detected | glyph + 5 pt `--accent` dot bottom-right (non-template so it keeps its colour) | — |
| Recording | glyph + 5 pt `systemRed` dot | `12:41` 11 px tabular, optional ("Show timer in menu bar", on by default) |
| Processing | glyph + 5 pt `--label-secondary` dot | — |
| Problem | glyph + 5 pt `systemOrange` dot | — |

Nothing in the menu bar animates, pulses or bounces, in any state.

Menu while recording (the first block is the status card: disabled items, updated live while the menu is open):
```
┌───────────────────────────────────────┐
│ Recording · Teams · 12:41             │  disabled, 13 px
│ Priya   …second week we lose the ov…  │  last two finalised segments, disabled, truncated to 40 chars
│ Me      Right, and the EU team is o…  │
│ ▸ Sam is speaking                     │  AX active speaker; "Speaker names off" when AX is unavailable
│ 4 snapshots · last 0:12 ago           │  or "No screen shared"
│───────────────────────────────────────│
│ Stop Recording                 ⌃⌥⌘R  │
│ Open Live Transcript                  │
│───────────────────────────────────────│
│ Recent                                │  disabled
│   Weekly sync — Platform      14:02   │
│   1:1 with Daniel             10:30   │
│   Vendor review           Yesterday   │
│───────────────────────────────────────│
│ Open Meetings Tracker          ⌃⌥⌘M  │
│ Settings…                        ⌘,   │
│ Quit Meetings Tracker            ⌘Q   │
└───────────────────────────────────────┘
```
Status block per state:
- Idle: "Not recording" / "Watching for Teams calls"; first action "Record Now  ⌃⌥⌘R".
- Detected: "Teams call in progress" / "“Q4 planning” · started 2 min ago"; actions "Record Teams Call  ⌃⌥⌘R", "Not for This Call".
- Recording, during stop grace: first line "Call ended · stopping in 10 s"; first action "Keep Recording".
- Processing: "Finishing up · 48 min" / "Separating speakers…"; action "Open Meeting".
- Problem: the Problem HUD's title and body as two disabled lines; action = the HUD's action.
- Recent: last 5 meetings, "Today" meetings show the time, others the relative day. Clicking opens the main window on that meeting.
- "Open Live Transcript" shows the main window and selects the live row.

### 2.9 Settings window (⌘,)

720×520, System Settings style: sidebar material on the left (180 px), scrolling form canvas on the right (`--bg-grouped`, 20 px padding). Pane switch is a 150 ms crossfade. Section captions 11 px `--label-secondary`, sentence case, 6 px below the caption to the group. Groups: `--bg-group-cell`, `--r-group`, hairline between rows, rows 36 px (44 px with description), 16 px horizontal padding. Footnotes 11 px `--label-secondary` under groups.

General
```
┌──────────────────────────────────────────────────────────────────────┐
│ ●●●  Settings                                                        │
│──────────────┬───────────────────────────────────────────────────────│
│ ◉ General    │ Recording                                             │
│ ◉ Transcrip… │ ┌───────────────────────────────────────────────────┐ │
│ ◉ Storage    │ │ When a Teams call starts          ( Ask ▾ )       │ │
│ ◉ Permissions│ │───────────────────────────────────────────────────│ │
│ ◉ Connect to │ │ Record shortcut                   ⌃⌥⌘R  [ Change ]│ │
│   Claude     │ │───────────────────────────────────────────────────│ │
│              │ │ Show timer in menu bar                      (●)   │ │
│              │ │───────────────────────────────────────────────────│ │
│              │ │ Launch at login                             (●)   │ │
│              │ └───────────────────────────────────────────────────┘ │
│              │ Ask shows a prompt you can ignore. Always record      │
│              │ starts as soon as a call connects. Never only shows   │
│              │ a dot in the menu bar.                                │
│              │                                                       │
│              │ Snapshots                                             │
│              │ ┌───────────────────────────────────────────────────┐ │
│              │ │ Capture the shared screen                   (●)   │ │
│              │ │───────────────────────────────────────────────────│ │
│              │ │ Check every                 ( 5 seconds ▾ )       │ │
│              │ │───────────────────────────────────────────────────│ │
│              │ │ Sensitivity          Fewer ─────●───── More       │ │
│              │ └───────────────────────────────────────────────────┘ │
│              │ Only frames that look different from the last one    │
│              │ are kept. More keeps subtler changes.                 │
└──────────────┴───────────────────────────────────────────────────────┘
```
Pop-up values: "Ask" · "Always record" · "Never". "Check every": 2, 5, 10, 30 seconds. Sensitivity slider 5 stops mapping to phash thresholds.

Transcription
```
│ Engine                                                                │
│ ┌───────────────────────────────────────────────────────────────────┐ │
│ │ (●) Orukeet v0.1.0 · live             Installed · 670 MB     ✓    │ │
│ │ ( ) Whisper large-v3-turbo            Not installed · 1.6 GB  [ Download ] │
│ └───────────────────────────────────────────────────────────────────┘ │
│ Orukeet transcribes while you talk. Whisper punctuates better but    │
│ isn't live; it runs after the meeting if selected.                   │
│                                                                       │
│ Speakers                                                              │
│ ┌───────────────────────────────────────────────────────────────────┐ │
│ │ Read speaker names from Teams                               (●)   │ │
│ │───────────────────────────────────────────────────────────────────│ │
│ │ Separate voices after the meeting                           (●)   │ │
│ │───────────────────────────────────────────────────────────────────│ │
│ │ Speaker models                        Installed · 3 models   ✓    │ │
│ └───────────────────────────────────────────────────────────────────┘ │
│ ┌───────────────────────────────────────────────────────────────────┐ │
│ │ Models found in OpenWhispr              [ Link ]  [ Copy 1.1 GB ] │ │
│ └───────────────────────────────────────────────────────────────────┘ │
```
The last group appears only while `models://found_external` reports models not yet installed. "Speaker models" expands on hover tooltip to "pyannote segmentation 3.0 · CAM++ · Silero VAD". During a download the row shows a determinate progress bar, "412 MB of 1.6 GB · 2 min left" and `✕`; updates at most 2 per second.

Storage
```
│ ┌───────────────────────────────────────────────────────────────────┐ │
│ │ Location   ~/Library/Application Support/MeetingsTracker          │ │
│ │                                   [ Change… ]  [ Show in Finder ] │ │
│ │───────────────────────────────────────────────────────────────────│ │
│ │ ▓▓▓▓▓▓▓▓▓▓▓▓▓▓░░░░░░░░░░░░░   31.2 GB used · 494 GB free          │ │
│ │ ■ Snapshots 28.1 GB   ■ Transcripts 0.4 GB   ■ Audio 2.7 GB       │ │
│ └───────────────────────────────────────────────────────────────────┘ │
│ ┌───────────────────────────────────────────────────────────────────┐ │
│ │ Keep audio recordings                                       ( )   │ │
│ └───────────────────────────────────────────────────────────────────┘ │
│ Audio is saved as 16 kHz FLAC, about 60 MB per hour. Transcripts    │
│ and snapshots are kept either way.                                  │
```
StorageBar: 8 px tall, `--r-control`, segments in `--accent`, `--speaker-4`, `--speaker-2`; legend 11 px.

Permissions
```
│ ┌───────────────────────────────────────────────────────────────────┐ │
│ │ 🎤 Microphone         Your voice                      Granted ✓   │ │
│ │───────────────────────────────────────────────────────────────────│ │
│ │ 🖥 Screen Recording   Others' audio and snapshots    Granted ✓   │ │
│ │───────────────────────────────────────────────────────────────────│ │
│ │ ♿ Accessibility      Speaker names        Off  [ Open System Settings ] │
│ └───────────────────────────────────────────────────────────────────┘ │
│ macOS asks once. If you turned one off, open System Settings ›       │
│ Privacy & Security and turn on Meetings Tracker.                     │
│ Screen Recording may need Meetings Tracker to relaunch. [ Relaunch ] │
```
Rows re-poll every 2 s while the pane is visible and on window focus. Status text is "Granted ✓" (green check) or "Off" (never "Denied"). The relaunch footnote and button appear only when `CGPreflightScreenCaptureAccess` disagrees with the TCC state.

Connect to Claude
```
│ Claude can read your meetings through MCP. Nothing leaves this Mac    │
│ until Claude asks for a specific meeting.                             │
│ ┌───────────────────────────────────────────────────────────────────┐ │
│ │ Claude Desktop                                        [ Copy ]    │ │
│ │ {                                                                 │ │
│ │   "mcpServers": { "meetings": {                                   │ │
│ │     "command": "/Applications/Meetings Tracker.app/Contents/MacOS/meetings-mcp" │
│ │   } }                                                             │ │
│ │ }                                                                 │ │
│ │───────────────────────────────────────────────────────────────────│ │
│ │ Claude Code                                           [ Copy ]    │ │
│ │ claude mcp add meetings -- "/Applications/Meetings Tracker.app/Contents/MacOS/meetings-mcp" │
│ └───────────────────────────────────────────────────────────────────┘ │
│ ┌───────────────────────────────────────────────────────────────────┐ │
│ │ Server    meetings-mcp 1.0 · 142 meetings readable     [ Test ]   │ │
│ └───────────────────────────────────────────────────────────────────┘ │
│ Try asking Claude: “What did Priya say about the migration date      │
│ in Friday's sync?”                                                   │
```
Code blocks: SF Mono 11 px on `--fill-quaternary`, `--r-control`, 12 px padding. "Copy" becomes "Copied ✓" for 1.5 s (crossfade). "Test" spawns `meetings-mcp --check` once and replaces the row text with the result: "meetings-mcp 1.0 · 142 meetings readable ✓" or the error copy from §2.12.

### 2.10 First-run onboarding

560×440, no sidebar, one idea per page, "Continue" bottom-right (default button), page dots bottom-centre (6 px dots, active dot `--accent`, inactive `--fill-primary`). Pages slide horizontally (see §5). The 160 px app icon on the Welcome page is the only hero illustration in the app.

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
│                  · · · · · ·        [ Continue ]   │
└────────────────────────────────────────────────────┘

Page 2  Microphone
┌────────────────────────────────────────────────────┐
│  🎤                                                │
│  Microphone                                        │
│  To transcribe what you say.                       │
│                                                    │
│  ┌──────────────────────────────────────────────┐  │
│  │ Microphone                   [ Allow Access ]│  │  → system prompt; row flips to "Granted ✓"
│  └──────────────────────────────────────────────┘  │
│  Without it your side of the call isn't recorded.  │
│                                                    │
│  Skip for now                 · ● · · · ·  [ Continue ]│
└────────────────────────────────────────────────────┘

Page 3  Screen Recording
   Title "Screen Recording". Body "To hear the other people and capture what they
   share. macOS bundles both under Screen Recording." Row button "Open System
   Settings" (deep link). Footnote "Without it only your microphone is recorded, and
   calls can't be recorded automatically." Row flips to "Granted ✓" when TCC changes;
   if macOS needs a relaunch the row reads "Granted · relaunch needed  [ Relaunch ]".

Page 4  Accessibility
   Title "Accessibility". Body "To read who is speaking from the Teams window.
   Without it, speakers are labelled Speaker 1, 2, … and you can name them later."
   Row button "Open System Settings".

Page 5  Models
   Title "Speech model". Body "Transcription runs on this Mac."
   Group row A (only if found): "Models found in OpenWhispr · 1.1 GB   [ Link ]  [ Copy ]"
   Group row B: "Orukeet v0.1.0 · 670 MB   [ Download ]" with inline progress bar
   "412 MB of 670 MB · 1 min left  ✕" while downloading.
   Continue is disabled until an engine is installed; its tooltip reads
   "Install a speech model to continue".

Page 6  Done
   Title "You're set". Body "Join a Teams call and we'll ask to record it."
   Primary "Open Meetings Tracker". Secondary plain button "Start a 10-second test"
   which records 10 s and shows the transcript in place of the body text, then
   "That's what a transcript looks like." under it.
```

"Continue" is always enabled on permission pages (skipping is allowed; the Permissions pane catches up). "Skip for now" is a plain 11 px button bottom-left on pages 2–4.

### 2.11 Empty and loading states

| Where | Copy and treatment |
|---|---|
| All Meetings, first launch | Detail: centred 96 px `--label-quaternary` transcript glyph, 17 px semibold "No meetings yet", 13 px `--label-secondary` "Join a Teams call and we'll ask to record it. Or start one now.", standard button "Record Now" (disabled with footnote "Screen Recording is off" and a link "Open System Settings" when that permission is off). List: search field and "0 meetings". |
| Today / This Week | "Nothing today" / "Nothing this week" centred in the list, 13 px `--label-secondary`. Detail keeps the last selected meeting. |
| Search, no hits | §2.4. |
| Meeting with no snapshots | Filmstrip collapses to a 32 px row "No screen was shared" 11 px `--label-secondary`; scrubber keeps find ticks; transcript takes the space. If Screen Recording was off during the recording: "Screen Recording was off, so nothing was captured". |
| Meeting with no transcript | Centred 13 px `--label-secondary` "Nothing was said" with "48 min" below. If the cause is known: "No speech was transcribed. The speech model wasn't installed when this was recorded." |
| App launch | Sidebar and list render structurally complete: real section headers, 8 skeleton rows (`--fill-quaternary` blocks at exact row geometry, no shimmer). Real rows replace skeletons in one paint, no fade. Target < 150 ms from window show (SQLite index, not folder scan). |
| Opening a meeting | From local disk, so no indicator under 200 ms. Beyond that: 2 px indeterminate `--accent` bar at the top of the detail column (1.2 s cycle). Never a centred spinner. Transcript renders the first 50 groups immediately; the rest via virtualisation. |
| Thumbnails | `--fill-quaternary` placeholder at exact size until decoded; no fade on decode. |
| Diarization | §2.3. |
| Model download | §2.9 Transcription. |
| Model loading at launch (2–4 s) | "Record Now" disabled with tooltip "Loading speech model…". A detected call still offers Record: audio buffers and transcription catches up once the model is ready; the live row sub-label reads "Starting transcription…" until the first segment. |

### 2.12 Permission and error states

Banner component: 36 px, `--fill-tertiary`, `--r-group` 8 px, 13 px text, one trailing standard button, optional `✕`. Sits under the toolbar and pushes content down (layout spring); never overlays. Only one banner at a time; priority order: Screen Recording › disk › audio tap › microphone › accessibility nudge › diarization.

| Situation | Where | Copy | Action |
|---|---|---|---|
| Screen Recording off, call detected | HUD A′, Record not offered; menu bar orange dot; "Record Now" disabled | "Can't record this call" / "Screen Recording is off, so others' audio and the shared screen can't be captured." | Open System Settings → `x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture` |
| Screen Recording revoked mid-recording | Problem HUD; live row sub-label "Mic only"; banner | "Screen Recording was turned off" / "Recording your microphone only." | Open System Settings. On re-grant streams resume without restarting the meeting; HUD title "Back to full recording" 3 s. |
| Microphone off at record time | Live row sub-label "No microphone"; banner | "Microphone access is off. Your voice won't be transcribed." | Open System Settings → `Privacy_Microphone`. Recording continues with system audio. |
| Accessibility off | No banner during recording. After the first meeting whose speakers are all "Speaker N": one-time banner | "Want names instead of Speaker 1, 2? Allow Accessibility to read them from Teams." | "Allow" (deep link `Privacy_Accessibility`) · "Not now" (remembered). |
| Audio tap failed | Banner; Problem HUD if the main window is not frontmost | "Can't capture Teams audio. Try leaving and rejoining the call. Your microphone is still recording." | "Open Log" (reveals `~/Library/Logs/MeetingsTracker/`). Auto-retry twice, 5 s apart, before showing. |
| Screen frames sidecar died | Live row sub-label "Snapshots paused"; FrameCaption "Snapshots paused" | — | Auto-restart up to 3× in 30 s; after that "Snapshots unavailable for the rest of this meeting". |
| Disk < 2 GB free | Banner; Storage pane group highlighted | "Less than 2 GB free. Snapshots are paused; the transcript continues." | "Open Storage Settings" |
| Disk < 200 MB free | Recording stops cleanly; Saved HUD title "Saved what fit" | — | "Open" |
| Model missing at record time | Sheet-less: banner in detail + HUD body | "Transcription is off: no speech model is installed. Snapshots are still recorded." | "Open Transcription Settings" |
| Diarization failed | Banner, dismissible | "Couldn't separate speakers this time. Names from Teams were kept." | "Try Again" |
| Meeting folder unreadable | Detail: glyph + 13 px "This meeting's files can't be read"; row shows a 16 px `⚠` after the title | — | "Show in Finder" |
| MCP binary missing | Connect to Claude server row | "meetings-mcp wasn't found inside the app bundle." | "Reinstall" (copies from bundle resources) |
| Teams AX adapter broke | Silent fallback to "Speaker N"; one-time post-meeting banner | "Speaker names from Teams aren't available right now." | "Report" (opens a prefilled issue URL) |
| Crash during recording | Next launch: row with a "Recovered" 11 px chip (`--fill-secondary`, `--r-control`) after the title | — | None; transcript is intact up to the last flushed segment (`transcript.jsonl` is flushed per segment). |
| Delete meeting | Native `NSAlert` sheet (the only modal) | "Delete “Weekly sync — Platform”?" / "The transcript and 6 snapshots will be moved to the Trash." | "Delete" (destructive) · "Cancel". Folder moves to `~/.Trash` via `NSWorkspace.recycle`. |
| Quit while recording | Native `NSAlert` sheet | "Stop recording and quit?" / "The recording so far is saved." | "Stop and Quit" · "Cancel" |

---

## 3. Teams call lifecycle

Detection: `mt-capture` polls at 1 Hz for a Teams process whose AX tree exposes a call window (title matching `/\| Microsoft Teams$/` containing a "Leave" control, or a window whose title changes to a meeting name within 3 s of appearing) **and** CoreAudio shows Teams producing output. Both for ≥ 3 s → `call://detected`. Target latency ≤ 3 s after the call connects. If the app launches during a call, detection fires immediately and HUD A's title reads "Teams call in progress".

Setting "When a Teams call starts": **Ask** (default) · Always record · Never.

| # | Phase | Backend event | Menu bar | HUD | Main window (if open) |
|---|---|---|---|---|---|
| 1 | Idle | — | plain glyph | hidden | library |
| 2 | Detected (Ask) | `call://detected` | + accent dot | Variant A slides in; 20 s auto-dismiss, hover pauses | new grey row above Today: "Teams call detected" / "“Q4 planning”" with a standard "Record" button at right; no timer |
| 2′ | Detected (Always record) | `call://detected` → `recording://started` within 500 ms | + red dot + timer | Variant B for 4 s | live row appears directly |
| 2″ | Detected (Never) | `call://detected` | + accent dot | hidden | grey Detected row; menu offers "Record Teams Call" |
| 2‴ | Detected, Screen Recording off | `call://detected` + `permission://changed{screen:false}` | + orange dot | Variant A′, no auto-dismiss | grey row with "Can't record · Screen Recording is off" and "Open System Settings" button |
| 3 | Prompt ignored 20 s or "Not now" | `call://ignored` on Not now | dot stays while the call lasts | slides out | row stays; "Not now" removes the row and suppresses prompts for this call |
| 4 | Record pressed (HUD, row, menu, `⌃⌥⌘R`) | `recording://started{meeting_id, started_at}` | red dot + `00:00` | A → B crossfade, then out after 4 s | row becomes the live row (red dot, timer from `started_at`); if selected, toolbar crossfades to RecordingPill |
| 5 | Recording | `transcript://partial` ≤ 10 Hz, `transcript://segment` on endpoint, `frames://kept`, `speaker://active`, `recording://levels` 20 Hz | timer ticks (client-side from `started_at`) | hidden; nothing appears during a call unless something is wrong | transcript grows; filmstrip appends; title updates once when the first non-"Microsoft Teams" AX title arrives |
| 6 | Problem mid-recording | `problem://raised` | + orange dot | Variant D, no auto-dismiss | sub-label on the live row; banner in detail. Recording continues with remaining streams. |
| 7 | Teams call ends (Leave control gone, or Teams audio silent 10 s) | `recording://grace{ends_at}` | red dot stays | hidden | live row line 2 "Call ended · stopping in 10 s" + "Keep Recording"; pill shows the same |
| 7′ | Rejoin within grace | `recording://grace_cancelled` | — | — | row returns to normal live state; same meeting continues |
| 8 | Grace elapses (or Stop pressed) | `recording://finished{meeting_id, duration_ms}` then `meeting://processing` | grey dot | hidden | row moves into Today with "Processing…" and the 2 px bar; pill crossfades back to toolbar; banner "Separating speakers… this takes about 20 s" |
| 9 | Diarization done (5–30 s) | `meeting://speakers_updated` then `meeting://ready` | plain glyph | Variant C for 8 s unless the window shows this meeting | row meta becomes "48 min · Priya, Daniel, Me"; labels relabel in place |
| 10 | Stop pressed while the call continues | as 8 | as 8 | hidden (no re-prompt) | as 8, plus the grey Detected row reappears so re-recording is one click |
| 11 | New call detected while recording | `call://detected{while_recording:true}` | red dot | Variant E, 20 s | banner "New Teams call started" with "Switch" and "Keep recording" |
| 12 | Call ended and a call with the same window title reappears within 60 s after finish | `recording://resumed{meeting_id}` | red dot | hidden | the processing row becomes the live row again; the meeting continues (segments offset from the original start) |
| 13 | Mac sleeps while recording | — | — | — | on wake: continue if the call surface still exists, else finish at the sleep timestamp |

Manual recording: "Record Now" (empty state), `⌃⌥⌘R` from idle, or the menu. Same live state; title "Recording" until renamed; `app: "manual"`. If a Teams call then starts, no prompt: the meeting's `app` becomes `teams` and the row title updates.

What the user sees when busy in Teams and glancing:
1. Menu bar: red dot and `12:41` = recording. Accent dot = a call was noticed and not recorded. Orange dot = something needs them.
2. One click on the menu bar: the status block shows the timer, the last two finalised lines with names, who is speaking, how fresh the latest snapshot is, and whether a stop grace is running. Two seconds, then back to the call.
3. Only when something is wrong does a panel appear (Variant D), once, with one action.

---

## 4. Transcript and snapshot synchronisation

One clock, four views. `playhead_ms` is the single source of truth, held in a store (`useMeetingStore`). The current segment, the active frame, the filmstrip ring, the scrubber playhead and the caption are all pure functions of it. A separate `skim_ms | null` covers hover previews and never commits.

Mapping
- Active frame for time `t` = the frame with the greatest `offset_ms ≤ t`. Before the first frame: no ring; caption "Nothing shared yet". Frames are a step function, never interpolated.
- Current segment for `t` = the segment with `offset_ms ≤ t < offset_ms + duration_ms`; in a gap the previous segment stays current.
- A frame *covers* the interval from its offset to the next frame's offset. Stale caption: if `t − activeFrame.offset_ms > 60 000`, append " · shown since mm:ss".

Who drives the playhead
- **Scrolling the transcript** (the master): the anchor group is the one whose top edge is nearest to 1/3 of the viewport height. `playhead_ms = anchor.offset_ms`, throttled to animation frames. Scroll-driven updates are suppressed for 300 ms after any programmatic scroll so the views do not fight.
- **Clicking a thumbnail**, a screen-change marker, or the scrubber, pressing `⌥←`/`⌥→` (previous/next frame) or `[`/`]` (previous/next screen-change marker): `playhead_ms = frame.offset_ms`. The transcript scrolls so the first group at or after that offset sits at 1/3 viewport (smooth) and the group flashes `--fill-highlight` once (300 ms fade-out). The filmstrip does not re-scroll in response to its own click.
- **Clicking a timestamp**: `playhead_ms = group.offset_ms`, group selected for copy, no scroll.
- **Search hit, `⌘G`, or deep link `meeting://<id>?t=<ms>`**: `playhead_ms = t`, scroll to 1/3, flash, highlight matched words.
- **Dragging the scrubber**: direct, no spring, every pointer frame; the transcript scrolls instantly (`behavior: "instant"`) and frames step as ticks are crossed. Spring only on release (snap to the nearest 100 ms).
- **Hovering the scrubber or a thumbnail**: sets `skim_ms`; the FrameCaption shows the skimmed frame's title in `--label-tertiary` and a 1 px `--label-tertiary` ghost line appears on the scrubber. Mouse-leave reverts instantly, no animation.

Filmstrip follows the playhead
- The ring moves to the active thumb. If the active thumb is fully visible, the strip does not scroll. Otherwise it scrolls by the **minimum distance** to make it fully visible, never centring (centring jitters on every paragraph). Smooth scroll when the distance ≤ 4 thumbs (≈ 416 px); instant otherwise.
- The ring springs between thumbs ≤ 4 apart; farther than that it disappears and reappears on the new thumb with a 150 ms fade (a ring flying across the strip is noise).

Live
- While following, the anchor is the last finalised group, so the ring sits on the newest frame. When following stops, the ring returns to the frame covering the reading position; the newest frame sits at the right end with its "new" dot (§2.2).
- Relabelling by diarization changes `speaker` text in place; groups never split or merge until the meeting is next opened.

Export fidelity
- `transcript.md` holds `![08:44](frames/000123.jpg)` at the same positions as the inline markers; "Copy for Claude" emits the same text.

Performance budget
- Transcript via `@tanstack/react-virtual`, one row per group, `estimateSize` from character count, measured after mount. Only the last group re-renders on `transcript://partial`.
- 2000-segment meeting opens in < 150 ms; ring + anchor sync holds 60 fps on a 90-minute meeting (first prototype to build).
- Filmstrip: `content-visibility: auto`; `<img loading="lazy" decoding="async">` on backend-generated 192×120 thumbnails (`thumb_path`). Full frames are decoded for the lightbox only.

---

## 5. Motion

Principle: springs for things that move position or size, short fades for things that appear in place, nothing for things that change text. Exits are always quieter and faster than entrances. Nothing animates while the pointer is dragging.

```ts
// src/motion.ts
export const spring = {
  ui:     { type: "spring", stiffness: 400, damping: 30, mass: 1 },   // ≈ 300 ms settle
  layout: { type: "spring", stiffness: 170, damping: 26, mass: 1 },   // ≈ 550 ms settle
} as const;
export const fade     = { duration: 0.15, ease: [0.25, 0.1, 0.25, 1] } as const;
export const fadeSlow = { duration: 0.20, ease: [0.25, 0.1, 0.25, 1] } as const;
export const hover    = "background-color 80ms linear";              // CSS, not framer
```

| Element | Animates | Transition | Notes |
|---|---|---|---|
| HUD panel in | `y: -20 → 0`, `opacity: 0 → 1` | `spring.ui` + `fade` | Window is shown at its final frame; the content `motion.div` animates. |
| HUD panel out | `y: 0 → -12`, `opacity → 0` | `fade` | No spring on exit. |
| HUD variant change (A → B, D → "Back to full recording") | content crossfade | `AnimatePresence mode="wait"` with `fade` | Panel size constant. |
| Sidebar / list selection | none | — | Fill appears on the new row. |
| List row insert (detected, live, recovered, new meeting) | `height: 0 → 64`, `opacity 0 → 1` | `spring.layout` height, `fade` opacity | Rows below move via `layout`. Never on initial render (`initial={false}` on the list). |
| List row remove (delete, Not now) | `height → 0`, `opacity → 0` | `spring.layout` + `fade` | |
| Detected row → live row | content crossfade (dot colour snaps, timer appears) | `fade` | Row does not move. |
| Detail switch (meeting A → B) | `opacity 0 → 1` | `fade` | No slide. Scroll position restored before paint (`useLayoutEffect`). |
| Toolbar ↔ RecordingPill | crossfade | `AnimatePresence mode="wait"`, `fade` | No height/radius morph. |
| Banner in / out | height via `layout`, opacity | `spring.layout` + `fade` | Content below moves with it. |
| Filmstrip ring (≤ 4 thumbs) | `layoutId="frame-ring"` | `spring.ui` | |
| Filmstrip ring (> 4 thumbs) | fade out / fade in on new thumb | `fade` | Disable `layoutId` for this move (`key` change). |
| Filmstrip scroll | native `scrollTo` | `behavior: "smooth"` ≤ 4 thumbs, else `"instant"` | Browser honours reduced motion. |
| Thumbnail append (live) | `scale 0.92 → 1`, `opacity` | `spring.ui` + `fade` | |
| Transcript current-group bar | `layoutId="current-bar"` | `spring.ui` | One element that moves, not many that toggle. Instant while dragging the scrubber. |
| Transcript group appear (live) | `opacity 0 → 1` | `fade` | No height animation; text appears at final size. |
| Partial → final text | none | — | Colour snaps. |
| Speaker label relabel / rename | crossfade in place | `fadeSlow` | Same box; no layout change. |
| Seek flash (click, search, `⌘G`) | `background: --fill-highlight → transparent` | 300 ms ease-out | Group does not move. |
| Scrubber playhead | `left` | none during drag/scroll; `spring.ui` on click; snap `spring.ui` on release | |
| Skim ghost | none | — | Appears/disappears instantly. |
| Waveform bars | `scaleY` from RMS | none, 20 fps direct | Data, not decoration. |
| REC dot | none | — | Never pulses, in any surface. |
| Timer digits | none | — | `font-variant-numeric: tabular-nums`. |
| Caret | opacity 1 ↔ 0 | 530 ms step, infinite | It is a caret. |
| `↓ Latest` / "Recording · Show" capsule | `opacity`, `y: 8 → 0` | `spring.ui` + `fade`; exit `fade` | |
| Popovers (rename, frame preview) | `scale 0.96 → 1` from anchor, opacity | `spring.ui` + `fade`; exit `fade` | `transformOrigin` at the anchor. Frame preview uses `fade` only (120 ms). |
| Lightbox | backdrop and image `opacity` | `fade` | Frame step inside: crossfade `fade`, no slide. |
| Settings pane switch | `opacity` | `fade` | |
| Onboarding page | outgoing `x: 0 → -40`, incoming `x: 40 → 0`, opacity | `spring.layout` + `fade` | Back reverses direction. Active page dot width `6 → 16` with `spring.ui`. |
| Onboarding permission granted | button → "Granted ✓" | `fade` crossfade; check `stroke-dashoffset` 320 ms ease-out | Strokes do not overshoot. |
| Column resize | none during drag | — | Widths apply directly; `layout` spring only on double-click reset. |
| Search results appear | `opacity` | `fade` | Rows replaced, not animated out. |
| "Copied ✓" | crossfade | `fade` | Reverts after 1.5 s with `fade`. |
| Hover | background colour | 80 ms linear (CSS) | Never a spring. |
| Button press | `scale 1 → 0.97` | `spring.ui` on down and release | Standard and default buttons only. |
| Indeterminate 2 px bar | translateX loop | 1.2 s linear | CSS keyframes. |

Never animates: text content, timer, counts, section headers, scrollbars, menu bar glyph, anything on initial render (no staggered entrances), anything while the pointer is down on a drag surface, colour-scheme switches (instant, as macOS).

Reduced motion: `MotionConfig reducedMotion="user"` plus `data-reduce-motion="true"` on `<html>` mirrored from `NSWorkspace.accessibilityDisplayShouldReduceMotion` (the two must agree; the attribute wins when they differ). Under reduced motion every spring and slide becomes a 150 ms opacity fade, `layoutId` transitions are disabled (elements appear in place), smooth scroll becomes instant, the page-dot width change is instant. The waveform still moves and the caret still blinks (both are data). Hover and press feedback stay.

Reduce Transparency: `data-reduce-transparency="true"` mirrored from `accessibilityDisplayShouldReduceTransparency`. Materials fall back to opaque colours (§7) and the HUD, popovers and pill gain a 0.5 px `--separator` border.

---

## 6. Keyboard shortcuts and menus

Global (`tauri-plugin-global-shortcut`, registered while the app runs; the record chord is rebindable in General):

| Keys | Action |
|---|---|
| `⌃⌥⌘R` | Record now / Stop recording. While HUD A or E is visible: its default button. |
| `⌃⌥⌘M` | Show the main window (focus goes to the search field). |

Main window:

| Keys | Action |
|---|---|
| `⌘F` | Focus search |
| `⌘G` / `⇧⌘G` | Next / previous search hit |
| `Esc` | Clear search · close popover · close lightbox · dismiss banner · cancel title edit |
| `⌘1` `⌘2` `⌘3` | All Meetings · Today · This Week |
| `⌥⌘S` | Toggle sidebar |
| `⌘N` | Record now |
| `⌘.` | Stop recording |
| `⌘⌫` | Delete meeting (native sheet) |
| `⌘E` | Export as Markdown… |
| `⇧⌘C` | Copy for Claude |
| `⇧⌘R` | Reveal in Finder |
| `⌘L` | Edit title |
| `↑` `↓` | Move list selection; detail updates after an 80 ms settle so key repeat does not thrash the transcript |
| `←` `→` (filmstrip focused) | Previous / next frame |
| `⌥←` `⌥→` (anywhere in detail) | Previous / next frame (snapshot step) |
| `[` `]` | Previous / next screen-change marker |
| `⌥↑` `⌥↓` | Previous / next speaker change |
| `Space` (filmstrip focused) | Lightbox |
| `Home` / `End` | Playhead to start / end; `End` resumes following while live |
| `⌘C` (transcript selection) | Copy `[mm:ss] Speaker: text` lines |
| `⌥`-click timestamp | Copy deep link |
| `⌘,` | Settings |
| `⌘W` | Close window (app keeps running) |
| `⌘Q` | Quit (native sheet if recording) |

Focus order: sidebar → search → list → filmstrip → transcript. `Tab` moves between columns, arrows move within. Focus ring: 3 px `--accent` at 50 % outside the control, 2 px offset, only on `:focus-visible`.

Application menu (native, via Tauri `Menu`): **Meetings Tracker** (About, Settings… ⌘,, Quit ⌘Q) · **File** (Record Now ⌘N, Stop Recording ⌘., Export as Markdown… ⌘E, Copy for Claude ⇧⌘C, Reveal in Finder ⇧⌘R, Delete Meeting… ⌘⌫, Close ⌘W) · **Edit** (standard, plus Rename Speakers…, Edit Title ⌘L) · **View** (All Meetings ⌘1, Today ⌘2, This Week ⌘3, Toggle Sidebar ⌥⌘S, Find ⌘F, Find Next ⌘G, Find Previous ⇧⌘G) · **Go** (Previous Frame ⌥←, Next Frame ⌥→, Previous Screen Change [, Next Screen Change ], Latest End) · **Window** · **Help**.

Menu bar item: §2.8. Context menu on a list row (native): Open, Copy Transcript, Copy for Claude, Reveal in Finder, separator, Delete Meeting….

---

## 7. Design tokens

Colours are CSS custom properties with Sonoma values. The Rust side pushes `NSColor.controlAccentColor` (and its `AccentColorText` counterpart) into `--accent` / `--accent-text` at launch and on `NSSystemColorsDidChangeNotification`, together with `data-theme`, `data-reduce-motion` and `data-reduce-transparency` on `<html>`. `-apple-system-*` CSS keywords are **not** relied on (several misbehave in WKWebView).

```css
:root {
  color-scheme: light dark;

  /* Accent: overwritten at runtime from NSColor.controlAccentColor */
  --accent:                 #007AFF;
  --accent-text:            #FFFFFF;
  --accent-red:             #FF3B30;   /* REC dot, destructive */
  --accent-orange:          #FF9500;   /* problems */
  --accent-green:           #34C759;   /* granted, saved */

  /* Labels (NSColor.labelColor family) */
  --label-primary:          rgba(0,0,0,0.85);
  --label-secondary:        rgba(0,0,0,0.50);
  --label-tertiary:         rgba(0,0,0,0.25);
  --label-quaternary:       rgba(0,0,0,0.10);

  /* Fills (NSColor.*Fill) */
  --fill-primary:           rgba(0,0,0,0.10);
  --fill-secondary:         rgba(0,0,0,0.08);
  --fill-tertiary:          rgba(0,0,0,0.05);
  --fill-quaternary:        rgba(0,0,0,0.03);
  --fill-selected:          var(--accent);                 /* key window */
  --fill-selected-inactive: rgba(0,0,0,0.10);              /* non-key window */
  --fill-highlight:         rgba(255,204,0,0.35);          /* find match, seek flash */

  /* Backgrounds */
  --bg-window:              #ECECEC;   /* windowBackgroundColor */
  --bg-content:             #FFFFFF;   /* textBackgroundColor: list + detail */
  --bg-grouped:             #F2F2F7;   /* settings canvas */
  --bg-group-cell:          #FFFFFF;
  --separator:              rgba(0,0,0,0.10);
  --separator-opaque:       #D9D9D9;
  --scrim:                  rgba(0,0,0,0.20);

  /* Materials: painted on top of the transparent webview; NSVisualEffectView
     sits behind the window (Sidebar) and the HUD panel (HudWindow). */
  --material-sidebar:       rgba(236,236,236,0.60);
  --material-popover:       rgba(255,255,255,0.80);
  --material-hud:           rgba(30,30,30,0.72);           /* always dark, white text */
  --material-blur:          blur(30px) saturate(1.8);

  /* Speaker colours: name labels and avatars only, never body text.
     Index = cluster index mod 8; "Me" is always 0. */
  --speaker-0: #0A84FF; --speaker-1: #30B0C7; --speaker-2: #FF9F0A; --speaker-3: #BF5AF2;
  --speaker-4: #34C759; --speaker-5: #FF375F; --speaker-6: #AC8E68; --speaker-7: #5E5CE6;

  /* Type */
  --font-ui:    -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif;
  --font-mono:  "SF Mono", ui-monospace, Menlo, monospace;
  --type-title:          600 17px/22px var(--font-ui);
  --type-headline:       600 15px/20px var(--font-ui);
  --type-body:           400 13px/16px var(--font-ui);
  --type-body-reading:   400 13px/20px var(--font-ui);   /* transcript */
  --type-body-strong:    600 13px/16px var(--font-ui);
  --type-caption:        400 11px/14px var(--font-ui);
  --type-caption-strong: 600 11px/14px var(--font-ui);
  --type-mono:           400 11px/16px var(--font-mono);
  --type-timer:          600 13px/16px var(--font-ui);   /* + tabular-nums */

  /* Spacing (4 px base) */
  --s-1: 4px; --s-2: 8px; --s-3: 12px; --s-4: 16px; --s-5: 20px; --s-6: 24px; --s-8: 32px; --s-10: 40px;

  /* Fixed geometry */
  --h-toolbar: 52px; --h-pill: 32px; --h-banner: 36px; --h-sidebar-row: 28px; --h-list-row: 64px;
  --h-section-header: 24px; --h-form-row: 36px; --h-form-row-desc: 44px; --h-search: 28px;
  --h-filmstrip: 80px; --w-thumb: 96px; --h-thumb: 60px; --h-caption: 14px; --h-scrubber-hit: 24px;
  --gutter-transcript: 72px; --measure-transcript: 68ch;

  /* Radii */
  --r-control: 6px;   /* buttons, fields, selection, thumbnails, chips */
  --r-group:   10px;  /* inset groups, popovers, lightbox image */
  --r-banner:  8px;
  --r-hud:     14px;
  --r-pill:    999px;

  /* Shadows and hairlines (0.5 px on Retina, never 1 px) */
  --hairline:        0 0 0 0.5px var(--separator);
  --shadow-thumb:    0 0 0 0.5px var(--separator);
  --shadow-popover:  0 8px 24px rgba(0,0,0,0.18), 0 0 0 0.5px rgba(0,0,0,0.12);
  --shadow-hud:      0 10px 30px rgba(0,0,0,0.30), inset 0 0 0 0.5px rgba(255,255,255,0.10);
  --shadow-capsule:  0 1px 3px rgba(0,0,0,0.12), 0 0 0 0.5px var(--separator);

  /* Focus */
  --focus-ring: 0 0 0 3px color-mix(in srgb, var(--accent) 50%, transparent);
}

@media (prefers-color-scheme: dark) {
  :root:not([data-theme="light"]) {
    --accent-red:             #FF453A;
    --accent-orange:          #FF9F0A;
    --accent-green:           #30D158;
    --label-primary:          rgba(255,255,255,0.85);
    --label-secondary:        rgba(255,255,255,0.55);
    --label-tertiary:         rgba(255,255,255,0.25);
    --label-quaternary:       rgba(255,255,255,0.10);
    --fill-primary:           rgba(255,255,255,0.10);
    --fill-secondary:         rgba(255,255,255,0.08);
    --fill-tertiary:          rgba(255,255,255,0.05);
    --fill-quaternary:        rgba(255,255,255,0.03);
    --fill-selected-inactive: rgba(255,255,255,0.10);
    --fill-highlight:         rgba(255,214,10,0.30);
    --bg-window:              #1E1E1E;
    --bg-content:             #1E1E1E;
    --bg-grouped:             #1C1C1E;
    --bg-group-cell:          #2C2C2E;
    --separator:              rgba(255,255,255,0.10);
    --separator-opaque:       #3A3A3C;
    --scrim:                  rgba(0,0,0,0.40);
    --material-sidebar:       rgba(40,40,40,0.55);
    --material-popover:       rgba(44,44,46,0.80);
    --shadow-popover:         0 8px 24px rgba(0,0,0,0.50), inset 0 0 0 0.5px rgba(255,255,255,0.10);
    -webkit-font-smoothing: antialiased;   /* AppKit smooths only in dark */
  }
}

:root[data-reduce-transparency="true"] {
  --material-sidebar: var(--bg-window);
  --material-popover: var(--bg-group-cell);
  --material-hud:     #2C2C2E;
  --material-blur:    none;
}
```

Materials implementation: `window-vibrancy` applies `NSVisualEffectMaterial::Sidebar` behind the main window and `HudWindow` behind the HUD panel; the webview background is transparent; the sidebar column paints `--material-sidebar` with `-webkit-backdrop-filter: var(--material-blur)`, the list and detail columns paint `--bg-content`. Popovers and the pill paint their material plus backdrop filter in CSS.

Icons: SF-Symbol-like inline SVG set at 16 / 20 / 32 px using `currentColor`. Names used: `tray.full`, `calendar`, `calendar.badge.clock`, `gearshape`, `sidebar.left`, `magnifyingglass`, `xmark.circle.fill`, `square.and.arrow.up`, `ellipsis.circle`, `record.circle`, `stop.fill`, `doc.on.doc`, `checkmark.circle.fill`, `exclamationmark.triangle.fill`, `rectangle.dashed`, `mic`, `rectangle.inset.filled.and.person.filled`, `accessibility`, `chevron.left`, `chevron.right`, `arrow.down`, `square.and.arrow.down`, `text.alignleft` (app glyph).

---

## 8. Component inventory

Props are TypeScript sketches; types referenced come from §10. Every interactive component accepts `className`, is keyboard-operable, and exposes `aria-label` where its visible text is not self-describing.

Layout
```ts
AppWindow: { children }                                  // titlebar inset, three ResizableColumns, global shortcuts
ResizableColumn: { id: "sidebar"|"list"; width; min; max; collapsed?; onResize(width) }
Sidebar: { selection: SidebarScope; onSelect(scope); onOpenSettings() }
SidebarRow: { icon: IconName; tint: string; label: string; selected; onSelect() }
ListColumn: { scope: SidebarScope; query: string; onQuery(q); searchScope: "selection"|"all"; onSearchScope(s);
              rows: ListRow[]; selectedId?: string; onSelect(id); status: { count: number; bytes: number } }
SearchField: { value; onChange; onClear; placeholder: "Search"; autoFocusRef }
ScopeSegmentedControl: { value: "selection"|"all"; onChange }
ListSectionHeader: { label: string }                      // sticky
MeetingRow: { meeting: MeetingSummary; selected; recovered?: boolean; unreadable?: boolean }
LiveMeetingRow: { state: RecordingState; selected; onKeepRecording() }     // timer derived from started_at
DetectedMeetingRow: { call: DetectedCall; canRecord: boolean; onRecord(); onOpenSettings() }
ProcessingMeetingRow: { meeting: MeetingSummary; stage: ProcessingStage }
SearchResultGroup: { group: SearchGroup; expanded; onToggle(); onPick(hit) }
ListStatusBar: { count: number; bytes: number }
DetailColumn: { meetingId?: string }                      // owns useMeetingStore for the open meeting
DetailToolbar: { meeting: MeetingDetail; onRename(title); onExport(kind); onMore(action); findStatus?: { index; total; onNext(); onPrev() } }
TitleField: { value; fallback: string; editing; onCommit(v); onCancel() }
ParticipantChips: { speakers: Speaker[]; onPick(speaker, anchorEl) }
RecordingPill: { startedAt: string; levels: Levels; grace?: { endsAt: string }; onStop(); onKeepRecording() }
Waveform: { levels: Levels; bars?: 24 }                   // scaleY per bar, no transition
Banner: { text: string; action?: { label: string; onClick() }; dismissible?: boolean; onDismiss?() }
```

Filmstrip and sync
```ts
Filmstrip: { frames: Frame[]; activeIndex: number|null; newSince?: Set<number>;
             onPick(index); onOpenLightbox(index); onSkim(index|null) }
FrameThumb: { frame: Frame; active; isNew; onClick(); onDoubleClick() }
FrameCaption: { frame: Frame|null; playheadMs: number; skimFrame?: Frame|null; snapshotsPaused?: boolean }
Scrubber: { durationMs; playheadMs; frames: Frame[]; findHits?: number[]; onSeek(ms, { dragging: boolean }); onSkim(ms|null) }
```

Transcript
```ts
Transcript: { groups: SegmentGroup[]; partial?: Partial; playheadMs; follow: boolean; onFollowChange(b);
              onAnchorChange(ms); findMatches?: Match[]; onSpeakerClick(speaker, anchorEl) }   // virtualised
SegmentGroup: { group; current: boolean; flash: boolean; matches?: Match[]; onTimestampClick(e); onCopy() }
SpeakerLabel: { name: string; colourIndex: number; unnamed: boolean; onClick(anchorEl) }     // crossfades on name change
Timestamp: { ms: number; onClick(e) }                     // ⌥-click copies deep link
PartialText: { text: string; colourIndex: number }        // tertiary + Caret
Caret: { colourIndex: number }
ScreenChangeMarker: { frame: Frame; onClick(); onHover(anchorEl|null) }
LatestButton: { visible: boolean; onClick() }             // also used for "Recording · 12:41 · Show" via `label`
Lightbox: { frames: Frame[]; index: number; segmentText?: string; onStep(delta); onClose(); onSave() }
```

Overlays
```ts
HudPanel: { variant: "detected"|"blocked"|"recording"|"saved"|"problem"|"newCall"; call?: DetectedCall;
            meeting?: MeetingSummary; problem?: Problem; onPrimary(); onSecondary?(); onClose() }   // in the `hud` window
Popover: { anchorEl: HTMLElement; open; onClose(); width?: number; children }   // arrow-less, scale 0.96→1
SpeakerRenamePopover: { meetingId; speaker: Speaker; groupId?: string; suggestions: Suggestion[];
                        segmentCount; speechMs; onCommit({ name, applyToAll }); onCancel() }
FramePreviewPopover: { frame: Frame; anchorEl }
```

Settings and onboarding
```ts
SettingsWindow: { pane: SettingsPane; onPane(p) }
SettingsSidebar: { pane; onPane }
GroupedForm: { caption?: string; footnote?: string; children }
FormRow: { label: string; description?: string; control: ReactNode }
Toggle: { checked; onChange; disabled? }
PopUpButton<T>: { value: T; options: { value: T; label: string }[]; onChange }
SegmentedControl<T>: { value: T; options: { value: T; label: string }[]; onChange }
Slider: { value: number; min; max; step; minLabel?: string; maxLabel?: string; onChange }
Checkbox: { checked; onChange; label: string }
PushButton: { kind: "default"|"standard"|"plain"|"destructive"; disabled?; onClick; children }
ProgressBar: { kind: "determinate"|"indeterminate"; value?: number; label?: string; onCancel?() }
StorageBar: { segments: { label: string; bytes: number; colour: string }[]; freeBytes: number }
CodeBlock: { code: string; onCopy() }                     // includes CopyButton with "Copied ✓"
PermissionRow: { kind: PermissionKind; label: string; consequence: string; granted: boolean; needsRelaunch?: boolean; onOpenSettings(); onRelaunch?() }
ModelRow: { model: ModelInfo; selected?; onSelect?(); onDownload?(); onCancel?() }
OnboardingWindow: { page: number; onNext(); onBack(); onSkip() }
OnboardingPage: { title: string; body: string; children }
PageDots: { count: number; index: number }
```

Primitives
```ts
Icon: { name: IconName; size: 16|20|32 }
Avatar: { name: string; colourIndex: number; size: 20|32 }
IconTile: { name: IconName; tint: string }                // System Settings coloured square
Chip: { children }                                        // "Recovered"
Kbd: { keys: string }
Hairline: { vertical?: boolean }
Material: { kind: "sidebar"|"popover"|"hud"; children }   // background + backdrop-filter + reduce-transparency border
MotionProvider: { children }                              // MotionConfig reducedMotion="user", reads data-reduce-motion
```

Stores and hooks
```ts
useLibraryStore()     // rows, selection, scope, query, search results, status
useMeetingStore()     // open meeting, groups, frames, playheadMs, skimMs, follow, findMatches
useRecordingStore()   // RecordingState machine: idle | detected | recording | grace | processing | problem
useSystemAppearance() // accent, theme, reduceMotion, reduceTransparency
useBackendEvent(name, handler)   // typed listen() wrapper for §10 events
```

Native (no web component): TrayIcon + Menu, application menu, context menus, Delete and Quit `NSAlert` sheets, file pickers.

---

## 9. Accessibility

- Every colour pairing meets WCAG AA at its size: `--label-secondary` on `--bg-content` is used at 11 px only for meta, never for the sole carrier of meaning; state is always also conveyed by text (sub-labels "Mic only", "Granted ✓", "Off").
- Speaker colour is never the only identifier: the name is always present as text. Body text never carries colour.
- All custom controls carry native roles: list = `role="listbox"` with `aria-activedescendant`; rows `role="option"`; segmented control `role="radiogroup"`; toggles `role="switch"` with `aria-checked`; filmstrip `role="listbox"` with `aria-label="Snapshots"` and thumbs `aria-label="Snapshot at 08:44, Q3 roadmap.pptx — slide 4"`; scrubber `role="slider"` with `aria-valuetext="12 minutes 41 seconds"`; the transcript region `aria-live="polite"` only while following live, otherwise `aria-live="off"`; status changes (recording started/stopped, meeting saved) announced through a visually hidden `role="status"` node.
- Recording state is announced exactly once per change; the timer is not announced.
- Full keyboard operation per §6; focus is never trapped; popovers return focus to their anchor on close; the lightbox traps focus while open and restores it.
- Focus ring only on `:focus-visible`; 3 px accent at 50 %, 2 px offset.
- Reduced motion and Reduce Transparency per §5 and §7, mirrored from `NSWorkspace` so native panels and the webview agree.
- Increase Contrast (`accessibilityDisplayShouldIncreaseContrast`): `data-increase-contrast="true"` raises `--separator` to 0.25 alpha and `--label-secondary` to 0.65.
- Text respects the system's Dynamic Type? No (macOS has none), but the UI tolerates `⌘+` webview zoom to 150 % without clipping; fixed heights use `min-height`.
- Hit targets ≥ 24×24 px (scrubber hit zone 24 px, caret-size controls padded).
- VoiceOver on the HUD: the panel is non-activating, so it is also exposed through the menu bar status block, which VoiceOver reaches normally.
- Tooltips on every icon-only button (`title` + `aria-label`): "Toggle Sidebar", "Export", "More", "Stop Recording", "Copy".
- `lang="en"` on `<html>`; dates and times use `Intl.DateTimeFormat` with the system locale, 24 h/12 h follow the system.

---

## 10. Data the UI needs (IPC contract)

Transport: Tauri 2 `invoke` for queries and commands, `listen` for events. All times are ISO 8601 UTC strings or `offset_ms` integers relative to `started_at`. All ids are strings. Payloads are JSON; field names are `snake_case` as the Rust side emits them.

### 10.1 Shared types

```ts
type SidebarScope = "all" | "today" | "week";
type PermissionKind = "microphone" | "screen" | "accessibility";
type ProcessingStage = "finalising" | "diarizing" | "indexing";

interface MeetingSummary {
  id: string; title: string | null; app: "teams" | "manual";
  started_at: string; ended_at: string | null; duration_ms: number;
  participants: string[];                 // display order, "Me" last
  frame_count: number; recovered: boolean; unreadable: boolean;
  processing: ProcessingStage | null;
}
interface Speaker { key: string; name: string | null; colour_index: number; source: "ax" | "diarization" | "user" | "mic"; segment_count: number; speech_ms: number }
interface MeetingDetail extends MeetingSummary { speakers: Speaker[]; folder_path: string; has_audio: boolean }
interface Segment { id: string; offset_ms: number; duration_ms: number; source: "mic" | "system"; speaker_key: string; text: string; final: true }
interface Partial { source: "mic" | "system"; speaker_key: string; text: string }
interface Frame { index: number; offset_ms: number; path: string; thumb_path: string; window_title: string | null; width: number; height: number }
interface DetectedCall { call_id: string; app: "teams"; title: string | null; participant_count: number | null; detected_at: string; in_progress_at_launch: boolean }
interface Levels { mic: number; system: number; bars: number[] }     // 0..1, bars.length === 24
interface Problem { code: "screen_revoked" | "mic_revoked" | "audio_tap" | "frames_sidecar" | "disk_low" | "disk_full" | "model_missing" | "diarization_failed" | "ax_adapter";
                    title: string; body: string; action: { label: string; command: string } | null; affects: ("system_audio" | "mic" | "snapshots" | "names")[] }
interface Suggestion { name: string; origin: "this_call" | "recent"; meetings: number }
interface SearchHit { meeting_id: string; offset_ms: number; speaker: string; snippet_html: string; kind: "segment" | "title" | "frame" }
interface SearchGroup { meeting: MeetingSummary; hits: SearchHit[]; total: number }
interface Appearance { accent: string; accent_text: string; dark: boolean; reduce_motion: boolean; reduce_transparency: boolean; increase_contrast: boolean }
```

### 10.2 Queries (invoke, request → response)

| Command | Args | Returns | Called |
|---|---|---|---|
| `list_meetings` | `{ scope: SidebarScope }` | `{ rows: MeetingSummary[]; count: number; bytes: number }` | on launch, scope change, and after `meeting://*` events (debounced 200 ms) |
| `get_meeting` | `{ id }` | `MeetingDetail` | on selection |
| `get_transcript` | `{ id, from_ms?, to_ms? }` | `Segment[]` | on selection (whole meeting; backend reads `transcript.jsonl`) |
| `get_frames` | `{ id }` | `Frame[]` | on selection |
| `search` | `{ query, scope: SidebarScope \| "all", limit?: 50 }` | `{ groups: SearchGroup[]; meetings: number; hits: number }` | debounced 120 ms per keystroke |
| `get_recording_state` | — | `{ state: "idle" \| "detected" \| "recording" \| "grace" \| "processing"; call?: DetectedCall; meeting_id?: string; started_at?: string; grace_ends_at?: string; streams: { mic: boolean; system: boolean; snapshots: boolean; names: boolean }; problem?: Problem }` | on window show and before subscribing to events |
| `get_recent_segments` | `{ id, limit: 2 }` | `Segment[]` | menu bar block (Rust-side; listed for completeness) |
| `get_suggestions` | `{ meeting_id }` | `Suggestion[]` | opening SpeakerRenamePopover |
| `get_settings` | — | `Settings` (see 10.4) | Settings window open, launch |
| `get_permissions` | — | `{ microphone: boolean; screen: boolean; accessibility: boolean; screen_needs_relaunch: boolean }` | onboarding and Permissions pane every 2 s while visible; on window focus |
| `get_models` | — | `{ engines: ModelInfo[]; speaker_models_installed: boolean; external: { path: string; bytes: number } \| null; active_engine: string }` | Transcription pane, onboarding page 5 |
| `get_storage` | — | `{ location: string; used_bytes: number; free_bytes: number; snapshots_bytes: number; transcripts_bytes: number; audio_bytes: number }` | Storage pane open |
| `get_mcp_config` | — | `{ desktop_json: string; code_command: string; binary_path: string; binary_present: boolean }` | Connect to Claude pane |
| `check_mcp` | — | `{ ok: boolean; version?: string; meetings?: number; error?: string }` | "Test" button (spawns `meetings-mcp --check` once) |
| `get_appearance` | — | `Appearance` | launch |
| `get_ui_state` | — | `{ sidebar_collapsed: boolean; sidebar_width: number; list_width: number; scope: SidebarScope; selected_id: string \| null; scroll: Record<string, number> }` | launch |

### 10.3 Commands (invoke, side effects)

| Command | Args | Effect |
|---|---|---|
| `start_recording` | `{ call_id?: string }` | Starts capture; `recording://started` follows. Rejected with `{ code: "screen_permission" }` when Screen Recording is off. |
| `stop_recording` | — | Finishes now; `recording://finished` follows. |
| `keep_recording` | — | Cancels the stop grace; `recording://grace_cancelled` follows. |
| `ignore_call` | `{ call_id }` | Suppresses prompts for this call; `call://ignored` follows. |
| `switch_recording` | `{ call_id }` | Stops the current recording and starts a new one for `call_id`. |
| `set_title` | `{ id, title: string \| null }` | Writes `meeting.json`; `meeting://updated` follows. |
| `rename_speaker` | `{ id, speaker_key, name, segment_id?: string }` | Renames the cluster (or one segment); merges when the name exists; `meeting://speakers_updated` follows. |
| `rerun_diarization` | `{ id }` | `meeting://processing` then `meeting://speakers_updated`, `meeting://ready`. |
| `delete_meeting` | `{ id }` | Shows the native NSAlert sheet; on confirm moves the folder to `~/.Trash`; `meeting://deleted` follows. Returns `{ deleted: boolean }`. |
| `export_markdown` | `{ id }` | Native save panel; writes `transcript.md` copy with frames folder beside it. |
| `copy_transcript` | `{ id, for_claude: boolean }` | Writes to the clipboard. |
| `copy_text` | `{ text }` | Clipboard (used for `⌘C` lines, deep links, config snippets). |
| `reveal_in_finder` | `{ id }` | |
| `save_frame` | `{ id, index }` | Copies the JPEG to `~/Downloads/<title> — mm-ss.jpg`; returns the path. |
| `set_settings` | `Partial<Settings>` | Persists; `settings://changed` follows. |
| `request_permission` | `{ kind: "microphone" }` | Triggers the system prompt (microphone only). |
| `open_privacy_pane` | `{ kind: PermissionKind }` | Deep-links System Settings. |
| `relaunch` | — | For Screen Recording. |
| `link_external_models` / `copy_external_models` | — | `models://progress` for copy. |
| `download_model` / `cancel_download` | `{ engine }` | `models://progress`. |
| `set_active_engine` | `{ engine }` | |
| `choose_storage_location` | — | Native open panel; returns new path. |
| `set_ui_state` | `Partial<UiState>` | Debounced 500 ms by the frontend. |
| `subscribe_levels` / `unsubscribe_levels` | — | Backend emits `recording://levels` only while subscribed (a pill is mounted). |
| `show_main_window` | `{ meeting_id?: string }` | Used by HUD and menu; frontend of `main` receives `ui://open_meeting`. |
| `hud_action` | `{ variant, action: "primary" \| "secondary" \| "close" }` | Sent from the `hud` window; Rust dispatches (start/ignore/open/settings/keep/switch). |
| `start_test_recording` | — | Onboarding: 10 s capture; emits normal transcript events with `meeting_id: "test"`, then `test://done`. |
| `report_issue` | `{ code }` | Opens the prefilled issue URL. |
| `open_logs` | — | Reveals `~/Library/Logs/MeetingsTracker/`. |

### 10.4 Settings object

```ts
interface Settings {
  on_call: "ask" | "always" | "never";
  record_shortcut: string;              // "Control+Alt+Super+R"
  show_menu_bar_timer: boolean;         // true
  launch_at_login: boolean;             // true
  snapshots_enabled: boolean;           // true
  snapshot_interval_s: 2 | 5 | 10 | 30; // 5
  snapshot_sensitivity: 1 | 2 | 3 | 4 | 5; // 3
  read_speaker_names: boolean;          // true
  diarize: boolean;                     // true
  engine: "orukeet" | "whisper";        // "orukeet"
  keep_audio: boolean;                  // false
  storage_location: string;
  onboarding_complete: boolean;
  accessibility_nudge_dismissed: boolean;
  on_call_zoom: "ask" | "always" | "never"; // "ask"
  on_call_meet: "ask" | "always" | "never"; // "ask"
  on_call_slack: "ask" | "always" | "never"; // "ask"
  min_call_seconds: number; // 15; 0..600, 0 keeps every call
  calendar_meetings_only: boolean; // false
}
```

### 10.5 Events (listen; payload; frequency)

| Event | Payload | Frequency / when |
|---|---|---|
| `call://detected` | `DetectedCall & { while_recording: boolean; can_record: boolean; blocked_reason?: "screen_permission" }` | once per call |
| `call://ignored` | `{ call_id }` | on Not now |
| `call://ended` | `{ call_id }` | once |
| `recording://started` | `{ meeting_id; started_at; app; call_id?; streams: { mic; system; snapshots; names } }` | once |
| `recording://levels` | `Levels` | 20 Hz while subscribed |
| `recording://grace` | `{ meeting_id; ends_at }` | once when the call ends |
| `recording://grace_cancelled` | `{ meeting_id }` | on rejoin or Keep Recording |
| `recording://resumed` | `{ meeting_id }` | rejoin within 60 s after finish |
| `recording://finished` | `{ meeting_id; ended_at; duration_ms }` | once |
| `transcript://partial` | `{ meeting_id } & Partial` | ≤ 10 Hz; empty `text` clears the partial |
| `transcript://segment` | `{ meeting_id } & Segment` | on each endpoint (typically every 3–10 s per source) |
| `frames://kept` | `{ meeting_id } & Frame` | on each deduplicated frame (0–12 per minute) |
| `speaker://active` | `{ meeting_id; name: string \| null; available: boolean }` | on change, ≤ 1 Hz |
| `meeting://processing` | `{ meeting_id; stage: ProcessingStage; progress: number \| null }` | on stage change; progress ≤ 2 Hz |
| `meeting://speakers_updated` | `{ meeting_id; speakers: Speaker[]; relabels: { segment_id: string; speaker_key: string }[] }` | after diarization / rename |
| `meeting://ready` | `{ meeting_id } & MeetingSummary` | once |
| `meeting://updated` | `MeetingSummary` | title / participants change |
| `meeting://deleted` | `{ meeting_id }` | once |
| `meeting://recovered` | `MeetingSummary` | at launch after a crash |
| `problem://raised` | `Problem & { meeting_id?: string }` | once per problem |
| `problem://cleared` | `{ code }` | when fixed (e.g. permission re-granted) |
| `permission://changed` | `{ kind: PermissionKind; granted: boolean; needs_relaunch: boolean }` | on change (polled 2 s in Rust) |
| `settings://changed` | `Settings` | after any write |
| `models://progress` | `{ engine; bytes: number; total: number; eta_s: number \| null; done: boolean; error?: string }` | ≤ 2 Hz |
| `models://found_external` | `{ path; bytes }` | at launch if present |
| `storage://changed` | storage object from `get_storage` | after each meeting finishes; on disk-low threshold cross |
| `system://appearance` | `Appearance` | on accent, theme, or accessibility change |
| `ui://open_meeting` | `{ meeting_id; offset_ms?: number }` | from HUD, menu bar, deep link |
| `ui://focus_search` | — | `⌃⌥⌘M` |
| `hud://show` | `{ variant; call?; meeting?; problem?; auto_dismiss_ms: number \| null }` | to the `hud` window |
| `hud://hide` | — | to the `hud` window |
| `test://done` | `{ segments: Segment[] }` | onboarding test recording |

Timer: the frontend derives `elapsed = now − started_at` on a 1 s interval; no tick event. Menu bar text is set from Rust on its own 1 s timer.

Frontend guarantees: it subscribes to all events before calling `get_recording_state`, then reconciles (events that arrived in between are idempotent by `meeting_id` / `segment.id` / `frame.index`). `transcript://segment` for an unknown `meeting_id` is ignored unless that meeting is the live one. Scroll position is saved to `ui_state.scroll[meeting_id]` as `playhead_ms` on selection change and window hide.

---

## 11. Build order

1. Tokens, `motion.ts`, primitives, `Material`, `MotionProvider`; light/dark/reduce-* switching from `system://appearance`.
2. Library: sidebar, list with sections and skeletons, selection, status bar; `list_meetings`.
3. Detail: toolbar, transcript (virtualised) and filmstrip with the `playhead_ms` store; prove ring + anchor sync at 60 fps on a 90-minute fixture.
4. Scrubber, screen-change markers, `⌥←`/`⌥→`, `[`/`]`, lightbox.
5. Search with scope, hit navigation, scrubber ticks.
6. Recording: live row, RecordingPill, partials, auto-follow, `↓ Latest`, grace, processing, relabel-in-place.
7. HUD window (five variants) and menu bar status block; verify the panel never takes focus from Teams.
8. Speaker rename popover, title editing, export/copy actions, delete sheet.
9. Settings (five panes) and onboarding (six pages), permission polling, model install.
10. Error and problem matrix end to end with injected backend faults.
