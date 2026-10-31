# Packaging and native binary inventory (from OpenWhispr)

Reference notes for Meetings Tracker (Rust + Tauri 2, macOS 14+ arm64). Source of truth: Mihir's OpenWhispr fork, snapshot at `/home/claude/reference/openwhispr`. The snapshot is partial; items that live in files not present in the snapshot are marked **[not in snapshot]** and should be checked against the full repo at `~/Documents/GitHub/dev-agent-workspace/openwhispr` on Mihir's Mac.

Files read: `electron-builder.json`, `scripts/download-sherpa-onnx.js`, `scripts/download-diarization-models.js`, `scripts/download-whisper-vad-model.js`, `src/helpers/{audioTapManager,diarization,parakeetServer,parakeetWsServer}.js`, `resources/*.swift`.

---

## 1. Binary inventory

Everything OpenWhispr ships lives in `resources/bin/` in the repo and is copied verbatim to `<App>.app/Contents/Resources/bin/` at package time (see section 3). On Mihir's Mac the already-built set is at:

```
/Users/mihirshilpi/Documents/GitHub/dev-agent-workspace/openwhispr/resources/bin/
```

| File | What it is | Origin | Needed by Meetings Tracker? |
| --- | --- | --- | --- |
| `sherpa-onnx-online-ws-darwin-arm64` | sherpa-onnx `sherpa-onnx-online-websocket-server` v1.13.8 (streaming transducer ASR over WebSocket) | k2-fsa release tarball, renamed | Yes, day-one sidecar for Orukeet streaming until `sherpa-rs` is wired in |
| `sherpa-onnx-ws-darwin-arm64` | sherpa-onnx `sherpa-onnx-offline-websocket-server` v1.13.8 (batch ASR) | same tarball | Optional (batch re-transcription) |
| `sherpa-onnx-diarize-darwin-arm64` | sherpa-onnx `sherpa-onnx-offline-speaker-diarization` v1.13.8 | same tarball | Yes, meeting-end diarization pass |
| `libonnxruntime.dylib` (+ versioned `libonnxruntime.1.x.y.dylib`, see 2.2) | ONNX Runtime shared lib the three sherpa executables dlopen; arm64 slice is **1.28.2** from csukuangfj/onnxruntime-libs, x86_64 slice from the sherpa universal2 archive | lipo'd by the download script | Yes, must sit next to the sherpa binaries |
| `diarization-models/` | `sherpa-onnx-pyannote-segmentation-3-0/model.onnx`, `3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx`, `silero_vad.onnx` | k2-fsa model releases | Yes, copy into `~/Library/Application Support/MeetingsTracker/models/` |
| `whisper-server-darwin-arm64` | whisper.cpp HTTP server (design doc says whisper.cpp 0.0.10) | **[not in snapshot]** download script not present | Optional second engine; no ggml model downloaded yet |
| `whisper-vad/ggml-silero-v5.1.2.bin` | Silero VAD in ggml format for whisper.cpp | `scripts/download-whisper-vad-model.js` | Only if whisper engine is used |
| `macos-audio-tap` | Swift, CoreAudio process tap -> 16-bit PCM on stdout | `resources/macos-audio-tap.swift` compiled with swiftc | Yes, day-one sidecar for system audio |
| `macos-screen-keyframes` | Swift, ScreenCaptureKit keyframe grabber -> JPEGs + JSON events | `resources/macos-screen-keyframes.swift` | Yes, day-one sidecar for screen snapshots |
| `macos-mic-listener` | Swift, CoreAudio process-object watcher reporting which PIDs use the mic | `resources/macos-mic-listener.swift` | Maybe: meeting auto-detect ("Zoom started using the mic") |
| `macos-window-bounds` | Swift, CGWindowList reporter for the System Settings window (onboarding overlay) | `resources/macos-window-bounds.swift` | No (UI nicety only) |

Not needed from the filter list in `electron-builder.json`: `llama-server-*`, `yt-dlp-*`, `qdrant-*`, `all-MiniLM-L6-v2/`, `macos-globe-listener`, `macos-fast-paste`, `macos-calendar-listener`, `macos-text-monitor`, `macos-media-remote`, `MediaRemoteAdapter.framework`, `meeting-aec-helper-*`, all `linux-*`/`windows-*`.

