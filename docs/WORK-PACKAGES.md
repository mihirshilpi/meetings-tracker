# Meetings Tracker — Work packages

Companion to `BACKEND-SPEC.md` section 8. The shared up-front files (8.0) are in the tree. Every public signature in
section 1 is already in the stub crates with `todo!()` bodies, so each package compiles against the others from day 0.
Each package owns a separate set of files. A change to a file listed under **Frozen** goes through a spec revision
(BACKEND-SPEC "Revisions"), not a drive-by edit.

## 0. Ground rules

- **Branch from the day-0 commit.** Edit only the files your package owns. If you need a signature that is missing or
  wrong, write `// SPEC-GAP:` at the use site and raise it. Do not edit another package's stub.
- **Stub allowances.** Each library root carries `#![allow(dead_code, unused)]` (mt-core also `clippy::ptr_arg`) with
  the comment "Stub phase … Remove this allow with the implementation". The owning package removes it before its final
  PR. The fakes have the same allow at the top of each bin.
- **Signatures may grow but not change.** You can add private items, `pub(crate)` helpers, extra `impl` blocks and new
  test files. You cannot rename, re-type or remove any `pub` item that is in the stubs, because other packages compile
  against it.
- **Linux first.** Every command below must pass on Linux. Nothing outside `apps/desktop/src-tauri/src/macos/**` and
  `mt_capture::mic::CpalMic` may use a macOS API.

### Frozen (shared, day 0, no owner)

| File | Content |
| --- | --- |
| `Cargo.toml` (workspace) and every crate `Cargo.toml` | Appendix A, with the deviations listed in section 9 |
| `crates/mt-core/src/ipc.rs` | Appendix B verbatim (`#[rustfmt::skip]` on its `mod` line in `lib.rs`) |
| `crates/mt-core/src/{ids,consts,error,paths}.rs` | **Signatures only.** WP1 fills the `todo!()` bodies in `ids.rs` and `paths.rs` but must not change the API |
| `crates/mt-capture/src/supervisor/mod.rs` | **Trait, enums and the `Supervisor` API only.** WP2 implements the bodies |
| `crates/mt-transcribe/src/engine.rs` | `Engine`, `StreamHandle`, `EngineEvent`, `SourceStream`, `OpenedStream`, `FinishOutcome` |
| `apps/desktop/src-tauri/src/events.rs` | One `emit_*` per UI-SPEC 10.5 event, the `EventSink` trait, `CollectingSink`, and the `AppHandle` impl. Already implemented |
| `apps/desktop/src-tauri/src/platform_api.rs` | Types shared by `macos/` (WP7) and `platform_stub.rs` (WP5) |

### Commands every package runs

```
cargo build -p mt-fakes                                    # sidecar fakes into target/debug/
MT_SIDECAR_DIR=$PWD/target/debug MT_FAKE_TIME_SCALE=0.05 cargo test -p <crate> --all-targets
cargo clippy -p <crate> --all-targets -- -D warnings
cargo fmt --all -- --check
RUSTDOCFLAGS="-D warnings" cargo doc -p <crate> --no-deps
cargo check --workspace && cargo test --workspace --no-run   # nobody breaks anybody else
```

Baseline at day 0: all of the above are green for every crate, including `cargo test -p app --no-default-features`
and `cargo clippy -p app --no-default-features --all-targets -- -D warnings`.

---

## WP1 — `mt-core` (BACKEND-SPEC 8.1)

