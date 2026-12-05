# Meetings Tracker for Claude (MCP)

`meetings-mcp` gives Claude read-only access to the meetings recorded on this Mac: transcripts with speaker names
and times, and the screen snapshots taken during each call. It ships inside the app
(`Meetings Tracker.app/Contents/MacOS/meetings-mcp`). The app never summarises; Claude reads the verbatim
transcript and does the thinking.

## Connect

**From the app:** Settings > Connect to Claude, then press **Add** next to Claude Desktop or Claude Code.

**From a terminal:**

```sh
meetings-mcp install claude-code       # runs: claude mcp add --transport stdio --scope user meetings -- <this binary>
meetings-mcp install claude-desktop    # builds meetings-tracker.mcpb and opens it; press Install in Claude Desktop
meetings-mcp install print             # settings for any other client
meetings-mcp install claude-code --remove
```

`install claude-code` needs the `claude` command on your PATH (it also looks in `~/.claude/local`, `~/.local/bin`, `~/.npm-global/bin`,
`/opt/homebrew/bin` and `/usr/local/bin`). When it cannot find it, it prints the command to run by hand.

The Claude Desktop extension contains a small launcher that starts the `meetings-mcp` inside the app, so it stays
current when the app updates, and a bundled copy used only when the app has been moved or removed. The extension has
one optional setting, **Meetings folder**; leave it empty to use the folder set in the app.

Then ask Claude things like:

- "What did Priya say about the migration date in Friday's sync?"
- "List the action items from my last meeting, with who owns each."
- "What was on screen when we discussed the Q3 budget?"
- "Prepare me for my 1:1 with Dana: what did we each promise last time?"
- "What did I commit to this week?"
- "Am I recording right now? What has been said so far?"

## Tools

All tools are read-only. Lists come back as pages: `{ items, next_cursor, total }`. Pass `next_cursor` back as
`cursor` to get the next page; it is `null` on the last one. Dates and times without an offset (`2026-12-03`,
`2026-12-03T14:00`) are read in this Mac's time zone; `from` is inclusive and a date-only `to` covers that whole day.
Offsets inside a meeting are milliseconds from its start.

| Tool | What it is for |
| --- | --- |
| `list_meetings` | Find meetings by date range, title text or participant. Newest first. |
| `search_transcripts` | Full-text search over what was said, titles, participants and snapshot window titles. Filter by date, `speaker` or one `meeting_id`; `context_lines` adds the lines around each hit. |
| `get_meeting` | Read one meeting. `format`: `markdown` (default), `json`, or `outline` (a table of contents: one section per minute, or per 5 minutes for long meetings, with who spoke and the first words). `from_ms`/`to_ms` read a part, `speaker` keeps one person's lines, `max_chars` (default 40,000) caps the size and the result gives `next_from_ms` to continue. |
| `get_transcript_context` | The transcript around one moment (60 s before, 120 s after by default), optionally with a small image of what was on screen. The follow-up to a search hit. |
| `get_frames` | List a meeting's screen snapshots. `previews: true` adds small images of up to 12 of them, a contact sheet. |
| `get_frame` | One snapshot as an image. `size: "full"` (default, readable text) or `"preview"` (512 px, about 30 KB). |
| `list_speakers` | The people heard in meetings, with meeting counts and talk time. Use it to resolve a name. |
| `find_mentions` | The lines with commitment, request, deadline, decision, follow-up or question wording, or your own `phrases`. A phrase filter, not a summary: Claude judges which are real action items. Defaults to the last 7 days. |
| `get_recent_activity` | What is recording now, what finished recently, the current time and time zone. |
| `get_status` | Version, storage folder, meeting count, index state. For "why did nothing come back". |

A meeting is reported as recording while it has no end time and its folder was written in the last 10 minutes. Its
transcript so far can be read with `get_meeting` and grows as people speak.

## Resources

| URI | Contents |
| --- | --- |
| `meeting://latest/transcript.md` | The newest meeting's transcript |
| `meeting://today` | Today's meetings (JSON) |
| `meeting://{id}/transcript.md` | One meeting's transcript |
| `meeting://{id}/outline.json` | The outline of `get_meeting` format `outline` |
| `meeting://{id}/frames/{n}.jpg` | Snapshot `n` at full size |
| `meeting://{id}/frames/{n}.preview.jpg` | Snapshot `n` at 512 px |

`resources/list` is paged (100 per page). Clients that listen for changes get `notifications/resources/list_changed`
within about 5 seconds of a meeting starting or finishing.

## Prompts

Shown in Claude's prompt menu (in Claude Code as `/mcp__meetings__<name>`). The `meeting` argument takes an id or
part of a title and completes as you type; without it the newest meeting is used.

| Prompt | Arguments |
| --- | --- |
| `action_items` | `meeting` |
| `follow_up_message` | `meeting`, `audience` |
| `prepare_for_meeting` | `person` (required), `topic` |
| `weekly_review` | `week_of` |
| `decisions_about` | `topic` (required), `since` |

## HTTP

For clients that cannot start a process:

```sh
meetings-mcp --http                 # http://127.0.0.1:8737/mcp
meetings-mcp --http --port 9000
meetings-mcp token                  # print the token (created on first use)
meetings-mcp token --rotate         # replace it; restart --http afterwards
```

Every request must send `Authorization: Bearer <token>`. The server listens on 127.0.0.1 only, serves `/mcp` only,
refuses requests whose `Host` is not this machine, and refuses any request that carries a browser `Origin` unless you
started it with `--allow-origin <origin>` (repeatable). The token lives in
`<app support folder>/mcp/http-token`, readable by you only. It grants reading every transcript, so treat it like a
password. The server speaks MCP Streamable HTTP, both the stateless 2026-07-28 form and the older session form.

```sh
claude mcp add --transport http meetings-http http://127.0.0.1:8737/mcp \
  --header "Authorization: Bearer $(meetings-mcp token)"
```

The app does not start the HTTP server; run it yourself (or from a login item) when you need it.

## Command line

```
meetings-mcp [--root <dir>]                      serve MCP on stdin/stdout
meetings-mcp [--root <dir>] --http [--port <n>] [--allow-origin <o>]
meetings-mcp [--root <dir>] --check              one JSON status line
meetings-mcp token [--rotate]
meetings-mcp install <claude-code|claude-desktop|print> [--remove] [--dry-run] [--no-open] [--output <file>] [--json]
```

The storage folder is `--root`, else `$MT_STORAGE_ROOT`, else the app's Storage setting. Logs go to stderr and to
`meetings-mcp.<date>.log` in the app's logs folder; stdout carries only the protocol.

## Limits

- Read-only. Renaming speakers, editing and deleting stay in the app.
- Search matches words (as prefixes), not meaning. Ask Claude to try other wordings.
- Transcripts are speech recognition: names and numbers can be wrong. Snapshots often hold the exact figure.
- `find_mentions` looks at English phrases and at most the 200 newest meetings in the range.
