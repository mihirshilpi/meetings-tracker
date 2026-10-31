# Transcription reference: Orukeet / Parakeet streaming through sherpa-onnx (from OpenWhispr)

Source snapshot: `/home/claude/reference/openwhispr` (Mihir's fork, 28 files). Written for the Rust + Tauri 2 "Meetings Tracker" app described in `docs/DESIGN.md` (section 3.3 Transcription). Everything below is taken from the files listed; where the snapshot is missing a dependency, that is stated explicitly rather than guessed, and anything taken from upstream sherpa-onnx rather than from the snapshot is marked **(upstream, verify)**.

Files covered

| File | Role |
| --- | --- |
| `src/helpers/parakeetWsServer.js` | The core. Spawns the sherpa-onnx WebSocket server binary with the model flags, waits for "Listening on:", health-checks it, warms it up, and implements both the offline (one-shot) and online (streaming) WebSocket clients. |
| `src/helpers/parakeetServer.js` | `ParakeetServerManager`: model-dir lookup, WAV normalisation via ffmpeg, RMS silence gate, pause-based segmentation, concurrency across segments, empty-decode retry. |
| `src/helpers/parakeet.js` | `ParakeetManager`: public API used by IPC. Pre-warm at startup, model download / extract / delete, diagnostics, `createOnlineStream`. |
| `src/helpers/parakeetModelInfo.js` | Model-type table: transducer vs Cohere Transcribe, `online` vs `offline` runtime, required files. |
| `scripts/download-sherpa-onnx.js` | Build-time script: downloads sherpa-onnx 1.13.8 release archives, extracts the three executables, swaps the arm64 ONNX Runtime slice, ad-hoc signs, writes an install marker. |
| `src/helpers/orukeetProtocol.js`, `src/helpers/orukeetStreaming.js` | **Not the local path.** These are the client for the hosted Orukeet service (`https://orukeet.gizmovoice.ai`). Documented in section 7 because the wire format (16 kHz mono PCM16) and the final-commit pattern are useful, and because `ORUKEET_MODEL = "orukeet-v0.1.0"` is the same model that is downloaded locally. |

Related files read for context: `electron-builder.json` (bundling of `sherpa-onnx-*` into `Contents/Resources/bin/`), `scripts/download-diarization-models.js` and `src/helpers/diarization.js` (confirm the `~/.cache/openwhispr/<service>-models` layout and the `sherpa-onnx-diarize-*` binary), `src/helpers/audioTapManager.js` (system audio arrives at 24 kHz PCM16 and has to be resampled to 16 kHz before it reaches sherpa).

Not present in the snapshot (gaps, each called out again where it matters):

- `src/helpers/parakeetWsResult.js` — `parseOfflineMessage()` and `createOnlineAccumulator()`; the JSON parsing of sherpa's result messages. Section 4.3 reconstructs it from the upstream sherpa-onnx result format.
- `src/models/modelRegistryData.json` — the `parakeetModels` table with `downloadUrl`, `manifestUrl`, `expectedSizeBytes`, `extractDir`, `runtime`, `modelType`, `sherpaModelType` for `orukeet-v0.1.0`. The exact model download URL is therefore **not known from the snapshot**.
- `src/helpers/modelDirUtils.js` — `getModelsDirForService("parakeet")`. The path is known from `DESIGN.md` and from the diarization script's identical pattern.
- `src/utils/serverUtils.js` — `findAvailablePort`, `resolveBinaryPath`, `gracefulStopProcess`, `getAvailableParallelism`.
- `src/helpers/parakeetCapability.js` — `PARAKEET_MINIMUM_MACOS_VERSION`, `getParakeetCapability()`, `assertParakeetSupported()`.
- `src/helpers/transcriptionTimeout.js` — `computeTranscriptionTimeoutMs`, `TRANSCRIPTION_TIMEOUT_FLOOR_MS`, `PCM16_MONO_16K_BYTES_PER_SECOND`.
- `src/helpers/parakeetSegmentation.js` — `splitAtPauses`.
- `src/utils/audioUtils.js` — `pcm16ToFloat32`.
- `src/helpers/sidecarPidFile.js`, `src/helpers/safeTempDir.js`, `scripts/lib/download-utils.js`.
- The renderer / IPC code that feeds microphone PCM into `createOnlineStream(...).sendPcm16()` during live dictation.

---

## 1. Two runtimes, two binaries

OpenWhispr runs every local NVIDIA/Cohere model through a **sherpa-onnx WebSocket server process** and talks to it over `ws://127.0.0.1:<port>`. There are two different server executables, picked by the model's `runtime` field in the registry:

| Registry `runtime` | sherpa-onnx executable (upstream name) | Shipped as (`resources/bin/`) | Used for |
| --- | --- | --- | --- |
| `"offline"` (default) | `sherpa-onnx-offline-websocket-server` | `sherpa-onnx-ws-darwin-arm64` | `parakeet-tdt-0.6b-v3` and other non-streaming models. One request = one WebSocket connection carrying the whole clip. |
| `"online"` | `sherpa-onnx-online-websocket-server` | `sherpa-onnx-online-ws-darwin-arm64` | **Orukeet v0.1.0** (cache-aware streaming transducer). One WebSocket connection = one live stream; partial results arrive while audio is still being sent. |

```js
// parakeetWsServer.js
const prefix = runtime === "online" ? "sherpa-onnx-online-ws" : "sherpa-onnx-ws";
const binaryName = process.platform === "win32" ? `${prefix}-${platformArch}.exe` : `${prefix}-${platformArch}`;
// platformArch = `${process.platform}-${process.arch}` → "darwin-arm64"
```

`getModelRuntime(modelName)` returns `"online"` only when the registry entry says `runtime: "online"`; everything else is `"offline"`. For Orukeet the code paths that matter are the **online** ones: `createOnlineStream()` for live audio and `_transcribeOnline()` for a finished clip.

A third executable, `sherpa-onnx-offline-speaker-diarization` → `sherpa-onnx-diarize-darwin-arm64`, is extracted by the same script for `diarization.js` (out of scope here).

### 1.1 Binary location

`resolveBinaryPath(name)` is in the missing `serverUtils.js`. What the snapshot shows: the download script writes to `<repo>/resources/bin/`, and `electron-builder.json` copies `resources/bin/` → `Contents/Resources/bin/` with the filter `"sherpa-onnx-*"` (so the dylibs, whose names start with `libonnxruntime`, are shipped by a separate filter entry not visible in the first 120 lines, or by the same rule set further down). `parakeet.js` `getDiagnostics()` reports `process.resourcesPath`, so the packaged lookup is `path.join(process.resourcesPath, "bin", binaryName)` and the dev lookup is `<repo>/resources/bin/<binaryName>`. Result is cached per runtime in `this.cachedBinaryPaths`.

---

## 2. Model files and model directory

### 2.1 Required files (`parakeetModelInfo.js`)

```js
const TRANSDUCER_MODEL_FILES = ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"];
const COHERE_TRANSCRIBE_MODEL_FILES = ["encoder.int8.onnx", "encoder.int8.onnx.data", "decoder.int8.onnx", "tokens.txt"];
```

Orukeet is a transducer (`modelType` absent or anything other than `"cohere-transcribe"`), so its directory must contain exactly these four files, all int8:

```
~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/
  encoder.int8.onnx      # the weights; ~670 MB per DESIGN.md (reported size = this file's size)
  decoder.int8.onnx
  joiner.int8.onnx
  tokens.txt
  download-manifest.json # optional provenance, written once after a fresh download (see 2.3)
```

`isModelDownloaded(name)` = directory exists **and** every required file exists. There is no checksum verification on load.

### 2.2 Directory resolution

`getModelsDirForService("parakeet")` lives in the missing `modelDirUtils.js`. Two independent sources fix the answer:

- `DESIGN.md` section 2: `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/`.
- `scripts/download-diarization-models.js` uses the same helper's convention explicitly: `path.join(os.homedir(), ".cache", "openwhispr", "diarization-models")`, overridable by `--output-dir` or `DIARIZATION_MODEL_DIR`.

So: `models_dir = $HOME/.cache/openwhispr/parakeet-models`, `model_dir = models_dir/<modelName>`. The model name is the directory name, and `orukeet-v0.1.0` is exactly the `ORUKEET_MODEL` constant in `orukeetProtocol.js`.

### 2.3 Download / install flow (`parakeet.js`, for reference; Meetings Tracker will copy or symlink instead)

- Archive is `<modelsDir>/<modelName>.tar.bz2`, fetched from `modelRegistryData.parakeetModels[name].downloadUrl` with a 600 000 ms timeout. **URL not in snapshot.**
- Disk check: needs `size * 2.5` bytes free.
- A leftover archive ≥ 90 % of the expected size is reused; smaller leftovers are deleted.
- Extraction into `<modelsDir>/temp-extract-<modelName>/` with system `tar -xjf` first, falling back to `unbzip2-stream` + `tar` (npm). Up to 2 attempts; on the second failure the archive is deleted (`code: "EXTRACTION_FAILED"`).
- The extracted `<extractDir>` subfolder (registry field) is renamed to `<modelsDir>/<modelName>`; if it is not there, the first subdirectory containing all required files is used.
- After install, the server is pre-warmed only if nothing is already running/starting.
- Optional manifest: one GET of `manifestUrl` (3 s timeout, `cache: "no-store"`); accepted only if `manifest.archive` equals the archive basename, `manifest.extract_dir` equals the registry `extractDir`, `archive_bytes` equals `expectedSizeBytes` (when known), and `archive_sha256` is 64 hex chars; then written as `download-manifest.json` with `flag: "wx"` (never overwrite).

---

## 3. Launching the online server

### 3.1 Exact command line for Orukeet

Built in `_doStart()`:

```js
const args = [
  `--tokens=${modelDir}/tokens.txt`,
  `--encoder=${modelDir}/encoder.int8.onnx`,
  `--decoder=${modelDir}/decoder.int8.onnx`,
  `--joiner=${modelDir}/joiner.int8.onnx`,
  // (--model-type is only added for runtime === "offline" and only when the registry
  //  says sherpaModelType === "nemo_transducer"; never for the online server)
  `--port=${port}`,
  `--num-threads=${INTRA_OP_THREADS}`,  // max(1, min(4, floor(cpus * 0.75)))
  "--num-work-threads=2",
  "--loop-interval-ms=2",
  "--end-tail-padding=0.6",
  "--warm-up=0",
];
```

Concretely on an 8-core M-series Mac (`INTRA_OP_THREADS = min(4, floor(8*0.75)) = 4`):

```
sherpa-onnx-online-ws-darwin-arm64 \
  --tokens=/Users/mihir/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/tokens.txt \
  --encoder=/Users/mihir/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/encoder.int8.onnx \
  --decoder=/Users/mihir/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/decoder.int8.onnx \
  --joiner=/Users/mihir/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/joiner.int8.onnx \
  --port=6006 --num-threads=4 --num-work-threads=2 --loop-interval-ms=2 \
  --end-tail-padding=0.6 --warm-up=0
```

Why each flag (from the comments in the file):

| Flag | Value | Reason |
| --- | --- | --- |
| `--num-threads` | `max(1, min(4, floor(0.75 * cpus)))` | ONNX Runtime intra-op threads for one decode. "The cap of four dates from #1131." |
| `--num-work-threads` | `2` | sherpa's decode worker pool; "only spreads across concurrent streams" (upstream default 3). |
| `--loop-interval-ms` | `2` | Decode-loop tick. "Default 10ms decode-loop tick adds idle time to faster-than-realtime decode." |
| `--end-tail-padding` | `0.6` (seconds) | Zeros appended when the client sends `Done`. "Must cover the model's 560ms chunk so the flush decodes the final words." (upstream default 0.8). This tells us Orukeet's encoder chunk is **560 ms**. |
| `--warm-up` | `0` | "Nonzero --warm-up aborts startup for non-zipformer2 models; `_warmUp()` covers it app-side." |

Flags **not** passed, so upstream defaults apply **(upstream, verify)**: `--provider=cpu` (no CoreML), `--decoding-method=greedy_search`, `--max-active-paths=4`, `--enable-endpoint=true`, `--rule1-min-trailing-silence=2.4`, `--rule2-min-trailing-silence=1.2`, `--rule3-min-utterance-length=20`, `--max-batch-size=5`, `--num-io-threads=1`, `--sample-rate=16000`, `--feat-dim=80`. The sample rate is not configurable from OpenWhispr's side; everything is 16 kHz.

The model type (NeMo cache-aware streaming transducer vs. zipformer etc.) is read by sherpa from the encoder's ONNX metadata, not from a flag; that is why `--model-type` is only used for the offline server.

Offline server, for comparison (used for `parakeet-tdt-0.6b-v3`): same four model flags, plus `--model-type=nemo_transducer` when the registry says so, `--port`, `--num-threads=<INTRA_OP_THREADS>`, `--num-work-threads=3`.

Cohere Transcribe variant: `--cohere-transcribe-encoder=`, `--cohere-transcribe-decoder=`, `--cohere-transcribe-language=<en|...>` instead of encoder/decoder/joiner (offline only; not relevant to Orukeet).

### 3.2 Port selection

```js
const PORT_RANGE_START = 6006;
const PORT_RANGE_END = 6029;
this.port = await findAvailablePort(PORT_RANGE_START, PORT_RANGE_END);
```

`findAvailablePort` (missing `serverUtils.js`) scans 6006..6029 for a free TCP port on 127.0.0.1. The server only listens on loopback from the client's perspective (`ws://127.0.0.1:${port}`); whether the binary binds `0.0.0.0` is upstream behaviour **(upstream, verify)** — sherpa's server binds all interfaces by default, so a Rust port should keep the loopback-only firewall assumption in mind or prefer in-process `sherpa-rs`.

### 3.3 Spawn options and readiness

```js
const child = spawn(wsBinary, args, {
  stdio: ["ignore", "pipe", "pipe"],
  windowsHide: true,
  cwd: getSafeTempDir(),
  detached: process.platform !== "win32",
});
sidecarPidFile.write("parakeet", child.pid);
```

- stdin ignored; stdout only logged; **stderr is the readiness channel**: ready when any stderr chunk contains `"Listening on:"`.
- `STARTUP_TIMEOUT_MS = 60000`. On timeout or early exit the error is `parakeet-ws process died during startup: <first 200 chars of stderr | exit code: N>`.
- `detached: true` on macOS puts the server in its own process group so it survives a crashing parent; the PID file (`sidecarPidFile`, missing) is how the next app launch kills orphans. A Rust port can simply not detach and use `kill_on_drop`.
- After ready: `_startHealthCheck()` (section 6) and `_warmUp()`: a 1-second buffer of float32 zeros (`Buffer.alloc(16000 * 4)`) is pushed through `transcribe()`, i.e. through a full online stream + `Done`, so the first real utterance does not pay the first-inference cost. Failure is logged and ignored.

### 3.4 Start serialisation

`start(modelName, modelDir, runtime, language)` keeps one `startupPromise`. Concurrent callers for the same model join it; callers for a different model wait for it, then `stop()` the running server and start the new one. `ready && modelName === same && language === same` returns immediately. `startServer()` is called before every `createOnlineStream()` and every `transcribe()`, so a dead server is respawned lazily on next use (there is no watchdog-driven restart).

---

## 4. WebSocket wire protocol (online server)

Client: `new WebSocket("ws://127.0.0.1:" + port)` using the `ws` npm package, defaults (permessage-deflate on, no subprotocol, no auth).

### 4.1 Client → server

| Frame | Content | Meaning |
| --- | --- | --- |
| **binary** | raw **float32 little-endian** mono samples at **16 000 Hz**, any length, no header | Audio for this stream. Server calls `AcceptWaveform(16000, samples, n)` **(upstream, verify)**. |
| **text** `Done` | exact string, no JSON | End of input. Server appends `end-tail-padding` seconds of zeros, calls `InputFinished()`, drains, then replies `Done!` and closes. |

OpenWhispr's two producers:

```js
// Live mic: renderer sends PCM16 chunks; main converts and forwards.
sendPcm16: (pcmBuffer) => sendFloat32(pcm16ToFloat32(pcmBuffer))   // int16 / 32768 → f32 (audioUtils.js missing; standard scaling)

// Finished clip: 0.5 s frames.
const ONLINE_CHUNK_BYTES = 8000 * 4;  // 8000 samples = 500 ms = 32 000 bytes per frame
for (let offset = 0; offset < samplesBuffer.length; offset += ONLINE_CHUNK_BYTES)
  stream.sendFloat32(samplesBuffer.subarray(offset, offset + ONLINE_CHUNK_BYTES));
```

Chunks sent before the socket is open are queued in `pendingChunks` and flushed on `open`; if `finish()` was called before `open`, `Done` is sent right after the flush. A chunk arriving after `finish()` is dropped and marks the result `truncated`.

There is **no per-stream sample-rate header** in the online protocol (unlike the offline one), so the client must already be at 16 kHz. The system-audio tap emits 24 kHz PCM16 (`audioTapManager.js`: `DEFAULT_SAMPLE_RATE = 24000`), which means a resampler sits between the tap and sherpa somewhere in the missing renderer code; in Meetings Tracker, run the tap with `--sample-rate 16000` instead.

### 4.2 Server → client

| Frame | Content |
| --- | --- |
| **text** JSON | One `OnlineRecognizerResult` per decode tick in which the stream had new frames. |
| **text** `Done!` | Sent after the client's `Done` once the stream is drained. OpenWhispr closes the socket on receipt (`serverDone = true; ws.close()`). |

Result JSON **(upstream `OnlineRecognizerResult::AsJsonString()`, verify against the 1.13.8 binary)**:

```json
{
  "text": " so the next item",
  "tokens": [" so", " the", " next", " item"],
  "timestamps": [0.32, 0.56, 0.88, 1.20],
  "ys_probs": [-0.1, -0.2, -0.05, -0.3],
  "lm_probs": [],
  "context_scores": [],
  "segment": 3,
  "start_time": 41.28,
  "is_final": false
}
```

- `text` / `tokens` / `timestamps` describe **only the current segment** (text since the last endpoint reset). `timestamps` are seconds relative to the segment start; `start_time` is the segment's start in seconds since the stream began; `segment` is a 0-based counter.
- `is_final: true` is set when sherpa's endpoint detector fires (rules 1–3 above) or when the stream is drained after `Done`; the server then `Reset()`s the stream, so the next message has `segment + 1`, a new `start_time` and empty text. Repeated messages with identical text are normal (one per tick).
- There is no word-level JSON beyond tokens; punctuation/casing is whatever the model emits.

### 4.3 Accumulating the transcript (reconstructing the missing `parakeetWsResult.js`)

`createOnlineAccumulator()` returns `{ push(message) → fullText, text() }`. From how it is used (`results.push(message)` returns the whole transcript so far, `onUpdate(text)` fires only when that string changes), its behaviour must be:

1. `JSON.parse` the message; ignore if it has no string `text`.
2. Keep a map `segment → text`; on each message set `map[segment] = text.trim()`.
3. `text()` = non-empty segment texts in ascending `segment` order joined with a single space.

`parseOfflineMessage(result)` for the offline server pulls `.text` out of the single JSON reply (the offline result has `text`, `tokens`, `timestamps`, `lang`, `emotion`, `event` fields upstream).

For Meetings Tracker each `is_final` message is the natural **segment boundary** for `transcript.jsonl` (`offset_ms = start_time * 1000` plus the stream's own start offset; `duration_ms` from the last timestamp or the next segment's `start_time`).

### 4.4 Finishing a live stream (`finish()`)

```js
finish({ idleTimeoutMs }) → Promise<{ text, truncated }>
```

- Sends `Done` (immediately if open, else on `open`).
- Arms an idle timer: `ONLINE_FINISH_IDLE_TIMEOUT_MS = 10000` by default; `_transcribeOnline` uses `max(10000, audioSeconds * 500)`. Every server message re-arms it. Expiry marks `truncated = true`, closes the socket and resolves with what was accumulated.
- Normal completion: `Done!` → client closes → `close` handler → `settle()` resolves `{ text: results.text(), truncated }`.
- `close` without `Done!` and without `abort()` → `truncated = true` and `onError(new Error("connection closed before transcription completed"))`.
- `abort()` → closes socket, resolves immediately with whatever text exists, no error.

Hard cap when blasting a clip: `max(TRANSCRIPTION_TIMEOUT_FLOOR_MS, audioSeconds * 2000)` (`ONLINE_TIMEOUT_PER_AUDIO_SECOND_MS = 2000`; floor constant is in the missing `transcriptionTimeout.js`). On expiry the stream is aborted and the call rejects with `parakeet-ws transcription timed out`.

### 4.5 Offline server protocol (for completeness)

```
client → server, one binary frame:  [int32 LE sample_rate][int32 LE num_audio_bytes][float32 LE samples ...]
server → client, one text frame:    JSON result
client → server, text "Done"        (sent on receipt of the result; server then closes)
```

"The offline server always sends one result message (even for silence), so closing without one means the server died." Timeout = `computeTranscriptionTimeoutMs(seconds)` (missing module).

---

## 5. Concurrency model

- **Server side**: the online server accepts any number of WebSocket connections; each connection is one `OnlineStream`. Its decode loop runs every `--loop-interval-ms` and batches up to `--max-batch-size` (default 5) ready streams per pass across `--num-work-threads` (OpenWhispr: 2) **(upstream, verify)**. Nothing in OpenWhispr limits connections.
- **OpenWhispr client side**: dictation is a single stream, so `maxConcurrentDecodes` is `1` for the online runtime (`parakeetWsServer.js`: "The online runtime is a single stream and takes segments in order."). For the offline runtime it is `OFFLINE_DECODE_CONCURRENCY = max(1, min(3, floor(cpus / INTRA_OP_THREADS)))` and `mapWithConcurrency` in `parakeetServer.js` fans independent segments across the server's 3 work threads. CPU budget rule: `work_threads * intra_op_threads <= cores`.
- **One server per model**: `start()` stops the running server if a different model (or Cohere language) is requested. There is never more than one sherpa process.
- For Meetings Tracker with two live sources (mic + system audio): open **two WebSocket connections** to the same server and set `--num-work-threads=2`, `--num-threads` so that `2 * num_threads <= cores` (e.g. 3 on an 8-core, 4 on a 10/12-core). Both streams decode in the same loop tick.

---

## 6. Error handling and restart

| Situation | What OpenWhispr does |
| --- | --- |
| Binary missing | `start()` throws `sherpa-onnx <runtime> WS server binary not found`; `startServer()` returns `{ success: false, reason }`. |
| Model dir missing | `Model directory not found: <dir>`. |
| No `Listening on:` within 60 s / exits early | `parakeet-ws process died during startup: <stderr[0..200] or exit code>`; `ready = false`, `process` cleared by the `close` handler. |
| Process dies later | `child.on("close")` sets `ready = false`, `process = null`, clears the PID file (only if it is still the current child; "A superseded child must not clobber the state of its replacement"). A `HEALTH_CHECK_INTERVAL_MS = 5000` timer also probes `process.kill(pid, 0)` and flips `ready = false`. **No automatic respawn**; the next `startServer()` (called before every stream/transcribe) respawns because `ready` is false. |
| Stream opened while not ready | `createOnlineStream()` throws `parakeet-ws server is not running`. |
| Socket closes mid-stream | `truncated = true`, `onError(...)`; accumulated text is still returned. |
| Server silent after `Done` | Idle timer (10 s or 0.5 s per audio second) → `truncated` result with a `warn` log. |
| Empty text for audible audio (offline path) | `parakeetServer.js` RMS gate `SILENCE_RMS_THRESHOLD = 0.001` on float32 samples; if audio is above it and the decode returns `""`, retry once (issues #1435). |
| Result shaping (`parseParakeetResult`) | `!text && truncated` → `{ success: false, error: "invalid_response" }`; `!text` → `{ success: false, code: "NO_SPEECH_DETECTED" }`; `truncated` with text → `{ success: true, text, warning: "truncated" }`. |
| Stop | `gracefulStopProcess(process)` (missing; by name: SIGTERM, wait, SIGKILL) then reset `port/modelName/modelDir/runtime/language`. |
| App start | `initializeAtStartup()` pre-warms the configured model when the provider is `nvidia` or `cohere`, the model is downloaded and the capability gate passes; failure is a `warn` ("will start on first use"). `cleanupStaleDownloads(modelsDir)` removes temp-extract leftovers. |
| Platform gate | `getParakeetCapability()` / `PARAKEET_MINIMUM_MACOS_VERSION` (missing file). The download script enforces that `libonnxruntime.dylib`'s `minos` for both `x86_64` and `arm64` (read with `xcrun vtool -show-build`) is ≤ that constant. On macOS 14+ Apple Silicon this gate is irrelevant. |

Timing constants in one place:

| Constant | Value |
| --- | --- |
| `PORT_RANGE_START..END` | 6006..6029 |
| `STARTUP_TIMEOUT_MS` | 60 000 |
| `HEALTH_CHECK_INTERVAL_MS` | 5 000 |
| `ONLINE_CHUNK_BYTES` | 32 000 (8000 f32 samples, 0.5 s) |
| `FLOAT32_BYTES_PER_SECOND` | 64 000 |
| `ONLINE_TIMEOUT_PER_AUDIO_SECOND_MS` | 2 000 |
| `ONLINE_FINISH_IDLE_TIMEOUT_MS` | 10 000 |
| `ONLINE_END_TAIL_PADDING_S` | 0.6 |
| `INTRA_OP_THREADS` | `max(1, min(4, floor(0.75 * cpus)))` |
| `OFFLINE_WORK_THREADS` | 3 |
| `ONLINE_MAX_SEGMENT_SECONDS` | 600 (clip splitting cap for online models; "arbitrarily long audio in one stream") |
| `MAX_SEGMENT_SECONDS` (offline) | 15; Cohere 30 |
| `SILENCE_RMS_THRESHOLD` | 0.001 (float32) |
| Warm-up | 1 s of zeros |

---

## 7. The hosted Orukeet client (`orukeetStreaming.js`), for the patterns only

Not used locally, but it fixes the audio contract the model was trained/served with and has a clean "commit and wait for final" design:

- URL: `wss://orukeet.gizmovoice.ai/v1/audio/transcriptions/stream` (or `/v1/pipeline/stream`); subprotocols `["orukeet.pcm.v1", "auth.<clientToken>"]` or header `Authorization: Bearer <apiKey>`; `perMessageDeflate: false`, `maxPayload: 2 MiB`.
- Server `ready` must say `sample_rate: 16000, encoding: "pcm_s16le", channels: 1, max_seconds ≤ 600`. `BYTES_PER_SECOND = 32000` (PCM16 mono 16 kHz).
- Client → server: binary frames of PCM16 (even byte count enforced), then JSON `{"type":"commit"}`; keepalive `{"type":"ping"}` every 15 s; WebSocket pings for liveness (`livenessMs` 8 000 managed).
- Server → client JSON: `{"type":"ready",...}`, `{"type":"language","language":"en","language_confidence":0.97,...}`, `{"type":"transcript","text":...}` (pipeline only, pre-cleanup), `{"type":"final","text":...,"model":"orukeet-v0.1.0","inference_ms":..,"server_ms":..,"queue_ms":..}`, `{"type":"error","code":"capacity","retry_after_ms":..}`.
- Final wait: `MAX_FINAL_WAIT_MS = 30000` cap, managed `5000 + audioSeconds * 100`.

The local sherpa path replaces all of this; nothing here is needed for Meetings Tracker beyond confirming 16 kHz mono.

---

## 8. sherpa-onnx version, download, and the dylibs

From `scripts/download-sherpa-onnx.js`:

```js
const SHERPA_ONNX_VERSION = "1.13.8";
const GITHUB_RELEASE_URL = `https://github.com/k2-fsa/sherpa-onnx/releases/download/v${SHERPA_ONNX_VERSION}`;
// darwin-arm64 and darwin-x64 both use:
archiveName: "sherpa-onnx-v1.13.8-osx-universal2-shared-no-tts.tar.bz2"
```

Full URL: `https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.13.8/sherpa-onnx-v1.13.8-osx-universal2-shared-no-tts.tar.bz2`

The `-no-tts` build is chosen so nothing links espeak-ng (GPL-3.0). From the archive the script copies:

| Archive path | Output in `resources/bin/` |
| --- | --- |
| `sherpa-onnx-offline-websocket-server` | `sherpa-onnx-ws-darwin-arm64` |
| `sherpa-onnx-online-websocket-server` | `sherpa-onnx-online-ws-darwin-arm64` |
| `sherpa-onnx-offline-speaker-diarization` | `sherpa-onnx-diarize-darwin-arm64` |
| `*.dylib` matching `/^(lib)?onnxruntime/` | `libonnxruntime.dylib`, `libonnxruntime.<ver>.dylib` |

Key facts about the shared libraries:

- "The executables link only ONNX Runtime; the archive's sherpa-onnx C/C++ API libraries are for embedding sherpa-onnx and nothing in the app loads them." So the only runtime dependency is **`libonnxruntime.dylib`**, placed in the **same directory** as the executables (the binaries' rpath resolves it from beside the executable; confirm with `otool -L` / `otool -l | grep -A2 LC_RPATH` on the shipped binary).
- Versioned/unversioned handling: `libonnxruntime.dylib` becomes a **symlink** to `libonnxruntime.<x.y.z>.dylib` (pattern `/^(lib.+?)\.(\d+\.\d+\.\d+)\.(dylib|so|dll)$/`) "saves ~71MB".
- **arm64 slice swap**: the universal2 ORT in sherpa's archive "runs INT8 models ~3x slower" than the arm64-only build, so on a macOS host the script downloads `https://github.com/csukuangfj/onnxruntime-libs/releases/download/v1.28.2/onnxruntime-osx-arm64-1.28.2.zip` (sha256 `d9e5c0c79929e201f5b8eb095e6809a91ce78be9866a1bca0dfab7e20b40ae40`), `lipo -thin x86_64` the original, `lipo -create` with the arm64 1.28.2 slice, and records `onnxRuntime: "arm64-1.28.2"` in the marker. Net effect: the arm64 ORT used at runtime is **1.28.2**. For an arm64-only Rust app, just ship the arm64 1.28.2 dylib directly (or let `sherpa-rs` build/link its own ORT).
- **Code signing**: every copied executable and dylib gets `codesign --force --sign - <file>` ("Upstream 1.13.4 ships an invalid arm64 signature on libonnxruntime; dyld SIGKILLs unsigned loads"). In a Tauri bundle the sidecars are re-signed with the app identity at bundle time; the dylib must be signed too and must be inside the bundle (`Contents/MacOS/` next to the sidecar, or `Contents/Frameworks/` with a matching rpath).
- Install marker `resources/bin/.sherpa-onnx-darwin-arm64.json`: `{ version: "1.13.8", archive, libraries: [...], onnxRuntime: "arm64-1.28.2" }`; a marker mismatch forces re-extraction.
- The script also deletes the pre-WS-server CLI binary `sherpa-onnx-darwin-arm64` if present.

Diarization models (for `mt-transcribe`'s offline pass; same release host):

- `https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2` → `sherpa-onnx-pyannote-segmentation-3-0/model.onnx`
- `https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` (note upstream's "recongition" typo in the tag)
- `https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx`
- Default dir `~/.cache/openwhispr/diarization-models`, or bundled `Contents/Resources/bin/diarization-models/`.

---

## 9. Electron-specific pieces and their Rust equivalents

| Electron / Node piece | Where | Rust equivalent |
| --- | --- | --- |
| `child_process.spawn(..., { detached: true, stdio: ["ignore","pipe","pipe"] })` + PID file for orphan cleanup | `parakeetWsServer.js` | `tokio::process::Command` with `.kill_on_drop(true)` (no detach, so no orphans), or Tauri `tauri_plugin_shell::ShellExt::sidecar("sherpa-onnx-online-ws")`. Readiness = read stderr lines until one contains `Listening on:`. |
| `process.resourcesPath` for binary lookup | `parakeet.js`, `resolveBinaryPath` | Tauri `externalBin` in `tauri.conf.json` (`"externalBin": ["binaries/sherpa-onnx-online-ws"]`, file named `sherpa-onnx-online-ws-aarch64-apple-darwin`), resolved via `app.shell().sidecar(..)`. |
| `ws` npm WebSocket client | `parakeetWsServer.js` | `tokio-tungstenite` (binary frames = `Message::Binary(Vec<u8>)` of f32 LE; `Message::Text("Done")`). |
| `process.kill(pid, 0)` health probe every 5 s | `_startHealthCheck` | `child.try_wait()` or `nix::sys::signal::kill(pid, None)`; or just await the child exit in a task. |
| `findAvailablePort(6006, 6029)` | `serverUtils.js` (missing) | `std::net::TcpListener::bind(("127.0.0.1", p))` loop, or `portpicker`. Unnecessary with in-process `sherpa-rs`. |
| `os.homedir()/.cache/openwhispr/...` | `modelDirUtils.js` (missing), diarization script | `dirs::home_dir()`; target dir per `DESIGN.md` is `~/Library/Application Support/MeetingsTracker/models/`, with first-run copy/symlink from the OpenWhispr cache. |
| `pcm16ToFloat32` | `audioUtils.js` (missing) | `i16::from_le_bytes(..) as f32 / 32768.0`. |
| ffmpeg WAV normalisation (`_ensureWav`) | `parakeetServer.js` | Not needed for live PCM. For file import use `symphonia` + `rubato`. |
| Renderer → main IPC carrying PCM16 chunks | missing renderer code | Tauri commands/channels are not needed: audio stays entirely in Rust (`cpal` + tap sidecar → recognizer). |
| `performance.now()` timers, `setTimeout` idle/cap timers | both | `tokio::time::{timeout, sleep, Instant}`. |
| `codesign --force --sign -` at build time | download script | Tauri bundler signs `externalBin`; sign the dylib yourself in a `beforeBundleCommand` or include it as a resource with `codesign`. |

---

## 10. Reuse plan for Rust

### Run unchanged as a sidecar (fastest path to milestone 2)

- `sherpa-onnx-online-websocket-server` from the 1.13.8 `osx-universal2-shared-no-tts` archive (or an arm64-only build), plus `libonnxruntime.dylib` (arm64 1.28.2 slice) beside it, both ad-hoc or identity signed. Launch with exactly the command in 3.1, substituting the Meetings Tracker model dir and `--num-threads=3 --num-work-threads=2` for two concurrent streams.
- `sherpa-onnx-offline-speaker-diarization` for the end-of-meeting diarization pass (same archive; flags documented in `diarization.js`, out of scope here).
- Protocol to implement in Rust (section 4): open one `ws://127.0.0.1:<port>` connection per audio source, send f32 LE 16 kHz frames (any size; 100 ms = 6 400 bytes from the tap's chunking is fine), parse JSON results, treat `is_final` as a segment boundary, send `Done` at meeting end, wait for `Done!` with a 10 s idle timer.

### Port (what the Rust code owns regardless of sidecar vs. in-process)

- Server supervisor: spawn, stderr `Listening on:` readiness with 60 s timeout, lazy respawn on next use when the child has exited, SIGTERM-then-SIGKILL stop, warm-up with 1 s of zeros.
- Segment accumulator (4.3) producing `transcript.jsonl` rows: `offset_ms = source_start_ms + start_time*1000`, `duration_ms` from the last token timestamp, `text`, `words` from `tokens`+`timestamps`.
- Truncation/idle/cap timers and the `truncated` flag semantics, so a dead server never silently drops the tail of a meeting.
- RMS gate (`0.001` on f32) before sending to the recognizer, or Silero VAD as `DESIGN.md` plans.
- Model discovery: check the four int8 files exist; offer copy/symlink from `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/`.

### Preferred end state (per `DESIGN.md` 3.3): in-process `sherpa-rs`

Replace the sidecar with `sherpa_rs::transducer`/online recognizer bindings: create one `OnlineRecognizer` with `encoder/decoder/joiner/tokens` paths, `num_threads`, `decoding_method = "greedy_search"`, endpoint rules as above, then one `OnlineStream` per source; call `accept_waveform(16000, &[f32])`, `decode()` while `is_ready()`, `get_result()`, `is_endpoint()` → `reset()`. This removes the port scan, the WebSocket hop, the readiness parsing and the orphan problem, and gives the same `text/tokens/timestamps/is_final` data directly. Keep `--end-tail-padding`'s intent by pushing 0.6 s of zeros and calling `input_finished()` at stop. Note `sherpa-rs-sys` compiles sherpa-onnx with cmake and links ONNX Runtime; expect a long first build and make sure the ORT it fetches is arm64 (the 3x slowdown in section 8 was a universal2 slice problem).

### Crates

| Purpose | Crate |
| --- | --- |
| In-process recognizer | `sherpa-rs` (+ `sherpa-rs-sys`; check the `download-binaries` feature and which ORT it pins) |
| Sidecar process management | `tokio` (`process`, `io`, `time`), `tauri-plugin-shell` for `externalBin` |
| WebSocket client to the sidecar | `tokio-tungstenite`, `futures-util` |
| JSON results | `serde`, `serde_json` |
| Resampling 24 kHz → 16 kHz if the tap stays at 24 kHz | `rubato` |
| Audio file import (optional) | `symphonia`, `hound` |
| Paths | `dirs`, `directories` |
| Port probing (sidecar only) | `std::net::TcpListener` or `portpicker` |
| Signals / PID probe (sidecar only) | `nix` |
| Errors | `thiserror`, `anyhow` |
