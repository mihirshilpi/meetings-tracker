# Speaker diarization and live speaker identification reference (from OpenWhispr)

Source snapshot: `/home/claude/reference/openwhispr` (Mihir's fork, 28 files). Written for the Rust + Tauri 2 "Meetings Tracker" app described in `docs/DESIGN.md` (sections 3.2 "Speaker names" and 3.3 "Diarization is offline"). Everything below is taken from the files listed; where the snapshot is missing a dependency, that is stated explicitly rather than guessed.

Files covered

| File | Role |
| --- | --- |
| `src/helpers/diarization.js` | `DiarizationManager`: locates the `sherpa-onnx-diarize-*` binary and the three model files, downloads models, converts raw PCM to a 16 kHz WAV, spawns the diarizer, parses its stdout, and maps clusters onto transcript segments (`mergeWithTranscript`, `capSpeakerClusters`, `splitMicEchoDuplicates`). Offline, end-of-meeting path. |
| `src/helpers/liveSpeakerIdentifier.js` | `LiveSpeakerIdentifier`: in-process Silero VAD (onnxruntime-node) + speaker-embedding centroids, emits `speaker_N` labels while the meeting runs. Online path. |
| `src/helpers/meetingDiarizationInput.js` | `resolveDiarizationInput`: picks which raw PCM capture (system tap or mic) feeds the offline diarizer. |
| `scripts/download-diarization-models.js` | Dev-time downloader for the three model files (pyannote segmentation 3.0, 3D-Speaker CAM++, Silero VAD). |
| `scripts/download-whisper-vad-model.js` | Downloads whisper.cpp's own VAD model (`ggml-silero-v5.1.2.bin`). Not used by the sherpa path; documented for completeness. |

Related files read for context: `scripts/download-sherpa-onnx.js` (which upstream executable becomes `sherpa-onnx-diarize-darwin-arm64`, dylib handling), `electron-builder.json` (bundling into `Contents/Resources/bin/`), `src/helpers/meetingFinishedHook.js` (how `speaker` / `speakerName` / `speakerIsPlaceholder` end up in `meeting.json` and `meeting.md`), `src/helpers/audioTapManager.js` (system audio arrives as 24 kHz PCM16).

Not present in the snapshot (gaps, each noted again where it matters):

- `src/helpers/speakerEmbeddings.js` — `extractEmbeddingFromSamples(Float32Array) -> Float32Array|null`, `cosineSimilarity(a, b)`, `isAvailable()`, `MAX_EMBEDDING_SECONDS`. Almost certainly runs the same CAM++ ONNX file through onnxruntime-node (it is the only embedding model the app downloads), but the exact feature extraction (fbank parameters) is not in the snapshot.
- `src/helpers/speakerAssignmentPolicy.js` — `applyConfirmedSpeaker(segment, { speaker, speakerIsPlaceholder })`. Observable effect (from `meetingFinishedHook.js`): sets `segment.speaker` and `segment.speakerIsPlaceholder`, and may set/clear `segment.speakerName`.
- `src/helpers/speakerIndexBase.js` — `buildSpeakerRenumber(Set<string>, base) -> Map<string,string>` ("speaker_00" → "speaker_0", offset by `base`), `normalizeSpeakerIndexBase(n)`.
- `src/constants/speakerDetection.json` — `MAX_SPEAKER_COUNT` (the cap on live clusters; the value is not in the snapshot).
- `src/helpers/transcriptText.js` — `transcriptsOverlap`, `transcriptsLooselyOverlap`, `buildMergedCandidates` (text-similarity helpers for echo detection).
- `src/helpers/transcriptionTimeout.js` — `computeTranscriptionTimeoutMs(seconds)`, `PCM16_MONO_16K_BYTES_PER_SECOND` (= 32000 by definition: 16000 samples × 2 bytes).
- `src/utils/audioUtils.js` — `downsample24kTo16k(Buffer) -> Int16Array`, `pcm16ToFloat32(Int16Array) -> Float32Array`.
- The caller that wires it all together (ipcHandlers / meeting manager): where `diarize()` is invoked at meeting stop, which channel is fed to `liveSpeakerIdentifier.feedAudio`, how `numSpeakers`/`threshold` are chosen from settings, and the speaker-profile SQLite table. Behaviour at those seams is described from the function signatures only.

---

## 1. Binaries and model files

### 1.1 The diarizer executable

OpenWhispr does not link sherpa-onnx; it runs the upstream command-line tool as a child process.

| Item | Value |
| --- | --- |
| Upstream executable | `sherpa-onnx-offline-speaker-diarization` |
| Shipped name (macOS Apple Silicon) | `sherpa-onnx-diarize-darwin-arm64` (also `-darwin-x64`, `-win32-x64.exe`, `-linux-x64`) |
| sherpa-onnx version | `1.13.8` (`SHERPA_ONNX_VERSION` in `scripts/download-sherpa-onnx.js`) |
| Archive | `https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.13.8/sherpa-onnx-v1.13.8-osx-universal2-shared-no-tts.tar.bz2` |
| Runtime dependency | `libonnxruntime.dylib` next to the binary (`@rpath`). The archive's universal2 dylib has its arm64 slice replaced with `https://github.com/csukuangfj/onnxruntime-libs/releases/download/v1.28.2/onnxruntime-osx-arm64-1.28.2.zip` (sha256 `d9e5c0c7…40ae40`) because the universal2 arm64 slice "runs INT8 models ~3x slower". Both files are ad-hoc signed: `codesign --force --sign - <file>`. |
| Install location | dev: `resources/bin/`; packaged: `<App>.app/Contents/Resources/bin/` via `electron-builder.json` → `extraResources` filter `"sherpa-onnx-*"`, `"*.dylib"`. |
| Resolution in code | `resolveBinaryPath(\`sherpa-onnx-diarize-${process.platform}-${process.arch}\`)` (helper in `src/utils/serverUtils.js`, not in snapshot), cached in `this.cachedBinaryPath`. |

The `-no-tts` archive matters only for licensing (no espeak-ng/GPL); the diarization executable is identical in both builds.

### 1.2 Model files

Three files, all from the k2-fsa GitHub release host. File names are exact; the segmentation model is inside a tar.bz2 that unpacks to a directory.

| Model | Download URL | Path relative to models dir | Approx size |
| --- | --- | --- | --- |
| pyannote segmentation 3.0 (speaker activity / overlap, 10 s windows, 3 speakers per window) | `https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2` | `sherpa-onnx-pyannote-segmentation-3-0/model.onnx` | ~6 MB |
| 3D-Speaker CAM++ speaker embedding (VoxCeleb, 16 kHz, 192-d output) | `https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` (upstream's tag really is misspelled "recongition") | `3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` | ~28 MB |
| Silero VAD (v5 ONNX, 16 kHz, 512-sample window) | `https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx` | `silero_vad.onnx` | ~2 MB |

Sizes come from the in-app disk-space check: `requiredBytes = modelsReady ? 2_000_000 : 37_000_000`, and the app demands `requiredBytes * 2.5` free.

Where they live:

- Bundled: `process.resourcesPath/bin/diarization-models/` (packaged via the `"diarization-models/**/*"` filter). Checked first by `_resolveModelPath(relative)`.
- Otherwise: `getModelsDirForService("diarization")` → by the dev script's identical convention `~/.cache/openwhispr/diarization-models` (`--output-dir <dir>` or `DIARIZATION_MODEL_DIR` override in the script).
- `isModelDownloaded()` requires segmentation + embedding. The VAD file is optional for the offline path (`isVadModelDownloaded()` is separate) and required only by the live identifier. A failed VAD download is logged as a warning, not an error.

Download flow (`downloadModels`): mkdir → disk check → download tar.bz2 with a 600 000 ms timeout → extract with system `tar -xjf` (fallback: `unbzip2-stream` + `tar` npm packages) → delete the archive → download the two bare `.onnx` files. Progress callbacks are `{type:"progress", stage:"segmentation"|"extracting"|"embedding"|"vad", downloaded_bytes, total_bytes, percentage}`, then `{type:"complete", percentage:100}` or `{type:"error", error}`. `deleteModels()` removes the segmentation directory and both `.onnx` files.

### 1.3 whisper.cpp VAD (not part of the sherpa path)

`scripts/download-whisper-vad-model.js` fetches `https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin` into `resources/bin/whisper-vad/ggml-silero-v5.1.2.bin` (bundled via the `"whisper-vad/**/*"` filter). It is the GGML packaging of the same Silero v5 network, for `whisper-server`'s `--vad --vad-model` option. Meetings Tracker's whisper engine (if added later via `whisper-rs`) would use this file; the sherpa path uses `silero_vad.onnx`.

---

## 2. Offline diarization (`diarization.js`)

### 2.1 Which audio gets diarized (`meetingDiarizationInput.js`)

A meeting session writes two raw PCM files in parallel: the system-audio tap and the microphone. At stop exactly one is diarized and the other deleted:

```js
if (systemAudioHeard || !micPcmPath) {
  return { pcmPath: systemPcmPath, startedAt: systemStartedAt, diarizedSource: "system",
           cleanupPcmPaths: micPcmPath ? [micPcmPath] : [] };
}
return { pcmPath: micPcmPath, startedAt: micStartedAt, diarizedSource: "mic",
         cleanupPcmPaths: systemPcmPath ? [systemPcmPath] : [] };
```

So: any call where the system channel was ever audible diarizes the **system** channel (remote speakers) and the mic is "you". The mic file is diarized only for in-person sessions where the system channel never became audible. `startedAt` is the epoch ms at which that PCM file's first byte was captured; it is what converts the diarizer's seconds-from-file-start into the transcript's clock.

### 2.2 Input format: raw PCM → 16 kHz mono WAV

The tap produces 16-bit little-endian signed mono PCM at **24 000 Hz** (`DEFAULT_SAMPLE_RATE = 24000` in `audioTapManager.js`; `--sample-rate 24000 --chunk-ms 100`). The diarizer wants a 16 kHz mono WAV, so `convertRawPcmToWav(rawPcmPath, inputSampleRate)`:

1. Refuses an empty file.
2. Streams a hand-built 44-byte RIFF header followed by the raw bytes to `<safeTempDir>/ow-diarize-<Date.now()>-<6 random base36>-input.wav`. Header, exactly:

   | Offset | Bytes | Value |
   | --- | --- | --- |
   | 0 | 4 | `"RIFF"` |
   | 4 | 4 LE | `36 + dataSize` |
   | 8 | 4 | `"WAVE"` |
   | 12 | 4 | `"fmt "` |
   | 16 | 4 LE | `16` |
   | 20 | 2 LE | `1` (PCM) |
   | 22 | 2 LE | channels (`1`) |
   | 24 | 4 LE | sampleRate |
   | 28 | 4 LE | `sampleRate * channels * 2` |
   | 32 | 2 LE | `channels * 2` |
   | 34 | 2 LE | `16` |
   | 36 | 4 | `"data"` |
   | 40 | 4 LE | dataSize |

3. Runs ffmpeg (`convertToWav(inputWav, outWav, { sampleRate: 16000, channels: 1 })` from `ffmpegUtils.js`, bundled `ffmpeg-static`) to produce `ow-diarize-<runId>.wav`, then deletes the intermediate.

The random run id exists because a meeting post-process and an upload batch can run concurrently. If the Rust app captures at 16 kHz from the start (as `DESIGN.md` 3.2 plans), step 3 disappears and step 2 is the whole conversion.

### 2.3 Exact command line

```js
const args = [
  `--segmentation.pyannote-model=${segPath}`,
  `--embedding.model=${embPath}`,
  `--clustering.num-clusters=${numSpeakers}`,      // default -1 (= unknown, use threshold)
  `--clustering.cluster-threshold=${threshold}`,   // default 0.55
  "--min-duration-on=0.2",
  "--min-duration-off=0.5",
  wavPath,
];
spawn(binaryPath, args, { stdio: ["ignore", "pipe", "pipe"], windowsHide: true,
                          detached: process.platform !== "win32" });
```

So the invocation on an Apple Silicon machine is:

```
sherpa-onnx-diarize-darwin-arm64 \
  --segmentation.pyannote-model=/…/sherpa-onnx-pyannote-segmentation-3-0/model.onnx \
  --embedding.model=/…/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx \
  --clustering.num-clusters=-1 \
  --clustering.cluster-threshold=0.55 \
  --min-duration-on=0.2 \
  --min-duration-off=0.5 \
  /tmp/…/ow-diarize-1730000000000-ab12cd.wav
```

Parameter meaning (sherpa-onnx semantics):

- `--clustering.num-clusters` — if > 0, agglomerative clustering stops at exactly that many speakers and the threshold is ignored. `-1` lets the threshold decide. The snapshot does not show where OpenWhispr sets a positive value; the default passed by `diarize()` is `-1`.
- `--clustering.cluster-threshold=0.55` — cosine-distance cut for agglomerative clustering of CAM++ embeddings. Smaller → more speakers. sherpa-onnx's own example uses 0.5; OpenWhispr nudges it up to merge slightly more aggressively.
- `--min-duration-on=0.2` — speech runs shorter than 0.2 s are dropped.
- `--min-duration-off=0.5` — gaps shorter than 0.5 s between same-speaker runs are filled.
- Not passed, so upstream defaults apply: `--num-threads` (1), `--provider` (cpu), `--debug` (false). Nothing is passed to pick CoreML; this is a CPU run.

Pre-flight: `diarize()` returns `[]` (never throws) if the signal is already aborted, the binary is missing, the two required models are missing, or the WAV does not exist.

### 2.4 Process supervision

- `detached: true` on macOS so the child gets its own process group and can be killed as a group; `sidecarPidFile.write("diarization", pid)` records the pid so a crashed Electron can reap orphans on next launch. The manager keeps a `Set` of live processes because meeting post-processing and batch uploads can overlap; only the last survivor's pid stays in the single pid-file slot.
- Timeout: `max(3 600 000 ms, computeTranscriptionTimeoutMs(wavBytes / 32000))` — a 60-minute floor that grows with recording length (the growth function is in the missing `transcriptionTimeout.js`). On timeout or `signal.abort`: `gracefulStopProcess(proc)` (SIGTERM then SIGKILL; helper not in snapshot) and resolve `[]`.
- Non-zero exit: log the last 500 bytes of stderr, resolve `[]`. Exit 0: parse stdout.
- `shutdown()` stops every tracked process.

### 2.5 Output format and parser

stdout of `sherpa-onnx-offline-speaker-diarization` is one line per segment, `start -- end speaker_XX`, times in seconds with three decimals, speakers zero-padded two digits starting at `speaker_00`, in time order. Example:

```
0.031 -- 1.985 speaker_00
2.012 -- 5.489 speaker_01
5.600 -- 7.344 speaker_00
```

Parser (`_parseOutput`), applied line by line after trim, anything else ignored:

```js
const lineRegex = /^(\d+\.?\d*)\s+--\s+(\d+\.?\d*)\s+(speaker_\d+)$/;
segments.push({ start: parseFloat(m[1]), end: parseFloat(m[2]), speaker: m[3] });
```

Result type: `Array<{ start: number /*s*/, end: number /*s*/, speaker: "speaker_NN" }>`. Progress output goes to stderr and is discarded except on failure.

### 2.6 Mapping clusters onto transcript segments (`mergeWithTranscript`)

Signature: `mergeWithTranscript(transcriptSegments, diarizationSegments, { diarizedSource = "system", speakerIndexBase = 0 })`.

Transcript segment shape as used here (the fields the function reads):

```ts
{ source: "mic" | "system",
  timestamp: number | null,   // SECONDS from the start of the diarized PCM file
  text: string,
  // echo-detection flags set upstream by the mic gate:
  likelyRenderBleed?: boolean, hasBleedEvidence?: boolean, suppressionReason?: "double_talk" | … }
```

Note the unit: stored transcripts carry **epoch milliseconds** (`meetingFinishedHook.js`: "Segment timestamps are epoch milliseconds in stored transcripts"), but by the time they reach `mergeWithTranscript` the caller has normalised them to seconds relative to `startedAt` from `resolveDiarizationInput` (the comment on `ECHO_DUPLICATE_WINDOW_S` says so). The Rust app's `offset_ms` schema makes this a `/1000`.

Algorithm:

1. Empty transcript → `[]`. Empty diarization → shallow copies, unchanged.
2. `speakerMap = buildSpeakerRenumber(set of cluster ids, speakerIndexBase)`: `speaker_00` → `speaker_0`, … with `speakerIndexBase` added so a resumed note's earlier ids are not reused.
3. `micSingleCluster = diarizedSource === "mic" && clusters.size === 1`.
4. For each transcript segment, in order:
   - **Mic segment**, and either the system channel was diarized or the mic diarization found only one cluster → `applyConfirmedSpeaker(seg, { speaker: "you", speakerIsPlaceholder: false })`. This is the "Me" rule: mic audio is the user by construction, never passed through clustering when remote audio exists.
   - **Segment from the diarized source with a timestamp**:
     - `segStart = timestamp`; `segEnd` = timestamp of the next segment with the same source, else `segStart + 2.5` s (transcript segments carry no duration).
     - `midpoint = (segStart + segEnd) / 2`.
     - Over all diarization segments: `overlap = min(segEnd, d.end) - max(segStart, d.start)`; remember the speaker with the largest positive overlap. Also remember the speaker whose interval is nearest to `midpoint` (distance 0 if inside).
     - `bestSpeaker = overlapSpeaker ?? nearestSpeaker` (the nearest-cluster fallback only applies when nothing overlaps, e.g. the recogniser's timestamp sits in a VAD gap).
     - `applyConfirmedSpeaker(seg, { speaker: speakerMap.get(bestSpeaker) ?? bestSpeaker, speakerIsPlaceholder: false })`.
   - Anything else (mic segments in a multi-cluster mic-only session, segments with no timestamp) passes through unchanged.

Labelling at export time (`speakerLabel` in `meetingFinishedHook.js`) shows how the fields are read back:

```js
if (segment.speakerName && !segment.speakerIsPlaceholder) return segment.speakerName;
if (segment.source === "mic") return "Me";
return segment.speakerName || segment.speaker || "Speaker";
```

So `speaker` is the cluster id (`speaker_0`, or `you`), `speakerName` is a human name attached later (see section 4), and `speakerIsPlaceholder` marks an auto-generated name that should not win over "Me".

### 2.7 Echo duplicates (`splitMicEchoDuplicates`)

Before merging, mic segments that are really the remote party bleeding into the mic are split off. Only mic segments flagged by the earlier mic gate are candidates (`likelyRenderBleed`, `hasBleedEvidence`, or `suppressionReason === "double_talk"`). For each, `buildMergedCandidates({ segments: systemSegments, timestamp, windowMs: 6 /* really seconds */, mergeLimit: 3 })` gathers system-channel texts within ±6 s, concatenating up to 3 neighbours, and the segment is dropped if `transcriptsOverlap` (strict) or, for double-talk, `transcriptsLooselyOverlap` (lenient) matches its text against any candidate. Returns `{ kept, removed }`; `removed` keeps object identity so the UI can report what was dropped. With separate, never-mixed streams and no speaker playback into the mic (headphones) this is rarely needed, but it is cheap insurance for laptop-speaker meetings.

### 2.8 Capping the number of clusters (`capSpeakerClusters(segments, cap)`)

Sums `end - start` per cluster; if there are more than `cap` clusters, keeps the `cap` longest-speaking ones and relabels every other diarization segment to the single longest-speaking cluster. Applied to the diarizer output before `mergeWithTranscript` when the user has set a maximum participant count.

---

## 3. Live speaker identification (`liveSpeakerIdentifier.js`)

Runs inside the Electron main process during the meeting using `onnxruntime-node` for VAD and `speakerEmbeddings.js` (missing) for embeddings. It gives provisional `speaker_N` labels in real time; the offline pass in section 2 can later overwrite them. If `onnxruntime-node` fails to load (Intel Macs since ORT 1.24), it silently disables itself rather than failing meeting start.

### 3.1 Input and resampling

`feedAudio(pcmBuffer)` takes the same 24 kHz PCM16 LE mono chunks the tap produces. Bytes are accumulated and only whole groups of `RESAMPLE_GROUP_BYTES = 6` (3 input samples → 2 output samples) are passed to `downsample24kTo16k`; the remainder (0, 2 or 4 bytes) is carried into the next call so the sample clock never drifts. Output is converted with `pcm16ToFloat32` (÷32768) and appended to `audioRemainder`. Which channel is fed (system, mic, or both) is decided by the missing caller; the design of `mergeWithTranscript` suggests system only. All processing is serialised through a promise queue, one chunk at a time.

### 3.2 Silero VAD windows

| Constant | Value | Meaning |
| --- | --- | --- |
| `SAMPLE_RATE` | 16000 | |
| `VAD_WINDOW_SIZE` | 512 samples (32 ms, ~31 windows/s) | Silero v5 at 16 kHz |
| `SPEECH_THRESHOLD` | 0.15 | probability to **enter** speech |
| `SILENCE_THRESHOLD` | 0.08 | probability below which a window counts as silence while in speech (hysteresis) |
| `SILENCE_WINDOWS_TO_END` | 24 (= 768 ms) | consecutive silent windows that close a segment |
| `MIN_SEGMENT_SECONDS` | 1.5 | shorter closed segments are discarded |
| `DEFAULT_VAD_STATE_SHAPE` | `[2, 1, 64]` | Silero v5 state tensor |
| `VAD_SESSION_OPTIONS` | `intraOpNumThreads: 1, interOpNumThreads: 1, executionMode: "sequential"` | the graph is tiny; default thread pool is pure overhead |

ONNX I/O is discovered by name rather than hard-coded: inputs matching `/state|h|c/i` are recurrent state, an input matching `/sr|sample.?rate/i` gets an int64 `[16000]`, the remaining input is the audio `float32 [1, 512]`. Outputs: the one not matching the state pattern is the probability (`output[0]`); each state output is matched to its input by normalised name prefix (`stateN` → `state`) and fed back. For `silero_vad.onnx` this resolves to inputs `input`, `sr`, `state` and outputs `output`, `stateN`. State is zeroed at meeting start (`_resetVadRuntimeState`).

State machine per window:

- Not in speech, `p < 0.15` → nothing. `p ≥ 0.15` → open segment at this window's start sample; reset live-identification state.
- In speech: append window to `speechChunks` (trimmed to at most `SPEECH_CHUNKS_MAX_SAMPLES = 4 × MAX_EMBEDDING_SAMPLES`, dropping oldest chunks); `segmentEndSample` advances. `p ≥ 0.08` → reset silence counter and try a live identification. `p < 0.08` → count; at 24 → finalise.
- `stop()` finalises an open segment.

### 3.3 Embedding and live identification cadence

| Constant | Value |
| --- | --- |
| `LIVE_IDENTIFICATION_MIN_SECONDS` | 1.6 s of speech before the first provisional label |
| `LIVE_IDENTIFICATION_INTERVAL_SECONDS` | 1.0 s between re-identifications within one segment |
| `MAX_EMBEDDING_SECONDS` | from `speakerEmbeddings.js` (missing); the window handed to the embedding model |
| `LIVE_WINDOW_PADDING_SECONDS` | 0.75 s added on both sides of reported `startTime`/`endTime` |
| `MATCH_THRESHOLD` | 0.65 cosine similarity to accept a match |
| `MATCH_MARGIN` | 0.03: best must beat second-best by this much, otherwise no match (ambiguous) |

Live (`_identifyActiveSpeechSegment`): embed the **last** `MAX_EMBEDDING_SAMPLES` of the running segment, resolve without updating centroids, remember `currentSegmentSpeakerId`, and emit if enabled.

Final (`_finalizeSpeechSegment`): drop if `< 1.5 s`; otherwise embed `selectBestEmbeddingWindow(samples)` — the `MAX_EMBEDDING_SAMPLES`-long window, stepped by 1 s, with the highest sum of `|x|` (the loudest stretch) — resolve **with** centroid update, emit, clear per-segment state.

Emitted event (`onSpeakerIdentified` callback):

```ts
{ speakerId: "speaker_3", displayName: string | null,
  startTime: max(0, segmentStartSample/16000 - 0.75),  // seconds since identifier start
  endTime:   segmentEndSample/16000 + 0.75 }
```

The renderer applies this to transcript segments whose time falls in `[startTime, endTime]`; the ±0.75 s padding absorbs recogniser/VAD boundary jitter.

### 3.4 Clustering thresholds and centroid maintenance

`_resolveSpeakerForEmbedding(embedding, { updateCentroid })`, in priority order:

1. If this segment already has a provisional `currentSegmentSpeakerId`, keep it (a segment never changes speaker mid-way), else `_findTransientMatch`: best cosine ≥ 0.65 and margin ≥ 0.03 over the meeting's transient centroids.
2. Else `_findStoredProfileMatch` over `getSpeakerProfiles()` (saved voices from earlier meetings, same 0.65 / 0.03 rule; `embedding` may be `Float32Array`, `number[]`, or a raw `Buffer` of float32). On a hit: reuse the transient cluster already bound to that profile id, or create one; set `transientProfileIds[id] = profile.id` and `transientDisplayNames[id] = profile.display_name`. (A *forced* at-cap assignment, below, is **not** retagged with the profile.)
3. Else `_assignOrForceCluster`: if `transientEmbeddings.size >= maxSpeakers`, label with the nearest existing centroid without touching it (`forced: true`); otherwise create `speaker_${nextLiveIndex++}` with this embedding as centroid and count 1.

Centroid update is a running mean: `c' = (c·n + e) / (n + 1)`. Ids are never reused after a merge because durable state (note mappings, the renderer's name map) may reference them.

`maxSpeakers` is clamped to `[1, MAX_SPEAKER_COUNT]` (`speakerDetection.json`, missing). `setMaxSpeakers` / `setEnabled` can be changed mid-meeting; `enabled = false` keeps clustering but stops emitting events.

`recluster()` (`_performRecluster`): pairwise over current centroids; merge pairs with cosine ≥ 0.65 unless they carry different profile ids or different user-set names. Keep the named one, else the one with the larger count; merged centroid is the count-weighted mean; names/profile/note ids flow to the survivor. Returns `[{ keep, remove, displayName, similarity }]` so the renderer can rewrite labels. The caller decides when to run it (not in snapshot; presumably after N new clusters or on a timer).

### 3.5 Persisting across stop/resume

`stop()` returns `getTransientState()`:

```ts
{ [speakerId]: { embedding: number[], displayName: string|null, profileId: any|null, noteId: any|null } }
```

and `start({ speakerIndexBase })` seeds `nextLiveIndex` so a resumed note continues numbering (`speaker_7`, …) instead of colliding with ids already in the stored transcript.

---

## 4. How names get attached to clusters

Three layers, lowest to highest priority:

1. **Cluster id** — `speaker_N` from either path; `you` for the mic channel. Shown as "Speaker N" / "Me" in the UI (`speakerLabel`).
2. **Saved voice profiles** — rows `{ id, display_name, embedding }` supplied by `getSpeakerProfiles()` (SQLite table, not in snapshot). Matched live by cosine ≥ 0.65 with margin ≥ 0.03; the hit copies `display_name` onto the cluster for the rest of the meeting. Cross-meeting recognition therefore needs only the 192-float embedding per person.
3. **User labelling** — `mapSpeaker(liveId, profileId, displayName, noteId)`: when the user renames "Speaker 2" to "Priya" in the UI (or picks an existing profile), the renderer calls this; the identifier records the name/profile against the cluster, future segments in that cluster are emitted with `displayName`, and `getSpeakerEmbedding(liveId)` lets the caller save the centroid as a new profile. Labelling a *past* note routes through the same call with no live session and simply returns `false`.

Names never merge clusters by themselves, and two clusters with different names (or profiles) are never merged by similarity (`_performRecluster` guards). The transcript stores the cluster id in `speaker` and the resolved name in `speakerName`; `speakerIsPlaceholder: false` marks a confirmed assignment (`applyConfirmedSpeaker`).

For Meetings Tracker, `DESIGN.md` adds a fourth source that OpenWhispr does not have: the meeting app's accessibility tree (`speaker_source: "ax"`). The rule in 3.2 of the design ("AX names override cluster labels where both exist") slots in as a layer above (2) and below (3).

---

## 5. Electron-specific pieces and their Rust equivalents

| OpenWhispr | Why it is Electron/Node-specific | Rust equivalent |
| --- | --- | --- |
| `child_process.spawn(..., { detached: true })` + `sidecarPidFile` | Node child supervision; pid file so a crashed app can reap orphans | `tokio::process::Command` with `kill_on_drop(true)`; `process_group(0)` via `CommandExt`; or skip the subprocess entirely with `sherpa-rs` |
| `process.resourcesPath/bin/…` | Electron resources dir | Tauri `app.path().resource_dir()` + `tauri-plugin-shell` sidecar (`externalBin` in `tauri.conf.json`), or `~/Library/Application Support/MeetingsTracker/models/` |
| `onnxruntime-node` `InferenceSession` for Silero VAD | N-API binding, breaks on Intel | `sherpa-rs::vad::Vad` (wraps sherpa-onnx's `SileroVadModelConfig`, same `silero_vad.onnx`), or the `ort` crate directly |
| `speakerEmbeddings.js` (missing) running CAM++ | same | `sherpa-rs::speaker_id::EmbeddingExtractor::new(model, config).compute_speaker_embedding(sample_rate, samples)` → `Vec<f32>` (192); cosine in plain Rust |
| `ffmpeg-static` to resample 24 kHz → 16 kHz | bundled ffmpeg binary | capture at 16 kHz (`cpal`, `--sample-rate 16000` on the tap) so no resample is needed; otherwise `rubato` |
| `getSafeTempDir()` temp WAVs | | `tempfile::Builder::new().prefix("mt-diarize-").suffix(".wav")`, `hound::WavWriter` for the header |
| `downloadFile` + `unbzip2-stream`/`tar` | | `reqwest` + `bzip2` + `tar` crates; or skip downloads and copy from `openwhispr/resources/bin/diarization-models/` per `DESIGN.md` 3.3 |
| Promise queue serialising `feedAudio` | single-threaded JS | one `tokio::sync::mpsc` channel into a dedicated blocking thread per stream |
| Renderer ↔ main IPC for `onSpeakerIdentified`, `mapSpeaker` | | Tauri events (`app.emit("speaker-identified", …)`) and `#[tauri::command] fn map_speaker(...)` |

---

## 6. Reuse plan for Rust

### Run unchanged as a sidecar (milestone 4, day one)

- `sherpa-onnx-diarize-darwin-arm64` + `libonnxruntime.dylib` from `openwhispr/resources/bin/`, declared as a Tauri `externalBin`. Invoke with exactly the seven arguments in section 2.3, feed it a 16 kHz mono PCM16 WAV of the system-audio buffer, parse stdout with the same regex. Default `--clustering.num-clusters=-1 --clustering.cluster-threshold=0.55 --min-duration-on=0.2 --min-duration-off=0.5`. Apply a timeout of `max(60 min, f(duration))`. This gets end-of-meeting speaker separation working in an afternoon and matches `DESIGN.md` 3.3 ("Diarization is offline").
- The three model files, copied (or symlinked on first run) from `openwhispr/resources/bin/diarization-models/` into `~/Library/Application Support/MeetingsTracker/models/`, same relative paths as section 1.2. Fall back to the URLs in section 1.2 if absent.

### Port (Rust owns these regardless of sidecar vs. in-process)

- `resolveDiarizationInput`: trivial, but Meetings Tracker always has both streams, so the rule becomes "diarize system; mic is Me" with the mic-only branch kept for in-person meetings (system never audible).
- `mergeWithTranscript` as a pure function over `Vec<Segment>` and `Vec<Cluster>`: per-segment end = next same-source segment or +2.5 s; largest overlap, else nearest-by-midpoint; renumber `speaker_NN` → `speaker_N` with an index base; mic → `"Me"`. Since the Rust transcript stores `offset_ms` and `duration_ms`, use the real duration instead of the 2.5 s guess.
- `capSpeakerClusters` (keep top-N by total duration, fold the rest into the longest).
- `splitMicEchoDuplicates` only if the mic ever picks up speaker output; with headphones it is a no-op. Port the ±6 s / 3-neighbour window; the text-overlap test needs re-implementing (`transcriptText.js` is missing).
- `LiveSpeakerIdentifier` state machine: all constants in section 3.2–3.4 transfer unchanged (512-sample windows, 0.15/0.08 hysteresis, 24 silent windows, 1.5 s min segment, 1.6 s first label, 1.0 s re-label interval, 0.65 match / 0.03 margin, ±0.75 s padding, running-mean centroids, never-reused ids, cap with forced-label-no-update). Replace onnxruntime-node with `sherpa-rs` VAD and embedding extractor. Treat the Silero probability per 512-sample window as the primitive, not sherpa's higher-level `VoiceActivityDetector` segments, so the hysteresis constants keep their meaning. (`MAX_EMBEDDING_SECONDS` and `MAX_SPEAKER_COUNT` are unknown; sensible starting values are 8 s and 8 speakers.)
- Name layering (section 4): cluster id → saved profile (cosine ≥ 0.65) → AX active-speaker name → user rename. Store profiles as `{ id, display_name, embedding: [f32; 192] }` in `meetings.sqlite`.

### Preferred end state (per `DESIGN.md` 3.3): in-process `sherpa-rs`

`sherpa-rs` exposes `diarize::Diarize::new(segmentation_model, embedding_model, DiarizeConfig { num_clusters: Some(-1), threshold: Some(0.55), min_duration_on: Some(0.2), min_duration_off: Some(0.5), .. })` and `compute(samples: Vec<f32>, progress_cb)` returning `Vec<Segment { start, end, speaker }>` — the same engine and parameters as the CLI, no WAV file, no subprocess, and the trailing-window re-run every few minutes that the design mentions becomes a function call on the in-memory ring buffer. Verify the exact field names against the `sherpa-rs` version pinned in `Cargo.toml`; this document describes the sherpa-onnx 1.13.8 semantics, which is what the Rust crate links.

### Crates

- `sherpa-rs` (diarization, Silero VAD, CAM++ embeddings; builds sherpa-onnx with cmake; enable the `static`/`download-binaries` feature that fits the build)
- `hound` (WAV read/write), `rubato` (only if any stream is not already 16 kHz)
- `tokio` + `tauri-plugin-shell` (sidecar path), `tempfile`
- `reqwest`, `bzip2`, `tar`, `sha2` (model download fallback)
- `rusqlite` (speaker profiles, bundled FTS5 already planned), `serde`/`serde_json`
- `ndarray` is unnecessary: embeddings are 192 floats and cosine similarity is a loop.
