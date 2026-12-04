# Live feed

The live feed lets a local agent follow a meeting while it is being recorded and put short cards in front of
you in return. It is off until you turn it on in **Settings > Live Feed**.

Everything stays on this Mac: the server listens on `127.0.0.1` only, every request needs a token, and when the
feed is off nothing listens, nothing is written and nothing is buffered. The app itself still makes no model
calls; what an agent does with the transcript is up to the agent.

- [Quick start](#quick-start)
- [Ways to read the feed](#ways-to-read-the-feed)
- [Events](#events)
- [Cursors and reconnecting](#cursors-and-reconnecting)
- [Cards](#cards)
- [From Claude (MCP)](#from-claude-mcp)
- [Security](#security)
- [Building an agent without a meeting](#building-an-agent-without-a-meeting)

## Quick start

1. Open **Settings > Live Feed** and switch on **Share the live transcript with local agents**.
2. Copy the address and token shown there, or let your agent read them from
   `~/Library/Application Support/MeetingsTracker/live/endpoint.json`:

   ```json
   {
     "v": 1,
     "port": 47821,
     "base_url": "http://127.0.0.1:47821",
     "ws_url": "ws://127.0.0.1:47821/v1/ws",
     "sse_url": "http://127.0.0.1:47821/v1/events",
     "jsonl_path": "/Users/you/Library/Application Support/MeetingsTracker/live/feed.jsonl",
     "token": "mt_…",
     "epoch": "e_…",
     "pid": 1234,
     "started_at": "2026-12-03T10:00:00Z"
   }
   ```

   The file exists only while the feed is running and is readable only by you (mode 0600).
3. Start a meeting, then:

   ```sh
   TOKEN=$(jq -r .token ~/Library/Application\ Support/MeetingsTracker/live/endpoint.json)

   # What is happening right now
   curl -s -H "Authorization: Bearer $TOKEN" http://127.0.0.1:47821/v1/status | jq

   # Follow the meeting as it is spoken
   curl -N -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:47821/v1/events?partials=0"

   # Put a card on screen
   curl -s -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
     -d '{"title":"Q3 revenue was $4.2M","kind":"answer","source":"Hermes","ttl_s":45}' \
     http://127.0.0.1:47821/v1/cards
   ```

Working clients are in [`examples/live-feed`](../examples/live-feed): `agent.py` (Python, standard library
only, Server-Sent Events) and `ws-client.mjs` (Node 22, WebSocket).

## Ways to read the feed

All of them carry the same events. Pick whichever suits the agent.

| Transport | Where | Good for |
| --- | --- | --- |
| WebSocket | `GET /v1/ws` | A long-running agent. Push both ways on one socket: events in, cards out. |
| Server-Sent Events | `GET /v1/events` | The simplest push client; `curl -N` or any SSE library. Reconnects resume by themselves. |
| Paged read, optional long-poll | `GET /v1/transcript` | Request and response agents, and tools called by a model. |
| JSONL file | `…/live/feed.jsonl` | Anything that can `tail -F` a file. No token, no socket. |
| Webhook | a URL you set in Settings | Agents that are already an HTTP server. The app POSTs batches to it. |
| MCP | `meetings-mcp` tools | Claude Desktop and Claude Code. See [below](#from-claude-mcp). |

Send the token as `Authorization: Bearer <token>`. Clients that cannot set headers (a browser `EventSource`
or `WebSocket`) may pass `?token=<token>` instead.

### `GET /v1/status`

The live meeting, if any, and where the feed stands.

```json
{
  "server": "meetings-tracker", "version": "0.1.0", "schema": 1,
  "epoch": "e_5c1f0a9be2d4", "enabled": true,
  "cursor": 57, "oldest": 1, "clients": 1, "partials": true, "cards": true,
  "meeting": {
    "id": "2026-12-03-1000-ab12", "title": "Weekly sync", "app": "teams",
    "started_at": "2026-12-03T10:00:00Z", "state": "recording", "segments": 41,
    "speakers": [{"key": "s1", "name": "Priya Raman", "label": "Priya Raman"}]
  }
}
```

`meeting.state` is `recording`, `ending` (the call ended and the stop countdown is running) or `ended`.
`meeting` is `null` until the first recording after the feed was switched on.

### `GET /v1/transcript`

Numbered events after a cursor, oldest first.

| Parameter | Meaning |
| --- | --- |
| `since` | Cursor: return events with a higher `seq`. Default `0` (everything buffered). |
| `since_ms` | Instead of `since`: start at the live meeting's first segment at or after this offset in milliseconds. |
| `limit` | Events per page, 1 to 1000. Default 200. |
| `wait_ms` | When nothing is waiting, hold the request up to this long (at most 55000) for the next event. |
| `types` | Comma-separated event types to keep, for example `segment,speakers`. |
| `format` | `json` (default) or `text`. |

```json
{
  "epoch": "e_5c1f0a9be2d4",
  "cursor": 57, "latest": 57,
  "reset": false, "missed": false, "more": false,
  "events": [ … ]
}
```

Pass the returned `cursor` as the next `since`. A simple agent loop is
`GET /v1/transcript?since=<cursor>&wait_ms=30000&types=segment` forever.

`format=text` returns lines a language model can read as they are, with the cursor in the `X-Cursor`
response header:

```
--- meeting started: Weekly sync ---
[00:12] Priya Raman: Can we ship on Friday?
[00:15] Me: Only if QA signs off.
--- Speaker 2 is Dana Okafor ---
```

### `GET /v1/events` (Server-Sent Events)

Each event is sent with `event:` set to its type, `data:` set to the JSON envelope and, for numbered events,
`id:` set to its `seq`. The first event is always `hello`. A comment line is sent every 15 seconds to keep the
connection open.

Parameters: `since` or `since_ms` to replay first (without either you get only what happens from now on),
`types`, and `partials=0` to leave out partials. On reconnect, send `Last-Event-ID` (an `EventSource` does
this by itself) and the stream continues after that event.

### `GET /v1/ws` (WebSocket)

Same parameters as `/v1/events`. Every server message is one JSON envelope as text; the first is `hello`. The
client may send:

```json
{"type": "card", "ref": 1, "title": "…", "kind": "answer"}
{"type": "dismiss_card", "ref": 2, "id": "card_3"}
{"type": "ping", "ref": 3}
```

and gets `{"type":"ack","ref":1,"card":{…}}`, `{"type":"pong","ref":3}` or
`{"type":"error","ref":1,"message":"…"}`. `ref` is optional and echoed back untouched. The card fields are the
same as for [`POST /v1/cards`](#cards).

### The JSONL file

`<support folder>/live/feed.jsonl` gets one numbered event per line. It starts again at each meeting, so it
always holds the live or most recent meeting, and `tail -F` follows it from one meeting to the next. Partials
are not written. Switch it off in Settings if nothing reads it.

### Webhook

With a webhook address set, the app POSTs numbered events to it in order, in batches of up to 50, gathered for
at most 400 ms:

```json
{"v": 1, "epoch": "e_5c1f0a9be2d4", "events": [ … ]}
```

Each request carries `Authorization: Bearer <token>` and
`X-Meetings-Tracker-Signature: sha256=<hex>`, the HMAC-SHA256 of the raw body keyed with the token. Answer
with any 2xx. A batch that fails is retried three more times over about seven seconds and then dropped; while
the listener stays down, later batches get one attempt each. Partials are never posted.

## Events

Every transport carries the same envelope:

```json
{
  "v": 1,
  "seq": 42,
  "ts": "2026-12-03T10:01:03.412Z",
  "type": "segment",
  "meeting_id": "2026-12-03-1000-ab12",
  "data": { … }
}
```

`seq` is the cursor. Numbered events can be replayed; events with `"seq": null` (`hello`, `partial`,
`speaker_active`) are only seen live. New event types and new fields may be added without changing `v`, so
ignore what you do not know.

| Type | Numbered | `data` |
| --- | --- | --- |
| `hello` | no | `server`, `version`, `status` (as `/v1/status`), `cards` (cards that are up). First message on a stream. |
| `meeting_started` | yes | `id`, `title`, `app`, `started_at`, `state`, `segments`, `speakers`. `resumed: true` when the feed was switched on in the middle of a meeting. |
| `meeting_updated` | yes | Same fields, after the title changed. |
| `meeting_ending` | yes | `ends_at`: the call ended and recording stops then unless it resumes. |
| `meeting_resumed` | yes | The stop was cancelled. |
| `meeting_ended` | yes | `ended_at`, `duration_ms`. Speaker clean-up may still follow. |
| `meeting_ready` | yes | `title`, `duration_ms`, `participants`. The stored transcript is final. |
| `segment` | yes | A finished piece of speech, see below. |
| `partial` | no | `source`, `speaker_key`, `speaker_label`, `is_me`, `text`: the words recognised so far for the line being spoken. Each partial replaces the one before it for the same `source`; the `segment` that follows replaces them all. |
| `speakers` | yes | `speakers` (`key`, `name`, `label`), `renamed` (`key`, `from`, `to`) and `relabels` (`segment_id`, `speaker_key`, `speaker_label`): earlier segments now belong to someone else. |
| `speaker_active` | no | `name`, `available`: who the meeting app shows as talking right now. |
| `snapshot` | yes | `index`, `offset_ms`, `path`, `thumb_path`, `window_title`, `width`, `height`, `text` (recognised text, when available): shared content was captured. `path` is a JPEG on disk. |
| `card` | yes | The card, as posted or replaced. See [Cards](#cards). |
| `card_dismissed` | yes | `id`, `by` (`user`, `agent` or `expired`), `dedupe_key`. |
| `card_action` | yes | `id`, `action_id`, `label`, `dedupe_key`: you pressed a button on a card. |

A `segment`:

```json
{
  "id": "s-000041",
  "offset_ms": 63000,
  "duration_ms": 2400,
  "started_at": "2026-12-03T10:01:03Z",
  "source": "system",
  "speaker_key": "s1",
  "speaker": "Priya Raman",
  "speaker_label": "Priya Raman",
  "speaker_source": "ax",
  "is_me": false,
  "text": "Can we ship on Friday?",
  "truncated": false
}
```

- `source` is `mic` (your microphone) or `system` (everyone else).
- `speaker_key` is stable within a meeting: `me`, `s1`, `s2`, and so on. `speaker` is the person's name when
  the app knows it, otherwise `null`. `speaker_label` is always something to print: the name, `Me`, or
  `Speaker 2`.
- `speaker_source` says how the speaker was decided: `ax` (read from the meeting app), `mic`, `diarization`
  or `user`.
- Names can arrive late. When a key that has already spoken gets a name, a `speakers` event with `renamed`
  comes just before the segment that carries it. After the meeting, speaker clean-up can move segments
  between speakers; that arrives as `speakers` with `relabels`.
- `truncated` marks a line that was cut by a timeout rather than a pause.

## Cursors and reconnecting

- Keep the highest `seq` you have seen and send it back as `since` (or `Last-Event-ID`) when you reconnect.
  You get exactly what you missed, in order.
- The feed buffers the last 20,000 numbered events in memory. If you were away for longer than that, the page
  has `"missed": true` and starts at the oldest event still held.
- Numbering starts again when the app restarts. `epoch` identifies one run of the app; when it changes (in
  `hello`, `/v1/status` or a page), forget your cursor. A page read with a cursor from an earlier run has
  `"reset": true` and starts from the beginning.
- A reader that falls behind on a stream is caught up from the buffer automatically; partials it missed are
  skipped.

## Cards

A card is a short note the agent shows you during the meeting: an answer to a question that was just asked, a
document it found, a reminder. Cards appear in a small panel at the top right of the screen and in the live
meeting view. They never go into the transcript.

`POST /v1/cards` (alias `POST /v1/notify`):

| Field | |
| --- | --- |
| `title` | Required. One line, up to 200 characters. |
| `body` | Optional. Plain text, up to 4000 characters; line breaks are kept. |
| `kind` | `info` (default), `answer`, `alert` or `action`. Sets the card's icon and tint. |
| `url` | Optional `http` or `https` link opened when the card is clicked. |
| `actions` | Up to three buttons: `{"id": "open", "label": "Open doc", "url": "https://…"}`. `url` is optional. |
| `source` | Who is speaking, for example `Hermes`. Shown on the card. |
| `ttl_s` | Seconds until the card goes away by itself, 1 to 3600. Without it the card stays until dismissed. |
| `dedupe_key` | A card with the same key replaces the earlier one in place. Use it to refine an answer. |
| `segment_id` | The transcript segment the card is about. |

The answer is `201` with `{"card": {…}}`; keep `card.id` to dismiss it later with `DELETE /v1/cards/<id>`.
`GET /v1/cards` lists the cards that are up.

What comes back to the agent, as feed events:

- `card_action` when you press a button. The app opens the button's `url`, if it has one; either way the agent
  hears about it and can act (for example, send the email it proposed).
- `card_dismissed` when you close a card, when the agent removes it, or when it expires.

Limits: 30 cards a minute, 64 KB per request, and only `http` and `https` links. Errors are JSON:

```json
{"error": {"code": "invalid", "message": "invalid: title is required"}}
```

with status 400 `invalid`, 401 `unauthorized`, 403 `forbidden`, 404 `not_found`, 413 (body too large),
429 `rate_limited`, or 503 `unavailable`.

### Cards and screen sharing

With **Keep cards out of screen sharing** on (the default), the card panel is marked so that macOS leaves it
out of screen sharing and recordings: you see the card, the people you are presenting to do not. This relies
on macOS honouring the mark. Apps that capture the whole display with the newest capture interface on recent
macOS versions can still include protected windows, so check once in a test call with the app you present
from before relying on it. Cards can be switched off entirely in Settings.

## From Claude (MCP)

`meetings-mcp` gains three tools that talk to the running app:

| Tool | |
| --- | --- |
| `get_live_status` | Whether a meeting is being recorded right now, its title, speakers and the current cursor. |
| `get_live_transcript` | What was said since a cursor (or since `since_ms`), as text or JSON. With `wait_s` it waits for the next speech, so Claude can follow a call by calling it in a loop. |
| `show_card` | Puts a card in front of you. |

They answer with a clear message when the feed is off or the app is not running. The finished meeting is
available through the existing tools (`get_meeting` and the rest) once `meeting_ready` has been sent.

## Security

- The server binds to `127.0.0.1` and refuses requests whose `Host` header is not this machine, so a web page
  cannot reach it by pointing a domain at localhost. It sends no CORS headers.
- Every route except `/healthz` (which only says the app is there) needs the token. **Settings > Live Feed >
  New token** replaces it; the old one stops working at once.
- The token, `endpoint.json` and `feed.jsonl` are readable only by your user account. Any program running as
  you can read them, which is the point (your agents run as you), and the limit of the protection.
- A webhook address can be any `http` or `https` URL. Pointing it at another machine sends the transcript
  there; the app does not stop you.
- Cards are plain text. Links are opened in your browser and must be `http` or `https`.

## Building an agent without a meeting

The simulator runs the same server and plays a scripted meeting through it in a loop:

```sh
cargo run -p mt-live --example simulate            # prints the address and token
python3 examples/live-feed/agent.py                # finds the simulator by itself
```

Options: `--port`, `--token`, `--speed 3`, `--once`, `--webhook <url>`, `--dir <folder>`. Cards the agent
posts are printed by the simulator.
