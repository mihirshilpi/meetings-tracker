# Notifications and the menu bar menu (2026-11-17)

## How the app notifies

One small panel, top right under the menu bar (`hud.html`, a non-activating `NSPanel`). The app posts no
system notifications. That is a decision, not an omission:

- The panels that matter appear during a call ("Record?", "Call ended, keep recording?"). macOS hides system
  notifications while the screen is shared or a Focus is on, which is exactly then.
- Their buttons must be visible at once. System banners hide actions behind hover or Options.
- A system notification needs its own permission prompt, and nothing shows if it is declined.

So the panel stays, drawn to look and behave like a system banner.

## Before and after

| Event | Before | After |
|---|---|---|
| Teams call detected | "Teams call started" / "“Q4 planning” · 3 people" / "Mic, others' audio and snapshots". Record, Not now. 20 s | Title is the call's title. "Teams call started · 3 people". Record, Not Now. 20 s |
| Screen Recording off | "Can't record this call" + Open System Settings. Stays | Same wording. Stays |
| Recording started | "Recording Teams call" / "“Q4 planning”". Stop. 4 s | "Recording" / call title. Stop. 4 s |
| Call ended (grace) | "Teams call ended" / "Finishing the recording in 8 s". Keep Recording | "Call ended" / "Saving in 8 s". Keep Recording |
| Meeting saved | "Meeting saved" / "48 min · 6 snapshots · names". Open. 8 s. Also shown for a 1-second false start | Title is the meeting's title. "Saved · 48 min · 6 snapshots · names". Open. 8 s. Not shown for recordings under 5 s |
| Second call while recording | "New Teams call" / "“Vendor review” started" / "The current recording is 23:41 long". Switch, Keep recording | Title is the new call's title. "Another Teams call started" / "Current recording is 23:41 long". Switch, Keep Recording |
| Problem: mic, others' audio, Screen Recording revoked, disk low or full | Warning panel, stayed until closed | Warning panel, 15 s, then it stays in the menu bar |
| Problem: no snapshots, no speaker names, speaker separation failed, model missing | Warning panel, stayed until closed (2 min 24 s on top of a call on 17 Nov) | No panel. Shown in the menu bar menu and in the meeting |
| Problem cleared | "Back to full recording", 3 s | Same |

Per ordinary auto-recorded call: before, up to 5 panels (recording, one or two problems that stayed, call ended,
saved). After, 3 (recording, call ended, saved), each gone within seconds.

## Look

Before: always dark, white text, 11 px body, a 28 px accent button on every panel. The blurred background was a
native view that appeared at once while the page slid its content in; the slide was cut off at the window edge
and the drop shadow was drawn outside the window, so it never showed. On hide the empty box stayed 200 ms.

After: follows light and dark. 36 px app icon, 13 px semibold title, 12 px secondary line. One 24 px button;
only "Record" and "Switch" are accent-coloured. The window itself fades in and out (AppKit window animation), so
background and content move together. No sound, as before.

## Menu bar menu

Cause of the glitching: while recording, the first rows of the menu (timer, last transcript lines, who is
speaking, snapshot count) change every second, and every change replaced the whole menu with a new one
(`tray.set_menu`). Replacing an open menu loses the highlight, redraws it and can close it.

Now `tray::menu_update` compares the old and new model. Same items in the same order: the text and enabled
state of the existing native items are changed in place. Only a different set of items builds a new menu (call
detected, recording starts or stops, the first two transcript lines arriving, a meeting added to Recent).

The timer next to the menu bar icon now uses fixed-width digits, so the icon and an open menu no longer shift
sideways by a pixel or two as the seconds change.

The icon is only set when the state changes; that was already so.

## Checked how

- Unit tests: `a_ticking_recording_menu_is_patched_not_rebuilt`, `only_problems_that_lose_the_recording_interrupt`,
  `false_starts_are_not_announced`, `auto_dismiss_values`.
- The panel was rendered in a browser from `hud.html?variant=…&theme=light|dark` for every variant and looked at.
- Not seen on the real screen from the build shell (it cannot take screenshots): the native window fade, the
  blur behind the panel, and the open menu during a recording.
