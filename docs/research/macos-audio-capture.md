# macOS audio capture for Meetings Tracker (Rust + Swift, macOS 14.2+)

Research note, 2026-10-31. Covers system-audio capture via CoreAudio process taps vs ScreenCaptureKit, the TCC permissions involved, per-process (Teams) capture, delivered sample formats, known pitfalls, the state of the Rust bindings, and microphone capture with `cpal`. Anything not confirmed against a primary source is marked **UNVERIFIED**.

Context: DESIGN.md §3.2 picks a CoreAudio process tap for system audio (sidecar Swift binary first, `objc2-core-audio` port later) and `cpal` at 16 kHz mono for the mic. §4 says Screen Recording is needed for the audio tap; this note corrects that (see §2.1 and §8).

---

## 1. Two APIs, one decision

| | CoreAudio process tap | ScreenCaptureKit audio |
| --- | --- | --- |
| Minimum macOS | 14.2 (`AudioHardwareCreateProcessTap` availability: "macOS 14.2.0 -") [1][2] | SCK 12.3; `capturesAudio` since macOS 13 (`SCStreamOutputType.audio` availability "macOS 13.0.0 -") [9][10] |
| TCC prompt | "System Audio Recording" (audio-only entry in Privacy & Security > Screen & System Audio Recording). Prompt fires on first `AudioDeviceStart` of an aggregate device containing a tap [1][3][4] | Screen Recording (same pane, but the screen+audio grant). Audio-only SCK still needs a video-capable stream and the screen-recording grant [11][12] |
| Info.plist | `NSAudioCaptureUsageDescription` required; without it capture is silently zeroed, no error [1][5][6][7] | none specific for audio; Screen Recording has no usage-description key |
| Scope | per process (PIDs -> process AudioObjectIDs), global with exclusions, or one device stream; macOS 26 adds bundle-ID targeting [1][13][14] | per display / window / application via `SCContentFilter`; `excludesCurrentProcessAudio` [9] |
| Can mute the tapped app | yes (`CATapMuteBehavior`) [15] | no |
| Sample format | whatever `kAudioTapPropertyFormat` reports: Float32 LPCM at the output device's rate (48 kHz typical), stereo for `stereoMixdown`, mono for `mono*` [16][17] | Float32 LPCM, planar (one `AudioBuffer` per channel), rate/channels from `SCStreamConfiguration.sampleRate` (default 48000) / `channelCount` (default 2) [9][10][18] |
| Permission status query | none public. Only empirical signals (silence; `kAudioDevicePermissionsError` when setting `kAudioTapPropertyDescription`) [3][4] | `CGPreflightScreenCaptureAccess()` / `CGRequestScreenCaptureAccess()` [19] |
| Sequoia monthly re-approval prompt | not reported for taps (**UNVERIFIED**, no Apple statement either way) | applies to screen-recording apps; frequency reduced to monthly in 15.0, further in 15.1 [20][21] |

Decision for this project: process tap. It matches the design (no video stream needed, no Screen Recording grant for audio, per-app targeting, lower privacy ask). Screen snapshots still use ScreenCaptureKit and still need Screen Recording; the two grants are separate rows in the same System Settings pane.

---

## 2. Permissions in detail

### 2.1 Which prompt appears

- **Process tap**: Apple: "The first time you start recording from an aggregate device that contains a tap, the system prompts you to grant the app system audio recording permission." [1] Apple DTS repeats this on the forums and adds there is no API to check or request it; file an enhancement request [3][4]. The prompt is attributed to the responsible process: a CLI run from Terminal/iTerm shows the prompt for (or is attributed to) the terminal, and some terminals never show it [6][22]. On macOS 26.1 plain non-bundled executables also stop appearing in the Screen & System Audio Recording list (DTS calls it a bug) [23]. Conclusion: ship the tap inside the signed `.app` bundle (or a sidecar launched by it, which TCC attributes to the parent app) and never rely on a bare binary.
- **"System Audio Recording Only" vs Screen Recording**: Apple's user guide for macOS 26 says "You can allow apps to record both your screen and audio, or just your audio" in the Screen & System Audio Recording pane [24]. The audio-only row is what a tap-only app gets. The TCC service behind it is `kTCCServiceAudioCapture` (named in a developer write-up, not in Apple docs) [7] **UNVERIFIED as official**.
- **Which macOS version introduced the audio-only grant**: the API is 14.2 [2]. AudioCap sets its minimum to 14.4 [5] and Audio Hijack 4.4's tap-based backend requires 14.4 [25]. I found no Apple document stating 14.4 as the version that added the separate audio-only TCC row; treat "14.4+" as **UNVERIFIED** and set `LSMinimumSystemVersion` to 14.4 to be safe (Rogue Amoeba and Rambo both chose it).
- **macOS 26 (Tahoe)**: RecordKit's guide states that on macOS 26+ the Screen Recording grant also covers system audio via CoreAudio, and still recommends including `NSAudioCaptureUsageDescription` [8]. **UNVERIFIED** against Apple docs.
- **No public status API** for the audio grant. Practical detection: (a) start a throwaway tap pipeline during onboarding to force the prompt [7]; (b) treat sustained all-zero buffers while `kAudioProcessPropertyIsRunningOutput` is true as "probably denied"; (c) `AudioObjectSetPropertyData(tap, kAudioTapPropertyDescription, ...)` returns `kAudioDevicePermissionsError` when denied (community finding, [4]). Permission changes take effect only after the app restarts [22]. AudioCap's `AudioRecordingPermission.swift` uses private TCC symbols; don't ship that [5][11].
- **Microphone**: ordinary `NSMicrophoneUsageDescription` + the AVFoundation prompt; `cpal` does not request it, the first CoreAudio input start triggers the system prompt (**UNVERIFIED** that cpal itself never calls `AVCaptureDevice.requestAccess`; the cpal README has no macOS permission notes [26]).
- **Screen Recording** (for `mt-capture` snapshots): `CGPreflightScreenCaptureAccess()` to check, `CGRequestScreenCaptureAccess()` to prompt, DTS-recommended [19]. App restart needed after the grant [8].