**Owns:** `crates/mt-core/**`, except `src/ipc.rs`. API-frozen (bodies are WP1's): `src/ids.rs`, `src/consts.rs`,
`src/error.rs`, `src/paths.rs`. Also owns `crates/mt-core/tests/**`, including `tests/golden/transcript-10min.md`,
`tests/golden/problems.json` and `tests/fixture_builder.rs`, plus `examples/dump-ipc-schema.rs`.

**Implements (stub file → spec section):**

| Stub | Spec |
| --- | --- |
| `src/ids.rs` (`MeetingId::new/parse/started_at_hint`, `shortid`) | 1.1.2 |
| `src/time.rs` | 1.1 module list (`format_mm_ss`, `parse_offset`) |
| `src/paths.rs` (`AppPaths`, `SidecarPaths::discover/resolve/resolve_all`, `ModelPaths`) | 1.1.4, 6.1, 6.4 |
| `src/settings.rs` (`Settings::defaults/load_or_default/save/merge_partial/validate`, `SettingsFile`) | 1.1.5, 5.5 |
| `src/ui_state.rs` | 5.5 |
| `src/problem.rs` (`Problem::for_code`, `ProblemSet`, `ProblemVariant`) | 1.1.15, UI-SPEC 2.12 |
| `src/store/atomic.rs` (`atomic_write*`, `AppendLog`, `read_jsonl_tolerant`, `fsync_dir`, `DiskGuard`) | 1.1.6 |
| `src/store/layout.rs` | 1.1.7 (constants already final) |
| `src/store/meeting_json.rs` | 1.1.8, 5.1 |
| `src/store/speakers.rs` (`SpeakerTable`, `SpeakerStats`) | 1.1.8 |
| `src/store/transcript.rs` | 1.1.9, 5.2 |
| `src/store/markdown.rs` | 1.1.10, 5.4 |
| `src/store/frames.rs` (`FrameIndex`, `process_new_frame`) | 1.1.11, 5.3 |
| `src/store/journal.rs` (`RecordingJournal`, `ProcessingJournal`, `ActivePointer`, `scan_for_recovery`, `repair_wav_header`) | 1.1.12, 5.7, 5.8 |
| `src/store/mod.rs` (`MeetingStore`) | 1.1, 1.5.2 call sites |
| `src/index/{mod,schema,queries}.rs` | 1.1.13, 1.1.14, 5.6 |
| `src/audio.rs` | 1.1.16 |
| `src/export.rs` | 1.5.2 (`export_markdown`, `copy_transcript`) |
| `src/logging.rs` | 1.1.17 |
| `src/fixture_builder.rs` (feature `test-util`): `build_fixture_root(dir) -> Result<MeetingId>` | 8.4 (**day 2**: WP4 needs it) |

**Acceptance:**
- Every unit-test module listed for `mt-core` in BACKEND-SPEC 7.2 exists and passes. These are `ids`, `store::atomic`,
  `store::meeting_json`/`speakers`, `store::transcript`, `store::markdown` (golden), `store::frames`,
  `store::journal`, `index`, `settings` and `problem` (golden).
- The 4 existing `ipc::tests` still pass.
- `cargo run -p mt-core --example dump-ipc-schema` prints the schemars schema of every IPC type. That is the input to
  `scripts/check-ipc-types.mjs`.
- WP6 has reviewed the golden `transcript-10min.md` for readability.

**Commands:** `cargo test -p mt-core --all-targets`, `cargo test -p mt-core --features test-util`,
`cargo clippy -p mt-core --all-targets -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc -p mt-core --no-deps`.

---

## WP2 — `mt-capture` + `mt-fakes` (BACKEND-SPEC 8.2)

**Owns:** `crates/mt-capture/**`, which covers `src/**`, `tests/**`, `tests/fixtures/**` and the `mt-fakes` crate in
`tests/fakes/**`. The API of `src/supervisor/mod.rs` is frozen; its bodies are WP2's.

**Implements:**

| Stub | Spec |
| --- | --- |
| `src/supervisor/{mod,stderr,signals}.rs`: `Supervisor<P>`, `LineSplitter`, `graceful_stop`, `pid_alive` | 1.2.1, 4.7 |
| `src/audio_tap.rs`: `AudioTapProtocol`, `TapEvent`, `AudioTapClient` | 1.2.2 |
| `src/tap_watchdog.rs`: `TapWatchdog` | 1.2.3, 4.5 |
| `src/mic_listener.rs`: `MicListenerProtocol`, `MicOwnership`, `MicListenerShared` | 1.2.4 |
| `src/screen_frames.rs`: `ScreenFramesProtocol`, `ScreenFramesClient` | 1.2.5, argv 6.2 |
| `src/observer.rs`: `MeetingObserverProtocol`, `ObserverClient`, `ObserverSnapshot` | 1.2.6, 2.3, argv 6.2 |
| `src/mic.rs`: `MicSource`, `FakeMic`, `CpalMic` (`cfg(all(target_os="macos", feature="cpal-mic"))`), `default_mic` | 1.2.9 |
| `src/activity.rs`, `src/auto_end.rs`, `src/levels.rs` | 1.2.7, 1.2.8 + 4.4, 1.2.10 |
| `src/detector.rs`: `TeamsDetector` | 1.2.12, 4.2 |
| `src/session.rs`: `CaptureSession` | 1.2.11 |
| `src/permissions.rs`: `probe_system_audio` | 1.2.13 |
| `src/constants.rs` (re-exported as `mt_capture::consts`) | 4.1 (values already set; add any that are missing) |
| `tests/fakes/src/*.rs`: the 7 sidecar fakes + `mt-fake-sidecar` | 7.1, 7.3 |

**Acceptance:**
- **Day 2:** the `mt-fakes` binaries work and `Supervisor` passes `tests/supervisor.rs`, which covers the 10 arrows
  of 7.3. WP3 and WP5 are blocked on this milestone.
- All `mt-capture` rows of 7.2 pass: `audio_tap` framing, `watchdog`, `mic_listener`, `screen_frames`, `observer`,
  `activity`, `auto_end` (15 rows + 2 scenarios), `detector` (one test per arrow + 3 scenarios), `levels`, `session`.
- `tests/full_meeting.rs` passes (7.4, capture variant).
- `supervisor/` contains no audio-specific code, because `mt-transcribe` reuses it.

**Commands:** `cargo build -p mt-fakes`,
`MT_SIDECAR_DIR=$PWD/target/debug MT_FAKE_TIME_SCALE=0.05 cargo test -p mt-capture --all-targets`,
`cargo clippy -p mt-capture -p mt-fakes --all-targets -- -D warnings`.

---

## WP3 — `mt-transcribe` (BACKEND-SPEC 8.3)

**Owns:** `crates/mt-transcribe/**`, except the API of `src/engine.rs`, which is frozen.

**Implements:**

| Stub | Spec |
| --- | --- |
| `src/sherpa/mod.rs`: `SherpaServerProtocol` (uses the `SidecarProtocol::name()` override), `SherpaServer`, `thread_flags` | 1.3.2, 4.6, argv 6.2 |
| `src/sherpa/protocol.rs`: `SherpaResult::parse`, `encode_f32_le`, `encode_offline_request` | 1.3.3, 1.3.4 |
| `src/sherpa/online.rs`: `SherpaOnlineWs: Engine`, `OnlineStream: StreamHandle` | 1.3.3, 4.6 |
| `src/sherpa/offline.rs`: `SherpaOfflineWs: Engine`, `UtteranceChunker`, `OfflineStream` | 1.3.4 |
| `src/gate.rs`: `Gate` (`VadModel` trait, no impl in v1) | 1.3.3 |
| `src/accumulator.rs`: `SegmentAccumulator` | 1.3.5 |
| `src/diarize.rs`: `Diarizer` | 1.3.6 |
| `src/merge.rs`: `merge_clusters`, `cap_speaker_clusters`, `reconcile_ax_names`, `suggestions` | 1.3.7 |
| `src/models.rs`: `ModelManager`, `EngineCapabilities` (`state/engines.json`) | 1.3.8, 6.4, 5.7 |

**Acceptance:**
- All `mt-transcribe` rows of 7.2 pass. That includes the `sherpa-results-10min.jsonl` parser test, which needs a
  fixture captured on a Mac. Until WP2's fake sherpa bins exist, an in-crate `tests/fake_ws_server.rs` serves the
  same frames.
- `EngineEvent::Segment` system lines carry `SpeakerKey::unresolved()`.
- On-Mac checklist item M-1 has been done once.

**Commands:** `MT_SIDECAR_DIR=$PWD/target/debug MT_FAKE_TIME_SCALE=0.05 cargo test -p mt-transcribe --all-targets`,
`cargo clippy -p mt-transcribe --all-targets -- -D warnings`.

---

## WP4 — `mt-mcp` (BACKEND-SPEC 8.4)

**Owns:** `crates/mt-mcp/**`, including `tests/golden/tools-list.json`.

**Implements:**

| Stub | Spec |
| --- | --- |
| `src/main.rs`: `Args::parse`, `resolve_root` | 1.4 startup |
| `src/server.rs`: `MeetingsServer::open`, `serve_stdio`, and the `#[tool_router]`/`#[tool_handler]` wiring on top of the existing `ServerHandler::get_info` | 1.4 |
| `src/tools.rs`: param/result structs (done), the 5 handlers | 1.4 tool table |
| `src/resources.rs`: `parse_uri`, list/templates/read | 1.4 resources |
| `src/check.rs`: `run_check` | 1.4 `--check` |

Depends only on `mt-core` (read-only `Index::open_ro` + folder readers). Develop against
`mt_core::fixture_builder::build_fixture_root`, which arrives from WP1 on day 2. Until then, use a hand-made temp root.

**Acceptance:** the `mt-mcp` rows of 7.2 pass (`tools`, `check`, `resources`, `schema` snapshot), and an unknown id
returns a tool error instead of panicking.

**Commands:** `cargo test -p mt-mcp --all-targets`, `cargo clippy -p mt-mcp --all-targets -- -D warnings`,
`cargo run -p mt-mcp --bin meetings-mcp -- --root <fixture> --check`.

---

## WP5 — Tauri backend (BACKEND-SPEC 8.5)

**Owns:** `apps/desktop/src-tauri/src/**`, except `events.rs` and `platform_api.rs` (frozen) and `macos/**` (WP7).
Also owns `tauri.conf.json`, `capabilities/default.json`, `Info.plist`, `entitlements.plist`, `build.rs`,
`src/bin/mt_doctor.rs`, `tests/**` and `platform_stub.rs`.

**Implements:**

| Stub | Spec |
| --- | --- |
| `lib.rs` `run()`: plugins (single-instance first), `setup()` → `AppState::bootstrap`, `invoke_handler` (already wired to `commands::handler()`) | 1.5, 3.1 |
| `state.rs`: `AppState::bootstrap` | 1.5.1 |
| `commands/*.rs`: every command (signatures done; all 48 registered) | 1.5.2, UI-SPEC 10.2/10.3 |
| `recording/mod.rs`: `RecordingController`, `ControllerState`, `StopCause::reason` | 1.5.3, 4.3 |
| `recording/pipeline.rs`: `Pipeline`, `PartialLimiter` | 1.5.3 |
| `recording/speakers.rs`: `SpeakerResolver` | 1.5.4 |
| `recording/processing.rs`: `ProcessingRunner` | 4.3 processing, 5.7 |
| `recording/recovery.rs`: `recover` | 3.4, 5.8 |
| `detection.rs`: `DetectionService`, `decide` | 4.2 notes |
| `hud.rs`: `HudController`, `HudQueue`, `dispatch`, `auto_dismiss_ms` | 1.5.5, 4.8 |
| `tray.rs`, `permissions.rs`, `windows.rs`, `shortcuts.rs`, `deeplink.rs`, `storage.rs`, `appearance.rs`, `logging.rs` | 1.5.5 |
| `platform_stub.rs`: the Linux stand-in for `macos/`; finish `recycle` | 1.5, 1.6 |
| `bin/mt_doctor.rs` | 8.5 |

Runtime code stays behind `#[cfg(feature = "desktop")]` so that `--no-default-features` builds the pure logic. All
emission goes through `events::EventSink`. Tests use `CollectingSink` in place of an `AppHandle`.

**Acceptance:**
- The Tauri rows of 7.2 pass with `--no-default-features`: `recording` FSM (table-driven), `processing`, `recovery`,
  `detection`, `HudQueue`, tray title, deeplink parsing, storage thresholds and `SpeakerResolver`.
- `tests/full_meeting.rs` passes (7.4, full variant).
- `cargo check -p app` passes with default features on Linux.

**Commands:** `cargo check -p app`,
`MT_SIDECAR_DIR=$PWD/target/debug MT_FAKE_TIME_SCALE=0.05 cargo test -p app --no-default-features --all-targets`,
`cargo clippy -p app --all-targets -- -D warnings`,
`cargo clippy -p app --no-default-features --all-targets -- -D warnings`.

---

## WP6 — Frontend (BACKEND-SPEC 8.6)

**Owns:** `apps/desktop/src/**`, `apps/desktop/index.html`, `hud.html`, `vite.config.ts` and `package.json`.

**Interface:** `crates/mt-core/src/ipc.rs`, mirrored by hand in `apps/desktop/src/ipc.ts`. The command names and
argument names are the parameter lists in `apps/desktop/src-tauri/src/commands/*.rs`. The event names and target
windows are in `events.rs`. Note that `set_settings` and `set_ui_state` take `{ patch }` (SPEC-GAP in
`commands/settings.rs`).

**Acceptance:** `scripts/check-ipc-types.mjs` (WP7) passes against `cargo run -p mt-core --example dump-ipc-schema`,
and the UI-SPEC 11 build order is complete.

---

## WP7 — Native helpers and scripts (BACKEND-SPEC 8.7)

**Owns:** `native/**`, `apps/desktop/src-tauri/src/macos/**`, `scripts/**`, `docs/MAC-CHECKLIST.md` and the Mac CI
job.

**Implements:** `macos/{tcc,recycle,alert,appearance,displays,power,process}.rs`. These are stubs with exactly the
signatures of `platform_stub.rs`, which is the Linux-checked reference, and they use the types in `platform_api.rs`.
WP7 also writes the Swift `macos-meeting-observer` (2.2) and the scripts of 6.5 (`build-native.sh`,
`fetch-sherpa.sh`, `ci-linux.sh`, `smoke-macos.sh`, `check-ipc-types.mjs`).

**Acceptance:**
- **Day 2:** the observer's `hello`/`apps`/`windows` events work and `build-native.sh` builds them.
- Mac CI runs `cargo tauri build --debug` and `scripts/smoke-macos.sh`.
- Checklist items M-1 to M-16 are ticked with a date and macOS version.

**Commands (on a Mac):** `cargo check -p app` (this also checks `macos/`), `scripts/build-native.sh`,
`swift test` in `native/meeting-observer`.

---

## 8. Integration order (BACKEND-SPEC 8.8)

1. **Day 0:** the shared 8.0 files land (this commit). All WPs branch.
2. **Day 2:** WP2 ships `mt-fakes` + `Supervisor`, WP1 ships `fixture_builder`, and WP7 ships `build-native.sh` + the
   observer skeleton.
3. **Day 5:** WP1 is complete. WP3 streams against the fake sherpa servers. WP5's `RecordingController` compiles
   against the real `mt-core` + `mt-capture`.
4. **Day 8:** the 7.4 integration test is green on Linux (WP5 + WP2 + WP3 + WP1), and WP4 is green against the
   fixture root.
5. **Day 10:** first on-Mac run of checklist items M-1 to M-8 (WP7 + WP5). Fixtures are re-recorded from the real
   sidecars, and the spec is revised if any protocol detail differs.
6. **Day 12+:** M-9 to M-16, signing, DMG.

Merge order follows the dependency graph: WP1 → WP2 → WP3/WP4 → WP5. WP6 and WP7 merge independently.
`cargo check --workspace && cargo test --workspace --no-run` must stay green on `main` after every merge.

## 9. Deviations from Appendix A / B taken at day 0 (all needed to compile)

| Where | Spec | As built | Why |
| --- | --- | --- | --- |
| `schemars` (workspace) | `"1"` | `{ version = "1", features = ["chrono04"] }` | `ipc.rs` derives `JsonSchema` on `DateTime<Utc>` fields |
| `tauri-nspanel` | git `ahkohd/tauri-nspanel` branch `v2.1`, always-on optional | crates.io `2.1` (2.1.1), optional and declared under `[target.'cfg(target_os = "macos")'.dependencies]` | It is AppKit-only and does not build on Linux. The crates.io release is the same line, and `Cargo.lock` pins it |
| `mt-fakes` deps | no `mt-core`, no `anyhow` | `mt-core`, `anyhow` added | 1.0 says the fakes depend on `mt-core` for protocol structs; 7.1 says binaries use `anyhow` |
| `mt-fakes` `[[bin]]` | inline-table one-liners | standard `[[bin]]` sections | The Appendix form is not valid TOML |
| `apps/desktop/src-tauri/build.rs` | "unchanged" `tauri_build::build()` | runs only when `CARGO_FEATURE_DESKTOP` is set | `tauri-build` panics without the `tauri` dependency, which would break the spec's own `--no-default-features` build |
| `tauri.conf.json` | — | `app.macOSPrivateApi: true`, main window `label: "main"` | `tauri-build` rejects the `macos-private-api` feature otherwise |
| `crates/mt-core/src/lib.rs` | — | `#[rustfmt::skip] pub mod ipc;` | Keeps the frozen file verbatim under `cargo fmt --check` |
| `Engine::open` | tuple return type | `type OpenedStream = (Box<dyn StreamHandle>, mpsc::Receiver<EngineEvent>)` | Same type; clippy `type_complexity` |
| `SourceStream` | `{source, source_start_ms}` | adds `next_seq: u32` | 1.3.1 prose says the caller passes `next_seq` on resume |
| `EngineEvent` | 4 variants | adds `Unavailable { reason }` | 4.1/4.6 refer to `EngineEvent::Unavailable` |
| `SidecarProtocol` | — | `fn name(&self) -> &'static str { Self::NAME }` | Called for in 1.3.2 |
| `ObserverEvent`, `CaptureEvent` | — | `#[allow(clippy::large_enum_variant)]` | Spec shapes are kept, not boxed |
| `macos::displays::display_for_rect` | `CGRect` | `platform_api::Rect` | Keeps one signature that compiles on both targets |
| `macos::recycle::recycle` | `(path)` | `(path, storage_root)` | The Linux stub needs the root for `.trash`; macOS ignores it |
| `ModelManager::status` | `()` | `(active_engine: EngineKind)` | It has no access to Settings |
| `tauri` (workspace) | features `tray-icon`, `macos-private-api`, `image-png` | adds `protocol-asset` (integration, BACKEND-SPEC revision R1) | 6.3 enables `assetProtocol`; tauri-build refuses it without the feature |
| app `Cargo.toml` (macOS deps) | objc2 crates only | adds `block2 = "0.6"` (revision R1) | Completion handlers for the mic request and NSAlert sheets |
| `ipc.rs` | Appendix B | `HudVariant::Grace`, `HudShowEvent.{grace_ends_at,title}`, `RenameSpeakerArgs.segment_ids` (revision R1) | frontend-gaps "Backend needs" |