### 1.1 Naming convention

OpenWhispr renames upstream executables to `<role>-<process.platform>-<process.arch>`, so Node can pick them with:

```js
const platformArch = `${process.platform}-${process.arch}`;   // "darwin-arm64"
const prefix = runtime === "online" ? "sherpa-onnx-online-ws" : "sherpa-onnx-ws";
const binaryName = `${prefix}-${platformArch}`;              // + ".exe" on win32
```

Tauri's sidecar convention is different: `binaries/<name>-aarch64-apple-darwin`. See section 7.

### 1.2 Architecture check

`audioTapManager.js` validates the Mach-O header before spawning (prevents the "exec format" confusion on Rosetta):

```js
const ARCH_CPU_TYPE = { arm64: 0x0100000c, x64: 0x01000007 };
// read 8 bytes at offset 0
if (header.readUInt32LE(0) !== 0xfeedfacf) -> "not a valid 64-bit Mach-O"
cpuType = header.readInt32LE(4); must equal ARCH_CPU_TYPE[process.arch]
```

Also `chmod 0o755` if the file lacks the execute bit (zip extraction strips it).

---

## 2. sherpa-onnx download pipeline (`scripts/download-sherpa-onnx.js`)

### 2.1 Versions and URLs

```
SHERPA_ONNX_VERSION = "1.13.8"
GITHUB_RELEASE_URL  = https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.13.8
archive (darwin-arm64 and darwin-x64, same file):
  sherpa-onnx-v1.13.8-osx-universal2-shared-no-tts.tar.bz2
full URL:
  https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.13.8/sherpa-onnx-v1.13.8-osx-universal2-shared-no-tts.tar.bz2
```

Why `-no-tts`: built with `SHERPA_ONNX_ENABLE_TTS=OFF`, so nothing links espeak-ng (GPL-3.0). ASR and diarization executables are identical to the TTS build.

Executables pulled out of the archive (found by name anywhere in the extracted tree, `findBinaryInDir`):

| upstream name in archive | output name |
| --- | --- |
| `sherpa-onnx-offline-websocket-server` | `sherpa-onnx-ws-darwin-arm64` |
| `sherpa-onnx-online-websocket-server` | `sherpa-onnx-online-ws-darwin-arm64` |
| `sherpa-onnx-offline-speaker-diarization` | `sherpa-onnx-diarize-darwin-arm64` |

Shared libraries: glob `*.dylib`, then keep only those matching `/^(lib)?onnxruntime/`. The sherpa C/C++ API libs (`libsherpa-onnx-c-api.dylib` etc.) are deliberately **not** shipped: "The executables link only ONNX Runtime".

Other platforms, for completeness: `sherpa-onnx-v1.13.8-win-x64-shared-MD-Release-no-tts.tar.bz2`, `sherpa-onnx-v1.13.8-linux-x64-shared-no-tts.tar.bz2`.

### 2.2 The arm64 ONNX Runtime swap (important for speed)

The universal2 archive's arm64 slice of `libonnxruntime.dylib` runs INT8 models about 3x slower than the arm64-only build of the same version. The script replaces the slice:

```
url    = https://github.com/csukuangfj/onnxruntime-libs/releases/download/v1.28.2/onnxruntime-osx-arm64-1.28.2.zip
sha256 = d9e5c0c79929e201f5b8eb095e6809a91ce78be9866a1bca0dfab7e20b40ae40
```

Steps (macOS host only, needs Xcode CLT):

```sh
unzip -q -o onnxruntime-osx-arm64-1.28.2.zip -d extract/
lipo -thin x86_64 libonnxruntime.dylib -output libonnxruntime.dylib.x86_64
lipo -create libonnxruntime.dylib.x86_64 extract/.../libonnxruntime.dylib -output libonnxruntime.dylib
codesign --force --sign - libonnxruntime.dylib     # ad hoc, see 2.3
```

For an arm64-only app you can skip lipo and just use the arm64 1.28.2 dylib directly. The script also replaces the unversioned name with a symlink to the versioned one when one exists (`libonnxruntime.dylib -> libonnxruntime.1.x.y.dylib`, regex `^(lib.+?)\.(\d+\.\d+\.\d+)\.(dylib|so|dll)$`); check which file is the real one on Mihir's disk before copying, since a bare `cp` of a symlink gives you a dangling link.

