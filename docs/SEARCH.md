# Search

One engine (`mt_core::index::advanced`, `Index::search_query`) serves the list's search field, the ⌘K palette and
the `search_transcripts` MCP tool.

## What you can type

| You type | It finds |
| --- | --- |
| `pricing decision` | Both words, in any form: "decided", "deciding", "prices". Words can be split between the meeting's title or participants and what was said ("priya budget"). |
| `"migration date"` | The exact phrase. |
| `roadmap -draft` | "roadmap" where "draft" does not appear. |
| `venue OR offsite` | Either. |
| `speaker:priya` (or `by:`) | Only what Priya said. Quote names with spaces: `speaker:"Dana Kim"`. |
| `app:teams`, `app:manual` | Meetings recorded from that app. |
| `group:"customer calls"`, `group:none` | Meetings in that group (needs the groups feature; until then it matches nothing and says so). |
| `after:2026-11-01`, `before:…`, `on:2026-11-03` | By meeting date. Also `today`, `yesterday`, `7d`, `2w`, `2026-11`, `nov`. `from:`/`to:` work for dates too. |
| `in:transcript`, `in:slides`, `in:title` | Only spoken text, only shared screens, or only titles and participants. |

Filters alone list meetings (`speaker:priya after:7d`). Anything not understood is searched as plain text.

## ⌘K

⌘K opens a palette that searches every meeting regardless of the sidebar selection. ↑↓ move, ↵ opens the meeting at
that moment with the words highlighted (⌘G then steps through the other hits), Tab completes a filter value
(`speaker:pr` → `speaker:Priya`), esc closes. Empty, it shows the filter syntax and recent meetings.

![results](img/search-palette-results-light.png)

## Ranking

Three keyword searches (speech, snapshots, titles/participants; SQLite FTS5 with bm25) and, when the model is
installed, a search by meaning are fused with reciprocal rank fusion. Meetings are ordered by their best hit, with a
bonus for a title match and a mild preference for recent meetings; at most 8 hits are shown per meeting (the count
shows the rest). The MCP tool can ask for newest-first instead.

## Search by meaning (optional, on-device)

`scripts/fetch-search-model.sh` downloads Model2Vec `potion-base-8M` (about 30 MB, MIT) into
`<support dir>/models/search/`. It is a static embedding model: pure Rust, no GPU, no runtime, and the crate is built
with its network code compiled out. A background thread then splits each meeting into passages (same speaker, up to
~70 words or 60 s) plus one passage per distinct on-screen text, embeds them, and stores the vectors in the index.
Queries are compared by brute force, which is fast at this size (tens of thousands of passages).

Hits found only by meaning are marked "similar meaning" and have no bold words. Without the model everything else
works unchanged.

**Not yet verified:** the model could not be downloaded in the environment this was built in, so the Model2Vec path
is compiled and type-checked but has only been exercised with a stand-in embedder in tests. The similarity cut-offs
(`MIN_SEMANTIC_SIM`, `SEMANTIC_REL_FLOOR` in `advanced.rs`) are first guesses to tune on real meetings.

## Storage

- No change to the versioned schema (`schema.rs` stays at version 1), so this does not collide with other features'
  migrations. The vectors live in two cache tables created on demand (`search_chunks`, `search_embed_state`); they
  can be dropped at any time and are rebuilt.
- On-screen text: the engine searches whatever columns `frames_fts` has, and embeds `frames.ocr_text` if that
  column exists. The OCR feature (PR 13) writes `ocr_text` per frame in `frames/frames.json` but does not index it.
  The remaining step, once it is merged, is a small index migration: add `frames.ocr_text`, have `replace_frames`
  write it, and recreate `frames_fts` over `(window_title, ocr_text)`. A test here already runs the engine against
  that shape. Until then snapshots match on window titles.
- Groups: `group:` reads `meetings.group_id` and a `groups(id, name)` table if present.

## IPC and MCP

`search` takes optional `filters` and `semantic`; `SearchResult.info` returns highlight terms, the filters that
were understood and notes; hits carry `matched` and `frame_file`. `search_facets` feeds autocomplete.
`search_transcripts` (MCP) gains `speaker`, `app`, `group`, `kind`, `sort`, `mode` and accepts the same query
language inline. `meetings-mcp` looks for the model in the app's models folder (`MT_MODELS_DIR` overrides).
