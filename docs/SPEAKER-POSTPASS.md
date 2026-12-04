# Speaker post-pass (2026-12-04)

What happens to speaker labels after a meeting, once voice clusters and Teams names exist. The code is
`crates/mt-transcribe/src/postpass.rs` (pure functions over transcript lines and the speaker table) and the
cluster-naming rule in `merge.rs`; `apps/desktop/src-tauri/src/recording/processing.rs` calls them. The clustering
threshold itself is not touched here.

## Order of operations

1. **Interface labels stop being people.** `mt_core::store::speakers::is_non_person_name` recognises
   "Shared content view", "Sharing Indicator", "Content shared by …", "…'s screen" and similar. Live, the resolver
   treats such an active-speaker report as "nobody" and the roster ignores it. After the meeting,
   `strip_non_person_speakers` removes such records from meetings recorded earlier; their lines become ordinary
   unnamed speech.
2. **Clusters are applied** (`merge_clusters`). A cluster takes a Teams name when that name covers 60 % of the
   cluster (as before) **or** holds 70 % of the cluster's *named* speech with at least 3 s of evidence
   (`cluster_is_named`). The second rule names a cluster when Teams showed names for only part of the call. Several
   clusters can take one name, which is how an over-split voice becomes one person.
3. **Sole named speaker** (unchanged): one name in the whole call takes all remote speech.
4. **Islands** (`smooth_islands`): an unnamed line of at most 2.5 s between two lines of the same speaker, with at
   most 2 s of silence on each side, joins that speaker.
5. **Tiny speakers** (`absorb_tiny_speakers`): an unnamed speaker with less than 1.5 % of the remote speech
   (never less than 5 s, never more than 20 s, never a quarter of the call) is folded into the nearest neighbouring
   speaker, line by line.
6. **Roster cap** (`cap_to_roster`): when at least two people are on the Teams roster and at least half of the
   remote speech carries a real name, the number of remote speakers is limited to the roster size by folding the
   smallest unnamed speakers.
7. Unused records are pruned and display names refreshed. What was changed is written to `meeting.json.notes` as
   one line starting `speaker cleanup:`.

Only unnamed speakers ("Speaker N") are ever folded. Names from Teams, names typed by the user and "Me" are never
rewritten.

## Known costs

- A real person who said one short sentence and was never shown speaking by Teams is merged into a neighbour.
- The roster is "people Teams showed", so when names cover most of the call a participant Teams never showed is
  merged into the named people. Below 50 % name coverage nothing is capped.
- The user's own roster entry cannot be told apart, so the cap can be one too generous.
- None of this was run on a real recording: the rules are tested on synthetic transcripts only.

## Checking on a real meeting

```
MT_REAL_MEETING="<path to one meeting folder>" \
  cargo test -p mt-transcribe --lib postpass_dry_run -- --ignored --nocapture
```

Reads only. Prints remote speakers with seconds of speech before and after, and the report.