The script verifies, via `xcrun vtool -show-build libonnxruntime.dylib`, that each slice's `minos` is <= `PARAKEET_MINIMUM_MACOS_VERSION` (defined in `src/helpers/parakeetCapability.js`, **[not in snapshot]**; the audio tap gate is 14.2 and the keyframes gate is 14.0).

### 2.3 Ad hoc signing of extracted Mach-O files

```js
execFileSync("codesign", ["--force", "--sign", "-", filePath]);
```

Applied to every extracted executable and dylib on a macOS host. Reason in code: "Upstream 1.13.4 ships an invalid arm64 signature on libonnxruntime; dyld SIGKILLs unsigned loads." For a Hardened Runtime app this is re-signed with the real identity at package time anyway (section 4), but ad hoc signing is what makes the binaries runnable from a dev checkout.

### 2.4 Install marker

`resources/bin/.sherpa-onnx-darwin-arm64.json`:

```json
{"version":"1.13.8","archive":"sherpa-onnx-v1.13.8-osx-universal2-shared-no-tts.tar.bz2","libraries":["libonnxruntime.1.28.2.dylib","libonnxruntime.dylib"],"onnxRuntime":"arm64-1.28.2"}
```

An install is "complete" only if all three executables exist, `version` matches, `archive` matches, every listed library exists, and `onnxRuntime === "arm64-1.28.2"`. Worth copying this idea for the Rust app's models/binaries folder.

### 2.5 Extraction

`tar -xjf <archive> -C <dest>` run with `cwd` = archive dir and relative paths (Windows quirk; irrelevant on macOS).

---

## 3. Models downloaded alongside

### 3.1 Diarization (`scripts/download-diarization-models.js`, also mirrored in `diarization.js`)

```
SEGMENTATION_URL = https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2
  -> extract, keep  sherpa-onnx-pyannote-segmentation-3-0/model.onnx
EMBEDDING_URL    = https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx
  (note the upstream typo "recongition" in the tag; it is correct as written)
VAD_URL          = https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx
```

Default output dir for the script: `~/.cache/openwhispr/diarization-models/` (override `--output-dir <dir>` or env `DIARIZATION_MODEL_DIR`). The packaged app ships a copy at `Contents/Resources/bin/diarization-models/` and `diarization.js` resolves each file bundled-first, then falls back to the user models dir:

```js
getBundledModelsDir() { return path.join(process.resourcesPath, "bin", "diarization-models"); }
_resolveModelPath(rel) { bundled = join(bundledDir, rel); return exists(bundled) ? bundled : join(getModelsDir(), rel); }
```

### 3.2 Whisper VAD (`scripts/download-whisper-vad-model.js`)

```
https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin
-> resources/bin/whisper-vad/ggml-silero-v5.1.2.bin
```

### 3.3 Orukeet / Parakeet ASR models

Downloaded at runtime (not by a build script) into `getModelsDirForService("parakeet")` **[modelDirUtils not in snapshot]**; design doc says the result is `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/`. The online WS server expects, inside that dir: `tokens.txt`, `encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx` (section 5.1).

---

## 4. electron-builder.json: what matters for macOS

### 4.1 Identity, signing, hardened runtime

```json
"appId": "com.gizmolabs.openwhispr",
"productName": "OpenWhispr",
"mac": {
  "category": "public.app-category.productivity",
  "target": ["dmg", "zip"],
  "gatekeeperAssess": false,
  "hardenedRuntime": true,
  "entitlements": "resources/mac/entitlements.mac.plist",
  "entitlementsInherit": "resources/mac/entitlements.mac.plist",
  "identity": "Gizmo Labs Inc. (T832773L2J)",
  "notarize": true
}
```

- Hardened Runtime on, notarized, Developer ID identity. `entitlementsInherit` = same file, so **every helper binary in `Contents/Resources/bin` is signed with the same entitlements** as the main executable (electron-builder deep-signs everything in the bundle).
- `resources/mac/entitlements.mac.plist` is **[not in snapshot]**. For an Electron app with JIT, native modules (better-sqlite3, onnxruntime-node) and audio input, the standard set is:

