# Meeting groups

Groups are the user's own kinds of conversation: 1:1s, Standups, Client calls. A meeting is in at most one group.

## What the user sees

- **Sidebar, "Groups" section** under Library. Each row shows the group's icon, name and meeting count. Click to list
  that group's meetings (all dates). `+` creates a group; double-click or Return edits; right-click offers Edit,
  Move Up / Move Down, Apply Rules to All Meetings and Delete. With no groups there is an "Add suggested groups" link
  (1:1s, Standups, Client calls, Interviews, each with rules).
- **Group editor** (popover): name, colour, icon, and optional rules that file meetings automatically.
- **Meeting rows** show their group (coloured dot and name) unless the list is already that group. Right-click a
  meeting to move it to a group or to "No Group".
- **Search** "This selection" respects the selected group.

## Rules

A group can have conditions, matched "any" or "all":

| Condition | Matches when |
| --- | --- |
| Title contains | the title contains the text (case and spacing ignored) |
| Person in meeting | a participant or Teams roster name contains the text |
| Number of people | the head count, the user included, is in the range (a 1:1 is 2 to 2); never matches when names were not read |
| Day of the week | the meeting started on one of the days, local time |
| Recorded from | a Teams call, or a manual recording |

Groups are tried in sidebar order and the first match wins. Rules run when a meeting finishes processing, when rules
or the order change, when a group is deleted, and on "Apply Rules to All Meetings". A meeting the user moved by hand
(including to "No Group") is never moved by rules. Deleting a group releases its meetings; they stay in the library.

Not included: calendar-based rules. The app has no calendar integration yet, so there is nothing to match on; the
title rule covers recurring meetings because Teams window titles carry the meeting name.

## Storage

- `<storage root>/groups.json` holds the definitions and is the source of truth; array order is sidebar order.
  `{schema_version: 1, groups: [{id: "g-…", name, colour_index, icon, rules: {match, conditions}, created_at}]}`
- Each `meeting.json` gains `group_id` and `group_source` (`none` | `rule` | `user`). Old files read as ungrouped.
- Index schema version 2: `meetings.group_id`, `meetings.group_source`, index `meetings_group`, and a mirror table
  `groups(id, name, colour_index, icon, position, rules_json)` refreshed at start and on every edit. The migration
  runs in place on first launch. Because the truth is in the folders, a rebuilt index tells the same story.
- A read-only open of an index older than the build is refused, so `meetings-mcp` reads the folders until the app
  has run once after the update.

## App commands and event

`list_groups`, `create_group`, `update_group`, `delete_group`, `reorder_groups`, `set_meeting_group`,
`apply_group_rules`, `add_starter_groups`; `list_meetings` takes an optional `group_id`; `MeetingSummary` gains
`group_id`. Every change emits `groups://changed` with the fresh list.

## MCP

- New tool `list_groups`: groups in order with meeting counts and the rules in words, plus `ungrouped`.
- `list_meetings` takes `group` (a group name, case-insensitive, or `"none"`) and each meeting carries `group`.
  An unknown name is a tool error that lists the valid names.

## Code map

- `crates/mt-core/src/groups.rs`: types, rule matching, `groups.json`.
- `crates/mt-core/src/index/groups.rs`, `index/schema.rs`: schema 2, mirror table, counts.
- `apps/desktop/src-tauri/src/groups.rs`, `commands/groups.rs`: re-filing and commands.
- `apps/desktop/src/screens/Sidebar/`, `src/lib/groups.ts`, `src/state/store.ts`: UI.
- `crates/mt-mcp/src/catalog.rs`, `tools.rs`, `server.rs`: MCP.