### 2.2 Info.plist / entitlements for a Tauri 2 app

```xml
<!-- src-tauri/Info.plist (merged by Tauri with its generated plist) -->
<key>NSMicrophoneUsageDescription</key>
<string>Meetings Tracker transcribes your voice during a meeting.</string>
<key>NSAudioCaptureUsageDescription</key>
<string>Meetings Tracker transcribes the other participants from the meeting app's audio.</string>
<key>LSMinimumSystemVersion</key>
<string>14.4</string>
```

```xml
<!-- src-tauri/Entitlements.plist, referenced from tauri.conf.json bundle.macOS.entitlements -->
<key>com.apple.security.device.audio-input</key>
<true/>
```

- `NSAudioCaptureUsageDescription` is documented as a macOS 14.2+ key ("A message that tells people why your app is requesting access to capture system audio") [27]. Xcode's plist editor does not list it; add it by hand and check the built bundle with `plutil -p MyApp.app/Contents/Info.plist` [5][7].
- `com.apple.security.device.audio-input` is a Hardened Runtime "Resource Access" entitlement; Hardened Runtime is mandatory for notarization [28]. Tauri 2 signs with `--options runtime` unless `bundle.macOS.hardenedRuntime` is false [29]; entitlements come from `bundle > macOS > entitlements` and take effect only when signed [30]. **UNVERIFIED**: whether the system-audio tap itself needs any entitlement under Hardened Runtime. The `catap` project states "Core Audio taps do not add a separate system-audio-capture entitlement" and that sandboxed apps keep their normal configuration [22]. Apple's tap sample [1] doesn't mention entitlements. Plan: ship with `audio-input` only, test a notarized build.
- App Sandbox: not required for direct distribution. If sandboxed, `com.apple.security.device.audio-input` is also the sandbox mic entitlement. **UNVERIFIED** whether a sandboxed app can create process taps at all (no primary source found; catap's statement above suggests yes).
- Sidecar: Tauri bundles `externalBin` and signs it; entitlements are per executable and libraries inherit the host's [28][31], so a Swift sidecar needs its own signature with the same entitlements file if it touches the mic. For the tap, TCC attributes a child process to the responsible parent app, so the prompt names the Tauri app (consistent with [23]).

---

## 3. CoreAudio process tap: the recipe

Steps (Apple sample [1], AudioCap [5], audiofox/side-huddle Rust ports [17][16]):

1. Translate PIDs to process objects: `kAudioHardwarePropertyTranslatePIDToProcessObject` on `kAudioObjectSystemObject` (qualifier = pid_t). Or enumerate `kAudioHardwarePropertyProcessObjectList` and read `kAudioProcessPropertyBundleID`, `kAudioProcessPropertyPID`, `kAudioProcessPropertyIsRunningOutput` [17][32].
2. Build a `CATapDescription` and `AudioHardwareCreateProcessTap(desc, &tapID)`.
3. Read `kAudioTapPropertyUID` (CFString) and `kAudioTapPropertyFormat` (AudioStreamBasicDescription).
4. Create a private aggregate device whose `kAudioAggregateDeviceTapListKey` contains `{ kAudioSubTapUIDKey: tapUID }`.
5. `AudioDeviceCreateIOProcIDWithBlock` (or `...IOProcID` with a C fn) on the aggregate, `AudioDeviceStart`. The first start triggers the TCC prompt.
6. Stop: `AudioDeviceStop`, `AudioDeviceDestroyIOProcID`, `AudioHardwareDestroyAggregateDevice`, `AudioHardwareDestroyProcessTap` in that order [33].

### 3.1 Swift (the pattern the existing `macos-audio-tap.swift` sidecar follows)

```swift
import CoreAudio
import AVFoundation

// 1. pid -> process AudioObjectID
func processObject(for pid: pid_t) throws -> AudioObjectID {
    var addr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyTranslatePIDToProcessObject,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain)
    var pid = pid
    var obj = AudioObjectID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    let st = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr,
                                        UInt32(MemoryLayout<pid_t>.size), &pid, &size, &obj)
    guard st == noErr, obj != kAudioObjectUnknown else { throw NSError(domain: NSOSStatusErrorDomain, code: Int(st)) }
    return obj
}

// 2. tap
let desc = CATapDescription(stereoMixdownOfProcesses: [teamsObj])   // or CATapDescription(monoGlobalTapButExcludeProcesses: [])
desc.name = "MeetingsTracker"
desc.uuid = UUID()
desc.isPrivate = true
desc.muteBehavior = .unmuted          // never .muted for a meeting recorder
var tapID = AudioObjectID(kAudioObjectUnknown)
try check(AudioHardwareCreateProcessTap(desc, &tapID))

// 3. format
var fmtAddr = AudioObjectPropertyAddress(mSelector: kAudioTapPropertyFormat,
                                         mScope: kAudioObjectPropertyScopeGlobal,
                                         mElement: kAudioObjectPropertyElementMain)
var asbd = AudioStreamBasicDescription()
var fmtSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
try check(AudioObjectGetPropertyData(tapID, &fmtAddr, 0, nil, &fmtSize, &asbd))
// asbd is Float32 LPCM at the output device's nominal rate (48 kHz on most Macs), 2 ch for stereoMixdown.

// 4. aggregate device (private, tap only; optionally anchor to the default output UID)
let aggUID = UUID().uuidString
let aggDesc: [String: Any] = [
    kAudioAggregateDeviceNameKey as String: "MeetingsTracker Tap",
    kAudioAggregateDeviceUIDKey as String: aggUID,
    kAudioAggregateDeviceMainSubDeviceKey as String: defaultOutputUID,       // optional clock anchor
    kAudioAggregateDeviceIsPrivateKey as String: true,
    kAudioAggregateDeviceIsStackedKey as String: false,
    kAudioAggregateDeviceTapAutoStartKey as String: true,
    kAudioAggregateDeviceSubDeviceListKey as String: [[kAudioSubDeviceUIDKey as String: defaultOutputUID]],
    kAudioAggregateDeviceTapListKey as String: [[
        kAudioSubTapUIDKey as String: desc.uuid.uuidString,
        kAudioSubTapDriftCompensationKey as String: true,
    ]],
]
var aggID = AudioObjectID(kAudioObjectUnknown)
try check(AudioHardwareCreateAggregateDevice(aggDesc as CFDictionary, &aggID))

// 5. IO proc
var procID: AudioDeviceIOProcID?
let q = DispatchQueue(label: "mt.tap.io")
try check(AudioDeviceCreateIOProcIDWithBlock(&procID, aggID, q) { _, inInputData, _, _, _ in
    // inInputData: UnsafePointer<AudioBufferList>; Float32 frames in asbd's layout. Copy out, no allocation/locks here.
})
try check(AudioDeviceStart(aggID, procID))   // <- TCC prompt appears here the first time
```

Notes on the dictionary: Apple's sample creates the aggregate with only name+UID and then sets `kAudioAggregateDevicePropertyTapList` [1]; AudioCap, audiofox and cpal set `kAudioAggregateDeviceTapListKey` up front [5][17][34]. cpal additionally sets `kAudioSubTapDriftCompensationKey: true` and `kAudioAggregateDeviceTapAutoStartKey: true` [34]. Several implementations wait/poll (`kAudioDevicePropertyDeviceIsAlive`, ~100 ms steps) before starting the IOProc because the aggregate may not be ready immediately after creation [16][33].

### 3.2 `CATapDescription` surface (Apple) [13][15]

Initializers: `init(stereoMixdownOfProcesses:)`, `init(monoMixdownOfProcesses:)`, `init(stereoGlobalTapButExcludeProcesses:)`, `init(monoGlobalTapButExcludeProcesses:)`, `init(processes:deviceUID:stream:)`, `init(excludingProcesses:deviceUID:stream:)`. Properties: `name`, `uuid`, `processes: [AudioObjectID]`, `bundleIDs: [String]` (macOS 26+), `isExclusive`, `isMixdown`, `isMono`, `isPrivate`, `isProcessRestoreEnabled` (macOS 26+: "save tapped processes by bundle ID when they exit, and restore them to the tap when they start up again"), `muteBehavior`, `deviceUID`, `stream`.

`CATapMuteBehavior` [15]: `.unmuted` (default; audio to tap and hardware), `.muted` (tap only, process goes silent on speakers), `.mutedWhenTapped` (muted only while a client reads the tap). Use `.unmuted`.

---

## 4. Only Teams vs everything

- **Global tap** (`monoGlobalTapButExcludeProcesses: []` or stereo): captures every process's output on the default output device, including background daemons (FaceTime/Continuity calls come from `callservicesd`/`avconferenced`, which SCK misses) [7]. Exclude your own PID so transcription playback never loops.
- **Per-process tap**: pass process object IDs. Browsers, Electron and WebKit apps usually play audio from a helper/renderer process, not the main process, so targeting the main bundle's PID can yield silence [33][35]. Enumerate `kAudioHardwarePropertyProcessObjectList`, filter by `kAudioProcessPropertyBundleID` (substring match) and `kAudioProcessPropertyIsRunningOutput`, and tap all matching objects [17][32]. Teams bundle IDs seen in the wild: `com.microsoft.teams2` (new Teams) and `com.microsoft.teams` (classic); process name `MSTeams` [36]. **UNVERIFIED**: which Teams process object actually emits call audio on current builds (new Teams is WebView2-based; expect a helper). Verify at runtime with `IsRunningOutput` rather than hard-coding.
- Including a PID that is not currently playing audio can fail at tap creation (AudioTee notes the process exits on this) [6]. Create the tap after the meeting app has started output, or fall back to a global tap.
- macOS 26 `bundleIDs` + `isProcessRestoreEnabled` solves "Teams restarted mid-recording" without re-creating the tap; on 14.x you must re-enumerate and recreate [13][14][22].
- Muted apps still report `kAudioProcessPropertyIsRunningOutput == true`, so that flag cannot distinguish "Teams is quiet" from "tap broken" [37].

Recommendation for v1: global stereo-or-mono tap excluding own PID (robust, no process discovery), label the stream "system"; add per-app targeting as an option once process discovery is solid.

---

## 5. Sample formats delivered

- **Tap**: `kAudioTapPropertyFormat` (ASBD). Observed: Float32 LPCM at the output device's nominal rate; `stereoMixdown*` -> 2 ch, `mono*` -> 1 ch. Rust ports fall back to 48 kHz/2 ch if the read fails [16]. Interleaving: AudioTee and the volume-mixer write-up treat buffers as interleaved stereo Float32 [6][33]; `catap` only supports packed interleaved LPCM from taps [22]. Mixdown "folds" all device channels into two and is noticeably quieter on wide multichannel outputs [38]. Expect the rate to track the output device (44.1 kHz with some DACs, 48 kHz with built-in and AirPods). Convert to 16 kHz mono for sherpa with an `AudioConverter` (Swift) or `rubato`/`samplerate` in Rust.
- **SCK**: `CMSampleBuffer` wrapping an `AudioBufferList`; format set by `sampleRate` (default 48000) and `channelCount` (default 2) [9][10]. Delivered planar Float32 (one buffer per channel), so interleave if needed; read via `CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer` [18][39].

---

## 6. Known pitfalls (taps)

1. **Silence with `noErr` everywhere**: missing `NSAudioCaptureUsageDescription`, or permission denied/revoked. Every call succeeds; buffers are zeros [4][6][7][22]. Mitigation: verify the plist at build time; onboarding "test capture" that plays a known sound and checks RMS; surface a "we hear nothing from the system; check Privacy & Security > Screen & System Audio Recording" hint after N seconds of zeros while a meeting app is `IsRunningOutput`.
2. **Zeros after minutes on macOS 26.x betas** while audio is audible; only a full tear-down/rebuild recovers. Hypothesised triggers: output sample-rate renegotiation (44.1 <-> 48), Bluetooth sleep/wake with unchanged UID [37]. Mitigation: watchdog; rebuild tap+aggregate on `kAudioHardwarePropertyDefaultOutputDevice` change and on the anchored device's `kAudioDevicePropertyNominalSampleRate` change; log the ASBD each (re)start.
3. **Default output device changes** (AirPods connect, HDMI): a tap created with `deviceUID` is bound to that device; mixdown taps follow processes but the aggregate's clock anchor is the sub-device you listed. The reference volume-mixer app listens to `kAudioHardwarePropertyDefaultOutputDevice` on the system object and recreates taps on change [33]. `catap`: equal-format switches continue; format changes fail capture and are not auto-recovered [22]. Do the same: listener -> stop -> destroy -> recreate.
4. **Aggregate not ready** right after creation; starting the IOProc too early fails silently or inconsistently [16][33]. Poll `kAudioDevicePropertyDeviceIsAlive`.
5. **Mute behaviour**: a `.muted` tap keeps the process muted for as long as the tap exists, including after a crash of your recorder if the tap outlives it [22][38]. Use `.unmuted`; destroy taps in a `defer`/`Drop`.
6. **Real-time callback**: no allocation, locks, ObjC calls or logging in the IOProc; copy into a lock-free ring/bounded channel and `try_send` (drop on overflow) [16][33].
7. **Private aggregate** (`kAudioAggregateDeviceIsPrivateKey: true`) keeps the device out of Audio MIDI Setup and it is removed when the process exits [17][38]. cpal uses `kAudioEndPointDeviceIsPrivateKey` instead; same effect per its comment [34].
8. **AirPods stuck in A2DP**: one author starts the mic engine before creating the aggregate and hosts the aggregate on built-in output to avoid Bluetooth profile flapping [7]. **UNVERIFIED** generality.
9. **Terminal/CLI attribution** (dev workflow): running the sidecar from a terminal attributes the prompt to the terminal, and iTerm may not show it [6][22]. Test via the `.app`.
10. **Sandbox/Hardened Runtime**: see §2.2; no primary source documents a tap-specific entitlement. **UNVERIFIED** that a notarized Hardened-Runtime app needs nothing beyond `audio-input`; test early.
11. **Sequoia screen-recording reminders**: apply to screen capture (our snapshots), monthly in 15.0 and "fewer dialogs if they regularly use apps" in 15.1 [20][21]; `SCContentSharingPicker`-based capture is exempt but is a user-driven picker, unsuitable for background snapshots [21]. Not reported for audio taps (**UNVERIFIED**).

---

## 7. Rust crates in 2026

| Crate | Latest (date) | Tap/aggregate coverage | Notes |
| --- | --- | --- | --- |
| `objc2-core-audio` | 0.3.2 (2025-10-04) [40] | Full raw bindings: `CATapDescription` (+ all `init*` and setters), `CATapMuteBehavior`, `AudioHardwareCreateProcessTap`/`DestroyProcessTap`, `AudioHardwareCreateAggregateDevice(&CFDictionary, NonNull<AudioObjectID>)`, `AudioDeviceCreateIOProcIDWithBlock(.., Option<&DispatchQueue>, AudioDeviceIOBlock)`, `kAudioHardwarePropertyTranslatePIDToProcessObject` [41][42][43][44] | Everything `unsafe`. Features: `AudioHardware`, `objc2`, `objc2-foundation`, `block2`, `dispatch2`, `objc2-core-audio-types` (all default) [45]. Needs `objc2 >=0.6.2,<0.8`, `objc2-foundation ^0.3.2`. **This is the right port target** (as DESIGN.md says). 0.3.2 predates the macOS 26 SDK: `bundleIDs`/`isProcessRestoreEnabled` are **UNVERIFIED** present; use `msg_send!` if missing. |
| `objc2-core-audio-types`, `objc2-core-foundation`, `block2`, `dispatch2`, `objc2-foundation` | companions | `AudioStreamBasicDescription`, `AudioBufferList`, `CFDictionary`, blocks, queues | Used together in the audiofox and side-huddle ports [16][17]. |
| `coreaudio` (Keegan-Wilgermein) | 0.6.2 (0.5.0 on 2026-10-11) [38] | Safe wrapper: `ProcessTap::stereo_mixdown(processes, name, TapMute)`, `ProcessTap::device_stream(..)`, `AppTapAggregateDevice::with_tap` (private) / `with_tap_public`, `system.processes()` with bundle ID/PID, property listeners, IO procs; feature `process-tap` | Built on `objc2-core-audio` + `coreaudio-sys`. Young, single maintainer; good reference or shortcut. Not the RustAudio crate. |
| `coreaudio-rs` (RustAudio) | 0.14.2 (2026-04-29) [46] | No tap/aggregate API mentioned | AudioUnit-centric. Skip for taps. |
| `coreaudio-sys` | 0.2.18 (2026-06-04) [47] | bindgen at build time from the local SDK, so tap C symbols appear if the SDK has them; `CATapDescription` is ObjC and would not be usable from it | docs.rs build for 0.2.18 failed. Prefer objc2. |
| `cidre` (yury) | 0.29.0 (2026-09-10) [48] | `core_audio::TapDesc` with `with_stereo_mixdown_of_processes`, `with_mono_global_tap_excluding_processes`, `with_processes_and_device`, getters/setters incl. `bundle_ids`/`set_process_restore_enabled` (macOS 26), `TapMuteBehavior { Unmuted, Muted, MuttedWhenTapped }` (sic) [14]; features `core_audio`, `sc` (ScreenCaptureKit), `av`, `at` default-on [49] | Hand-written, Apple-wide, tracks new SDKs fast; heavier dependency and less conventional API than objc2. Viable alternative; also covers SCK for the snapshot port. |
| `objc2-screen-capture-kit` | 0.3.2 [9] | `SCStreamConfiguration` audio setters (`setCapturesAudio`, `setSampleRate`, `setChannelCount`, `setExcludesCurrentProcessAudio`, `setCaptureMicrophone`, `setMicrophoneCaptureDeviceID`), feature `SCStream` | Delegate via `define_class!`; audio via `objc2-core-media` `CMSampleBuffer` [18]. For snapshots. |
| `screencapturekit` | 9.0.1 | Swift-bridge based (`@_cdecl`), exposes the same audio config | Requires Swift toolchain at build; less attractive for a pure Rust port [50]. |
| `cpal` | 0.18.2 (2026-08-16) [26][51] | Internal `LoopbackDevice` built on a global `CATapDescription::initWithProcesses_andDeviceUID_withStream` (empty list, `Unmuted`, `Private`, `Exclusive`) + aggregate with `kAudioAggregateDeviceTapListKey`/`kAudioSubTapDriftCompensationKey`/`TapAutoStartKey`; README: loopback requires macOS 14.6+ [34][26] | Public API for loopback not visible in the README (**UNVERIFIED** how to reach `LoopbackDevice` from `Host`; the type does not implement `DeviceTrait`). Not a substitute for our tap: no per-process targeting. |

Minimal Rust tap creation with `objc2-core-audio` (pattern from [16][17]):

```rust
use objc2::{AnyThread, rc::Retained};
use objc2_core_audio::{
    AudioHardwareCreateProcessTap, AudioObjectID, CATapDescription, CATapMuteBehavior,
    kAudioHardwarePropertyTranslatePIDToProcessObject, kAudioObjectSystemObject, /* ... */
};
use objc2_foundation::{NSArray, NSNumber, NSString};

unsafe fn make_tap(process_objs: &[AudioObjectID]) -> Result<(AudioObjectID, Retained<CATapDescription>), i32> {
    let nums: Vec<Retained<NSNumber>> = process_objs.iter().map(|&o| NSNumber::new_u32(o)).collect();
    let arr = NSArray::from_retained_slice(&nums);
    let desc = if nums.is_empty() {
        CATapDescription::initMonoGlobalTapButExcludeProcesses(CATapDescription::alloc(), &arr)
    } else {
        CATapDescription::initStereoMixdownOfProcesses(CATapDescription::alloc(), &arr)
    };
    desc.setName(&NSString::from_str("MeetingsTracker"));
    desc.setPrivate(true);
    desc.setMuteBehavior(CATapMuteBehavior::Unmuted);
    let mut tap_id: AudioObjectID = 0;
    let st = AudioHardwareCreateProcessTap(Some(&desc), &mut tap_id);
    if st != 0 { return Err(st); }
    Ok((tap_id, desc))
}
```

Then `AudioHardwareCreateAggregateDevice(&cf_dict, NonNull::from(&mut agg_id))` with an `objc2-core-foundation` `CFDictionary` (side-huddle had to add a manual `extern "C-unwind"` shim because its `core-foundation` dictionary type didn't match [16]; stay on `objc2-core-foundation` to avoid that), and `AudioDeviceCreateIOProcIDWithBlock` with a `block2::RcBlock`/`StackBlock` on a `dispatch2::DispatchQueue` [17][44]. Check every `OSStatus`; cpal's own loopback once shipped an unchecked `AudioHardwareCreateProcessTap` and a non-`mut` out param [52].

---

## 8. Microphone with `cpal` on macOS

Facts from cpal 0.18.x source and release notes [51][53][54][55]:

- Backend: CoreAudio HAL via AudioUnit; minimum macOS 14.2, MSRV 1.85 [26].
- **Sample rates**: `supported_input_configs()` reads `kAudioDevicePropertyAvailableNominalSampleRates` and returns one `SupportedStreamConfigRange` per `AudioValueRange`; format is hard-coded `F32` in enumeration. `default_input_config()` returns the device's current ASBD (F32 or I16) [53]. Since 0.18 the default picks 48 kHz, then 44.1 kHz; helpers `try_with_standard_sample_rate()` / `with_standard_sample_rate()` snap a range to those [54].
- **Building a stream changes the device**: `build_input_stream` first calls `set_physical_format()` on the hardware stream and, if that fails, `set_sample_rate()` which rewrites `kAudioDevicePropertyNominalSampleRate` (registers a rate listener, waits up to the user timeout/1 s) [53]. Requesting 16 kHz on a mic whose ranges don't include 16 kHz fails; requesting it on one that does will *re-clock the shared device* for every other app. Recommendation: open the mic at its default config (usually 48 kHz, 1-2 ch, F32), downmix to mono and resample to 16 kHz in-process (`rubato`), instead of the "cpal at 16 kHz" in DESIGN.md.
- **Device changes**: `DisconnectManager` (own thread) registers listeners on the specific device: `kAudioDevicePropertyDeviceIsAlive` -> pauses the stream and emits `ErrorKind::DeviceNotAvailable` ("Device disconnected"); `kAudioDevicePropertyNominalSampleRate` -> `ErrorKind::StreamInvalidated` ("Device sample rate changed"); `kAudioDeviceProcessorOverload` -> `ErrorKind::Xrun` [55]. There is **no** `kAudioHardwarePropertyDefaultInputDevice` listener; only default *output* streams follow the system default (`DefaultOutputMonitor`, emits `DeviceChanged`) [55]. So an input stream opened on "default input" is pinned to that AudioDeviceID; when the user switches to AirPods the stream keeps recording the old mic until it disappears. Mitigation: add our own `AudioObjectAddPropertyListenerBlock(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultInputDevice)` via `objc2-core-audio` and rebuild the cpal stream on change; also rebuild on `DeviceNotAvailable` / `StreamInvalidated` from the error callback.
- **0.18 breaking changes**: streams no longer auto-start on CoreAudio, call `play()`; unified `cpal::Error` with `kind()`; `StreamConfig: Copy` [54]. 0.18.2 adds xrun reporting on CoreAudio [51].
- Permission: the system mic prompt appears at first input start; add `NSMicrophoneUsageDescription` or the process is killed (**UNVERIFIED** exact failure mode for a non-Xcode bundle, but that is standard TCC behaviour).

Sketch:

```rust
let host = cpal::default_host();
let dev = host.default_input_device().ok_or("no input")?;
let cfg = dev.default_input_config()?;            // e.g. 48000 Hz, 1 ch, F32
let stream_cfg: cpal::StreamConfig = cfg.config(); // Copy in 0.18
let stream = dev.build_input_stream(
    &stream_cfg,
    move |data: &[f32], _info| { resampler.push(data) /* -> 16 kHz mono ring */ },
    move |err| match err.kind() {
        cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated => rebuild_tx.send(()).ok(),
        _ => None,
    },
    None,
)?;
stream.play()?;
```

---

## 9. What this means for DESIGN.md

- §4 Permissions table: split "Screen Recording" into two rows: **System Audio Recording** (prompted by the first tap start; needs `NSAudioCaptureUsageDescription`) and **Screen Recording** (snapshots only; `CGRequestScreenCaptureAccess`). Both live in the same System Settings pane.
- §3.2: mic at native rate + in-process resample to 16 kHz; own default-input-device listener.
- Set `LSMinimumSystemVersion` 14.4 (not 14.2) until the 14.2/14.4 question is settled.
- Add a tap watchdog + rebuild-on-device-change to the capture crate; add an onboarding "test capture" to force the prompt and detect silence.
- Port target: `objc2-core-audio` 0.3.2 (+ `block2`, `dispatch2`, `objc2-core-foundation`); keep `cidre` and `coreaudio` 0.6 as references.

---

## Sources

1. Apple, "Capturing system audio with Core Audio taps" — https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps
2. Apple, `AudioHardwareCreateProcessTap(_:_:)` (macOS 14.2+) — https://developer.apple.com/documentation/coreaudio/audiohardwarecreateprocesstap(_:_:)
3. Apple Developer Forums 771864, "How to request permission for System Audio Recording Only?" — https://developer.apple.com/forums/thread/771864
4. Apple Developer Forums 756783 (DTS: no API to check the grant; `kAudioDevicePermissionsError` finding) — https://developer.apple.com/forums/thread/756783
5. insidegui/AudioCap README — https://github.com/insidegui/AudioCap
6. makeusabrew/audiotee README — https://github.com/makeusabrew/audiotee
7. N. Delvaux, "2000 buffers of nothing" (missing plist key => silent TCC denial; `kTCCServiceAudioCapture`; prompt on `AudioDeviceStart`) — https://dev.to/nickdelv/2000-buffers-of-nothing-3i8
8. Nonstrict RecordKit, "System audio recording" guide — https://nonstrict.eu/recordkit/guides/system-audio-recording.html
9. docs.rs `objc2-screen-capture-kit` 0.3.2 `SCStreamConfiguration` — https://docs.rs/objc2-screen-capture-kit/latest/objc2_screen_capture_kit/struct.SCStreamConfiguration.html ; Apple — https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration
10. Apple, `SCStreamOutputType.audio` (macOS 13+) — https://developer.apple.com/documentation/screencapturekit/scstreamoutputtype/audio
11. Apple Developer Forums 718279, "Is it possible to get only audio from ScreenCaptureKit?" — https://developer.apple.com/forums/thread/718279
12. Apple Developer Forums 743947 — https://developer.apple.com/forums/thread/743947
13. Apple, `CATapDescription` — https://developer.apple.com/documentation/coreaudio/catapdescription ; `bundleIDs` — https://developer.apple.com/documentation/coreaudio/catapdescription/bundleids ; `isProcessRestoreEnabled` — https://developer.apple.com/documentation/coreaudio/catapdescription/isprocessrestoreenabled
14. cidre 0.11.6 `core_audio/tap_description.rs` — https://docs.rs/crate/cidre/0.11.6/source/src/core_audio/tap_description.rs
15. Apple, `CATapMuteBehavior` — https://developer.apple.com/documentation/coreaudio/catapmutebehavior
16. side-huddle 0.2.1 `record_tap.rs` (objc2-core-audio port) — https://docs.rs/crate/side-huddle/latest/source/src/platform/darwin/record_tap.rs
17. audiofox 1.1.0 `platform/mac/stream.rs` — https://docs.rs/crate/audiofox/1.1.0/source/src/platform/mac/stream.rs
18. moq-audio `capture/screencapture.rs` (planar f32 from SCK in Rust) — https://docs.rs/crate/moq-audio/latest/source/src/capture/screencapture.rs
19. Apple Developer Forums 839069 (DTS: use `CGPreflightScreenCaptureAccess`/`CGRequestScreenCaptureAccess`) — https://developer.apple.com/forums/thread/839069
20. 9to5Mac, Sequoia 15.1 beta screen recording prompts — https://9to5mac.com/2024/10/07/macos-sequoia-screen-recording-popups/
21. M. Tsai, "Sequoia Screen Recording Prompts and the Persistent Content Capture Entitlement" — https://mjtsai.com/blog/2024/08/08/sequoia-screen-recording-prompts-and-the-persistent-content-capture-entitlement/
22. catap (Python bindings for Core Audio taps) README — https://pypi.org/project/catap/
23. Apple Developer Forums 807898, plain executables missing from Screen & System Audio Recording on 26.1 — https://developer.apple.com/forums/thread/807898
24. Apple, macOS 26 User Guide, "Control access to screen and system audio recording" — https://support.apple.com/en-ph/guide/mac-help/control-access-screen-system-audio-recording-mchld6aa7d23/26/mac/26
25. TidBITS Watchlist, Audio Hijack 4.4 (requires 14.4) — https://tidbits.com/watchlist/audio-hijack-4-4/
26. cpal README (min macOS 14.2; loopback 14.6+) — https://github.com/RustAudio/cpal ; https://docs.rs/crate/cpal/latest
27. Apple, `NSAudioCaptureUsageDescription` (macOS 14.2+) — https://developer.apple.com/documentation/bundleresources/information-property-list/nsaudiocaptureusagedescription
28. Apple, Hardened Runtime — https://developer.apple.com/documentation/security/hardened-runtime
29. tauri-apps/tauri #9318, `hardenedRuntime` config — https://github.com/tauri-apps/tauri/pull/9318
30. Tauri 2, macOS Application Bundle (Info.plist, entitlements) — https://v2.tauri.app/distribute/macos-application-bundle/
31. JUCE forum, System Audio Recording Only from a plug-in (per-process attribution) — https://forum.juce.com/t/requesting-permission-for-system-audio-recording-only-from-vst3-au/61450
32. side-huddle 0.2.1 `detect.rs` (ProcessObjectList / BundleID / IsRunningInput) — https://docs.rs/crate/side-huddle/0.2.1/source/src/platform/darwin/detect.rs
33. T. Castro, "macOS still has no volume mixer, so I built one" (default-output listener, helper-process grouping, readiness) — https://dev.to/thalesbmc/macos-still-has-no-volume-mixer-so-i-built-one-53lp
34. cpal 0.18.2 `host/coreaudio/macos/loopback.rs` — https://docs.rs/crate/cpal/latest/source/src/host/coreaudio/macos/loopback.rs
35. Recall.ai, "Core Audio taps" — https://www.recall.ai/blog/core-audio-taps
36. side-huddle 0.2.1 `apps.rs` (Teams bundle IDs) — https://docs.rs/crate/side-huddle/0.2.1/source/src/apps.rs
37. Apple Developer Forums 825780, "AudioHardwareCreateProcessTap delivers all-zero buffers while system audio is audible" — https://developer.apple.com/forums/thread/825780
38. `coreaudio` crate (Keegan-Wilgermein) 0.5.0/0.3.1 — https://docs.rs/crate/coreaudio/0.5.0 ; https://docs.rs/crate/coreaudio/0.3.1/source/src/tap.rs
39. CMSampleBuffer -> AudioBufferList read-back gist — https://gist.github.com/tion-low/47e9fc4082717078dff4d6259b6ffbc9
40. docs.rs `objc2-core-audio` 0.3.2 (2025-10-04) — https://docs.rs/crate/objc2-core-audio/latest
41. `objc2_core_audio::CATapDescription` — https://docs.rs/objc2-core-audio/0.3.2/objc2_core_audio/struct.CATapDescription.html
42. `objc2_core_audio::AudioHardwareCreateProcessTap` — https://docs.rs/objc2-core-audio/0.3.2/objc2_core_audio/fn.AudioHardwareCreateProcessTap.html
43. `objc2_core_audio::AudioHardwareCreateAggregateDevice` — https://docs.rs/objc2-core-audio/latest/objc2_core_audio/fn.AudioHardwareCreateAggregateDevice.html ; `kAudioHardwarePropertyTranslatePIDToProcessObject` — https://docs.rs/objc2-core-audio/latest/objc2_core_audio/constant.kAudioHardwarePropertyTranslatePIDToProcessObject.html
44. `objc2_core_audio::AudioDeviceCreateIOProcIDWithBlock` — https://docs.rs/objc2-core-audio/latest/objc2_core_audio/fn.AudioDeviceCreateIOProcIDWithBlock.html
45. `objc2-core-audio` feature flags — https://docs.rs/crate/objc2-core-audio/latest/features
46. `coreaudio-rs` 0.14.2 — https://docs.rs/crate/coreaudio-rs/latest
47. `coreaudio-sys` 0.2.18 — https://docs.rs/crate/coreaudio-sys/latest
48. `cidre` 0.29.0 — https://docs.rs/crate/cidre/latest
49. `cidre` feature flags — https://docs.rs/crate/cidre/latest/features
50. `screencapturekit` 9.0.1 swift-bridge — https://docs.rs/crate/screencapturekit/9.0.1/source/swift-bridge/Sources/ScreenCaptureKitBridge/StreamConfiguration.swift
51. cpal v0.18.2 release — https://github.com/RustAudio/cpal/releases/tag/v0.18.2
52. RustAudio/cpal #1123 (loopback: unchecked `AudioHardwareCreateProcessTap`) — https://github.com/RustAudio/cpal/pull/1123
53. cpal 0.18.2 `host/coreaudio/macos/device.rs` — https://docs.rs/crate/cpal/latest/source/src/host/coreaudio/macos/device.rs
54. cpal v0.18.0 release notes — https://github.com/RustAudio/cpal/releases/tag/v0.18.0
55. cpal 0.18.2 `host/coreaudio/macos/mod.rs` (`DisconnectManager`, `DefaultOutputMonitor`) — https://docs.rs/crate/cpal/latest/source/src/host/coreaudio/macos/mod.rs