```xml
<key>com.apple.security.cs.allow-jit</key><true/>
<key>com.apple.security.cs.allow-unsigned-executable-memory</key><true/>
<key>com.apple.security.cs.disable-library-validation</key><true/>
<key>com.apple.security.device.audio-input</key><true/>
<key>com.apple.security.automation.apple-events</key><true/>   <!-- only if AppleScript used -->
```

Confirm against the real file. The ones Meetings Tracker definitely needs are in section 6.
- `afterPack: scripts/afterPack.js` **[not in snapshot]** runs `verifyPackagedMacosParakeet(appPath)` (exported from the download script): asserts `Contents/Resources/bin/libonnxruntime.dylib` exists and has both arches with acceptable `minos`. Tauri equivalent: a `build.rs` or `beforeBundleCommand` check.
- `"protocols": { "schemes": ["openwhispr"] }` registers a URL scheme. Meetings Tracker does not need one (Claude talks over MCP stdio), but `tauri-plugin-deep-link` is the equivalent if ever wanted.

### 4.2 Info.plist additions (`mac.extendInfo`)

```json
"LSUIElement": false,
"CFBundleIconName": "openwhispr",
"NSMicrophoneUsageDescription": "OpenWhispr uses the microphone to capture your voice for transcription.",
"NSAudioCaptureUsageDescription": "OpenWhispr uses system audio to capture other participants' audio from calls and meetings.",
"NSAccessibilityUsageDescription": "OpenWhispr needs accessibility permissions to paste transcribed text into other applications.",
"NSCalendarsUsageDescription": "...",
"NSCalendarsFullAccessUsageDescription": "..."
```

Notes:
- `NSAudioCaptureUsageDescription` is the key for the CoreAudio process tap (macOS 14.2+ "System Audio Recording Only" TCC class). Without it the tap creation fails with `kAudioHardwareIllegalOperationError`, which the Swift helper maps to `code: "permission_denied"`.
- There is **no** `NSScreenCaptureUsageDescription` key in Apple's plist schema; Screen Recording permission is prompted by ScreenCaptureKit itself on first `SCShareableContent` call and the usage string is not required (but harmless to add for clarity; some tooling expects `NSScreenCaptureDescription`). OpenWhispr relies on the implicit prompt.
- Calendar keys: not needed by Meetings Tracker.
- `LSUIElement: false` -> normal Dock app. Meetings Tracker milestone 6 (menu bar item) would set this via Tauri's `ActivationPolicy::Accessory` at runtime rather than in the plist, so the main window can still be shown.

### 4.3 How binaries get into the bundle

```json
"extraResources": [{ "from": "resources/bin/", "to": "bin/", "filter": [ "whisper-server-*", "sherpa-onnx-*", "macos-audio-tap", "macos-screen-keyframes", "macos-mic-listener", "macos-window-bounds", "diarization-models/**/*", "whisper-vad/**/*", "*.dylib", ... ] }]
```

Result: `OpenWhispr.app/Contents/Resources/bin/<name>`, flat, no subfolders except the model dirs. Because the sherpa executables and `libonnxruntime.dylib` share one directory, dyld finds the library via the executable's `@rpath`/`@loader_path` without any `DYLD_LIBRARY_PATH` (the spawn code sets **no** env vars). Keep that property: whichever folder the Rust app puts `sherpa-onnx-*-darwin-arm64` in, `libonnxruntime.dylib` goes in the same folder.

`asarUnpack` (native Node modules) and the long `node_modules` exclude list are Electron-only; nothing to port.

---

## 5. Runtime resolution and spawn (Electron-specific, and the Rust equivalent)

### 5.1 Path resolution

Electron exposes `process.resourcesPath` = `<App>.app/Contents/Resources` when packaged (and `node_modules/electron/dist/.../Resources` in dev, hence the `isPackaged` heuristic `!process.resourcesPath.includes("node_modules")`).

`audioTapManager.resolveBinary()` tries, in order:

```
<repo>/resources/bin/macos-audio-tap            (dev)
<repo>/resources/macos-audio-tap                (dev, built in place)
<resourcesPath>/macos-audio-tap
<resourcesPath>/bin/macos-audio-tap             (the packaged location)
<resourcesPath>/resources/bin/macos-audio-tap
<resourcesPath>/app.asar.unpacked/resources/bin/macos-audio-tap
```

