# Snapshots: on-device text and repeat removal

## What happens

1. During a meeting the keyframes helper captures as before (unchanged).
2. After the meeting, inside the indexing stage, `macos-frame-ocr` (Apple Vision, on device, no permission needed)
   reads the text off every snapshot.
3. With **Settings › Recording › Drop repeated snapshots** on (the default), a snapshot is deleted when it shows the
   same thing as the last kept one: same words within OCR jitter and a similar picture for text frames, a similar
   picture for frames with little text. The first snapshot, snapshots from a different source, and manual ones
   always stay. A snapshot that could not be read is never deleted.
4. 45 s after launch, older meetings get their text in the background. Nothing is deleted there.
   **Settings › Storage › Repeated snapshots** checks first (counts and size), then removes on a second click.

## Where the text lives

- `frames/frames.json`: each entry gains `ocr_text` (lines joined with `\n`, reading order) and `ocr_words`.
  `ocr_words` present means "read"; an empty `ocr_text` means "read, no text". Old files load unchanged.
- `frames/ocr/<frame file>.json`: `{version, engine, text, lines:[{text, confidence, x, y, w, h}]}`, boxes
  normalised 0..1 from the top left.
- The SQLite index is **not** changed here. Indexing `ocr_text` for search belongs to the search work; it only has
  to read `ocr_text` from `frames.json`.

## Where it shows up

- App: `G` or the button beside the snapshot caption opens a gallery of all snapshots, filterable by the text on
  screen. In the lightbox, `T` shows the snapshot's text with a copy button.
- MCP: `get_frames` adds `text` (first 300 characters) and `text_words`; `get_frame` appends the full text;
  new `get_screen_text` returns the text of a meeting's snapshots as markdown.

## Checked and not checked

Checked on Linux against the fake helpers: the whole workspace test suite, clippy, rustdoc, the TypeScript build
and the IPC type comparison.

Not checked, because it needs a Mac:

- `native/frame-ocr/macos-frame-ocr.swift` has never been compiled. `scripts/build-native.sh` builds it;
  `apps/desktop/binaries/macos-frame-ocr-aarch64-apple-darwin --selftest` must print `"ok":true`
  (also run by `cargo test -p mt-capture --test native_helpers`).
- The repeat thresholds (`crates/mt-core/src/store/ocr.rs`) are untuned on real Teams frames. To see what they
  would do before anything is deleted, use Storage › Repeated snapshots › Check.
- Capturing only while someone is sharing is still not done; it needs the Teams diagnostics dump from a call where
  someone else shares.