sherpa and diarization binaries go through `resolveBinaryPath(name)` in `src/utils/serverUtils.js` **[not in snapshot]**; from usage it is the same dev-then-`Contents/Resources/bin` search.

Rust/Tauri equivalent: `tauri::path::BaseDirectory::Resource` + `app.path().resolve("bin/…", BaseDirectory::Resource)`, or, for proper sidecars, `app.shell().sidecar("sherpa-onnx-online-ws")` which resolves `Contents/MacOS/sherpa-onnx-online-ws` automatically. Note Tauri puts sidecars in `Contents/MacOS/`, not `Contents/Resources/bin/`, so `libonnxruntime.dylib` must be declared as a resource that lands next to them, or you ship it under `Contents/Frameworks/` and the binaries need an `@rpath` that includes `@executable_path/../Frameworks` (check with `otool -l | grep -A2 LC_RPATH`). Easiest: declare the dylib in `bundle.resources` with a target path of `../MacOS/libonnxruntime.dylib`, or set `DYLD_LIBRARY_PATH` on the `Command` (allowed because the child is not the hardened main app; hardened runtime ignores DYLD vars only for the signed executable itself unless `disable-library-validation` is set, so test both).

### 5.2 Spawn details worth copying

**Audio tap** (`audioTapManager.js`):

```js
spawn(binaryPath, ["--sample-rate", "24000", "--chunk-ms", "100"], { stdio: ["ignore","pipe","pipe"] })
START_TIMEOUT_MS = 3000   // must see {"type":"start"} on stderr within 3 s
REQUEST_TIMEOUT_MS = 60000 // permission-probe run
STOP_TIMEOUT_MS = 5000
isSupported(): darwin && systemVersion >= "14.2"
```

Protocol: stdout = raw little-endian int16 mono PCM at `--sample-rate` in `--chunk-ms` chunks (`chunkBytes = sampleRate*chunkMs/1000*2`); stderr = one JSON object per line. First event:

```json
{"type":"start","sampleRate":24000,"channels":1,"bitsPerChannel":16}
```

Other types: `"stop"`, `"warning"`, `"error"` with `code` (`permission_denied`, `unsupported_os`, `start_failed`, or the failing CoreAudio operation name), `message`, `operation`, `status` (OSStatus int). SIGTERM/SIGINT are handled gracefully (tap destroyed, exit 0). The design doc wants 16 kHz for sherpa; pass `--sample-rate 16000` instead of resampling.

**Screen keyframes**:

```
macos-screen-keyframes --output-dir <dir> --start-epoch-ms <ms> --interval-ms 1000 --heartbeat-ms 60000 \
   --settle-ms 1500 --threshold 0.10 --max-long-edge 1920 --bundle-id com.microsoft.teams2,com.microsoft.teams \
   [--exclude-bundle-id <id>]...
```

Minimums enforced: interval >= 250, heartbeat >= 5000, threshold in [0.01, 1], maxLongEdge >= 640. Change detection: 64x36 thumbnail, per-pixel delta > 24, fraction of changed pixels > threshold. JPEG quality 0.8. stdin accepts `presenting on|off|auto` and `snapshot`; closing stdin stops the process. stderr events:

```json
{"type":"ready","outputDir":"..."}
{"type":"presenting_mode","mode":"auto"}
{"type":"frame","path":"...jpg","offsetMs":61230,"source":"teams_window|display","reason":"...","changeScore":0.123,"width":1920,"height":1080}
{"type":"error","code":"write_failed|start_failed|unsupported_os|...","message":"..."}
```

Requires macOS 14.0 and Screen Recording permission. Note the default bundle ids are Teams-only; pass Zoom (`us.zoom.xos`), Google Chrome (`com.google.Chrome`), Safari (`com.apple.Safari`) etc. for Meetings Tracker.

**sherpa-onnx online WS server** (`parakeetWsServer.js`):

```
sherpa-onnx-online-ws-darwin-arm64 \
  --tokens=<modelDir>/tokens.txt \
  --encoder=<modelDir>/encoder.int8.onnx --decoder=<modelDir>/decoder.int8.onnx --joiner=<modelDir>/joiner.int8.onnx \
  --port=<6006..6029, first free> \
  --num-threads=<clamp(floor(cpus*0.75),1,4)> --num-work-threads=2 \
  --loop-interval-ms=2 --end-tail-padding=0.6 --warm-up=0
```

Offline variant: `sherpa-onnx-ws-darwin-arm64 --tokens=… --encoder=… --decoder=… --joiner=… [--model-type=<sherpaModelType>] --port=… --num-threads=… --num-work-threads=3`. Spawn options: `cwd` = a safe temp dir, `detached: true` (own process group so SIGTERM to the group kills it), no custom env. Ready signal: stderr contains `Listening on:`. Health-checked afterwards; PID written to a sidecar pid file so a crashed host can reap orphans on next launch (`sidecarPidFile.write("parakeet", pid)`).

**Diarization**:

```
sherpa-onnx-diarize-darwin-arm64 \
  --segmentation.pyannote-model=<…>/sherpa-onnx-pyannote-segmentation-3-0/model.onnx \
  --embedding.model=<…>/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx \
  --clustering.num-clusters=<N or -1> --clustering.cluster-threshold=<t> \
  --min-duration-on=0.2 --min-duration-off=0.5 \
  <16 kHz mono PCM16 WAV>
```

stdout lines parsed with `/^(\d+\.?\d*)\s+--\s+(\d+\.?\d*)\s+(speaker_\d+)$/` -> `{start, end, speaker}` in seconds. Timeout `max(60 min, computeTranscriptionTimeoutMs(bytes / 32000))` where `PCM16_MONO_16K_BYTES_PER_SECOND = 32000`. Exit code != 0 -> empty result, not an error.

### 5.3 Permission handling (Electron-specific parts)

- Microphone: Electron's `systemPreferences.askForMediaAccess("microphone")` / `getMediaAccessStatus` would normally be used; in the snapshot the mic itself is captured by the renderer (WebAudio), so the OS prompt is triggered by WKWebView-style `getUserMedia`. Rust: `AVCaptureDevice.requestAccess(for: .audio)` via `objc2-av-foundation`, or just open the `cpal` input stream and let CoreAudio prompt (the plist key is what matters).
- System audio: no API check exists; OpenWhispr **probes** by spawning the tap for up to 60 s and watching for `permission_denied` (`_probeForAccess`). Status is cached (`_loadPermissionStatus`) and set to `"granted"` as soon as the tap is running. Rust: same probe, or `TCCAccessPreflight` is private; the probe is the honest approach.
- Screen Recording: implicit via ScreenCaptureKit. Rust: `CGPreflightScreenCaptureAccess()` / `CGRequestScreenCaptureAccess()` from `core-graphics` are the public checks.
- Accessibility: `AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})` from `accessibility-sys`/`objc2-application-services`. Deep link to the pane: `x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility` (Electron used `shell.openExternal`; Rust uses `tauri-plugin-opener` or `open` crate).
- App launch/terminate watching (`meetingProcessDetector.js`) uses Electron's `systemPreferences.subscribeWorkspaceNotification("NSWorkspaceDidLaunchApplicationNotification"|"...DidTerminate...")`. Rust: `NSWorkspace.sharedWorkspace().notificationCenter` observer via `objc2-app-kit`, fallback poll of `NSWorkspace.runningApplications`.

---

## 6. What Meetings Tracker needs in its own bundle

### 6.1 Info.plist (`tauri.conf.json` > `bundle.macOS.infoPlist` or an `Info.plist` file next to it)

```xml
<key>NSMicrophoneUsageDescription</key>
<string>Meetings Tracker records your microphone so your side of a meeting can be transcribed.</string>
<key>NSAudioCaptureUsageDescription</key>
<string>Meetings Tracker records system audio so other participants can be transcribed.</string>
<key>NSAccessibilityUsageDescription</key>
<string>Meetings Tracker reads the active speaker name from the meeting window to label the transcript.</string>
<!-- optional but recommended, shown by some macOS versions / tooling -->
<key>NSScreenCaptureDescription</key>
<string>Meetings Tracker captures what is being shared on screen to line slides up with the transcript.</string>
<key>LSMinimumSystemVersion</key><string>14.2</string>
<key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
```

### 6.2 Entitlements (`bundle.macOS.entitlements`)

```xml
<key>com.apple.security.device.audio-input</key><true/>
<key>com.apple.security.cs.disable-library-validation</key><true/>   <!-- sherpa binaries dlopen a dylib signed by a different team unless you re-sign it -->
<key>com.apple.security.cs.allow-unsigned-executable-memory</key><true/> <!-- only if a sidecar JITs; ONNX Runtime does not; drop if not needed -->
```

No App Sandbox (`com.apple.security.app-sandbox` absent): process taps, ScreenCaptureKit display capture and AX reads all require an unsandboxed app, which is also why OpenWhispr ships via DMG/zip and not the App Store. Hardened Runtime + notarization is fine: Tauri's bundler signs with `APPLE_SIGNING_IDENTITY` and notarizes with `APPLE_ID/APPLE_PASSWORD/APPLE_TEAM_ID` or `APPLE_API_KEY…` env vars, and it deep-signs `externalBin` and `resources` with the same entitlements, mirroring `entitlementsInherit`.

For local unsigned development: `codesign --force --sign - <binary>` on every copied binary and dylib (section 2.3) and run the `.app` from `target/debug/bundle/macos/`. TCC grants are tied to the bundle id + code signature, so an ad hoc re-sign after each build re-prompts; use a stable self-signed certificate (`security create-certificate` / Keychain Access) to keep the Microphone/Screen Recording/Accessibility grants during development.

### 6.3 Swift sidecar builds

The snapshot's compile hints (the audio-tap/keyframes equivalents live in `package.json` `compile:*` scripts, **[not in snapshot]**; the pattern below is from the comment headers):

```sh
swiftc -O macos-audio-tap.swift        -o macos-audio-tap        -framework CoreAudio -framework AudioToolbox -framework AVFoundation -framework Foundation -target arm64-apple-macos14.2
swiftc -O macos-screen-keyframes.swift -o macos-screen-keyframes -framework ScreenCaptureKit -framework CoreGraphics -framework ImageIO -framework UniformTypeIdentifiers -framework Foundation -target arm64-apple-macos14.0
swiftc -O macos-mic-listener.swift     -o macos-mic-listener     -framework CoreAudio -framework Foundation
swiftc -O macos-window-bounds.swift    -o macos-window-bounds
```

The env var `TARGET_ARCH=arm64` selects the arch in OpenWhispr's `compile:audio-tap`. Keep the Dispatch-queue serialised `emit()` and the `signal(SIGTERM, SIG_IGN)` + `DispatchSource.makeSignalSource` pattern when porting: it is what makes `Child::kill()` clean.

---

## 7. Reuse plan for Rust

### Run unchanged as sidecars (day one)

| Binary | Tauri `externalBin` name | Why unchanged |
| --- | --- | --- |
| `macos-audio-tap` | `binaries/macos-audio-tap-aarch64-apple-darwin` | Proven CoreAudio tap; stdout PCM is trivial to read. Pass `--sample-rate 16000 --chunk-ms 100`. |
| `macos-screen-keyframes` | `binaries/macos-screen-keyframes-aarch64-apple-darwin` | Already does display-under-cursor / presenting detection, dedupe, JPEG. Pass Zoom/Meet bundle ids. |
| `sherpa-onnx-diarize-darwin-arm64` + `libonnxruntime.dylib` | `binaries/sherpa-onnx-diarize-aarch64-apple-darwin` + resource dylib | Offline, run once per meeting; CLI output is a 3-field line. No reason to link it. |
| `sherpa-onnx-online-ws-darwin-arm64` | `binaries/sherpa-onnx-online-ws-aarch64-apple-darwin` | Fallback/bootstrap engine while `sherpa-rs` build is being stabilised; speak the WS protocol with `tokio-tungstenite`. Drop once `sherpa-rs` online recognizer works. |
| `macos-mic-listener` (optional) | `binaries/macos-mic-listener-aarch64-apple-darwin` | Only if "meeting detected" via mic-in-use is wanted; otherwise skip. |

Copy sources from `openwhispr/resources/*.swift` into `native/audio-tap/` and `native/screen-frames/`, build with the `swiftc` lines above in a `build.rs` or a `cargo xtask`, and emit to `apps/desktop/binaries/`. Tauri requires the `-aarch64-apple-darwin` suffix in the file name but strips it when you call `sidecar("macos-audio-tap")`.

Fetch the sherpa pieces yourself with the exact URLs from sections 2.1, 2.2 and 3.1 (`reqwest` + `bzip2`/`tar` crates, or shell out to `tar -xjf`), verify the sha256 for the ORT zip, `codesign --force --sign -` each file in dev, and record a marker JSON like 2.4. Pin: sherpa-onnx **1.13.8**, onnxruntime **1.28.2** arm64.

### Port to Rust

- **Path resolution / arch check / chmod** (`audioTapManager.resolveBinary`, `_checkArchMismatch`): `tauri::path` + reading 8 bytes (`0xfeedfacf`, cputype `0x0100000c`) + `std::fs::set_permissions(0o755)`.
- **Process supervision** (start timeout 3 s, stop timeout 5 s, line-delimited JSON on stderr, PCM on stdout, pid file for orphan reaping, detached process group): `tokio::process::Command` with `kill_on_drop(true)`, `process_group(0)` via `CommandExt`, `BufReader::lines()` on stderr, `serde_json` for events, `nix::sys::signal::kill(Pid, SIGTERM)` for the graceful stop.
- **Permission probing and prompts**: `objc2-av-foundation` (`AVCaptureDevice::requestAccessForMediaType`), `core-graphics` (`CGPreflightScreenCaptureAccess`, `CGRequestScreenCaptureAccess`), `accessibility-sys` (`AXIsProcessTrustedWithOptions`), `tauri-plugin-opener` for the `x-apple.systempreferences:` deep links. System-audio status stays a probe of the tap sidecar (`permission_denied` error code) exactly as OpenWhispr does.
- **Model management** (bundled-first then user dir, download with progress, marker files): `reqwest` streaming + `sha2`, `directories` crate for `~/Library/Application Support/MeetingsTracker/models/`; first-run offer to copy from `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/` and `openwhispr/resources/bin/diarization-models/`.
- **Transcription** itself: `sherpa-rs` (online recognizer with the Orukeet int8 transducer, Silero VAD, offline speaker diarization API) replacing the WS server and, later, the diarize CLI. `whisper-rs` with the `metal` feature for the optional second engine; the `ggml-silero-v5.1.2.bin` VAD file from 3.2 is what whisper.cpp's VAD expects.
- **Workspace notifications** for meeting-app launch/terminate: `objc2-app-kit` `NSWorkspace` notification observer.
- **Later (milestone 6)**: port the two Swift sidecars with `objc2-core-audio` (`AudioHardwareCreateProcessTap`, `CATapDescription`, aggregate device with `kAudioSubDeviceUIDKey`/tap UID) and `objc2-screen-capture-kit` (`SCShareableContent`, `SCScreenshotManager`), keeping the same CLI/JSON contract so the Rust supervisor code does not change.

### Crates

`tauri` 2, `tauri-plugin-shell` (sidecars), `tauri-plugin-opener`, `tokio` (process, io-util), `serde`/`serde_json`, `nix` (signals, process groups), `reqwest` (stream, rustls), `sha2`, `tar` + `bzip2`, `directories`, `sherpa-rs`, `whisper-rs` (optional, `metal`), `cpal` (mic), `hound` or `claxon`/`flac-bound` (optional audio files), `image` + `img_hash` (if snapshot dedupe moves to Rust), `objc2`, `objc2-foundation`, `objc2-app-kit`, `objc2-av-foundation`, `core-graphics`, `accessibility-sys`, later `objc2-core-audio` and `objc2-screen-capture-kit`.

### Gaps to verify on Mihir's Mac (not in the snapshot)

1. `resources/mac/entitlements.mac.plist` actual contents.
2. `scripts/afterPack.js` and `package.json` `compile:*` scripts (exact `swiftc` flags, `TARGET_ARCH` handling).
3. `src/utils/serverUtils.js` `resolveBinaryPath` search order.
4. `src/helpers/parakeetCapability.js` `PARAKEET_MINIMUM_MACOS_VERSION`.
5. Whisper server download script/version (design doc says whisper.cpp 0.0.10) and which file in `resources/bin/` is the real `libonnxruntime` vs a symlink (`ls -l resources/bin/libonnxruntime*`).
