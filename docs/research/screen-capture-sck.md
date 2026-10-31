# ScreenCaptureKit for periodic screen snapshots (macOS 14+)

Research note, 2026-10-31. Covers `SCShareableContent`, `SCContentFilter` (display vs window), `SCStreamConfiguration` for low-frequency streams, `SCScreenshotManager.captureImage` one-shot captures, the Rust bindings, how to find the Teams window that shows shared content and how to tell that someone (including the local user) is sharing, and perceptual-hash dedupe with the `image_hasher` crate. Anything not confirmed against a primary source is marked **UNVERIFIED**.

Context: DESIGN.md §3.2 ("Screen snapshots") and the existing helper `macos-screen-keyframes.swift` (copy at `/home/claude/reference/openwhispr/resources/macos-screen-keyframes.swift`, documented in `docs/reference/screen-capture.md`). This note is the API-level backing for porting that helper to Rust and for replacing its 64x36 thumbnail diff with a perceptual hash.

---

## 1. Decision summary

| Question | Answer | Why |
| --- | --- | --- |
| Stream or one-shot? | **One-shot `SCScreenshotManager.captureImage` on a timer** (macOS 14.0+). Keep an `SCStream` with a large `minimumFrameInterval` as a fallback design only. | At 1 frame / 5 s there is nothing to gain from a stream; a screenshot has no queue, no delegate, no `SCFrameStatus` bookkeeping, and the filter can change every tick (window ↔ display) without `updateContentFilter`. [A1][A2] |
| Display or window filter? | **Window filter (`desktopIndependentWindow`) for the Teams meeting window while someone else shares; display filter (`display:excludingApplications:exceptingWindows:`) for the display the local user is sharing.** | A window filter captures the window even when occluded or on another Space; a display filter is the only thing that matches "what the audience sees" when the local user shares a display. [A3][A4] |
| Which Teams window? | The largest layer-0, on-screen window owned by `com.microsoft.teams2` (or classic `com.microsoft.teams`), min 320x240 pt. There is no documented title or owner name for the "stage"; shared content renders inside the meeting window unless the user pops it out. | Observed behaviour + Microsoft docs on pop-out; see §5. Title-based matching is **UNVERIFIED** and should not be relied on. |
| Someone else is sharing? | No API signal. Heuristic: the meeting window's content changes from a tile grid to one large region; use the hash-change rate plus the AX adapter (DESIGN.md §3.2 speaker-name reader) rather than SCK. | Teams gives SCK no sharing state. See §5.3. |
| Local user is sharing? | Teams (its own sharing path) draws a red border and shows an always-on-top presenter toolbar on the shared display; the existing helper detects a Teams-owned window with `windowLayer > 0`, height ≤ 120 pt, width ≥ 200 pt and captures the display it intersects. With Teams' opt-in **native macOS sharing**, the window list differs; see §5.4. | Toolbar documented by Microsoft; its window layer/size are **UNVERIFIED** (helper TODO). |
| Dedupe | `image_hasher` 3.1.1, `HashAlg::Gradient` (dHash) at 16x16 = 256 bits, or `Median` + `preproc_dct()` at 8x8 (pHash) = 64 bits. New frame if Hamming distance > threshold (start: 10 of 64 for pHash; 8 of 256 for 16x16 dHash). Downscale to ≤ 1920 px first. Keep a 1.5 s "settle" window as the helper does. | §7. Thresholds are a starting point to calibrate on real slide decks, not a published constant. |

---

## 2. Permissions and user-visible indicators

- Screen Recording (TCC) is required for `SCShareableContent` and any capture. Check with `CGPreflightScreenCaptureAccess()`, request with `CGRequestScreenCaptureAccess()`; Apple DTS says to use these rather than infer permission from `kCGWindowOwnerName` being nil (behaviour changed between macOS 26 and 27 betas). [A5] A grant takes effect after the app restarts (sample code: "After you grant permission, you need to restart the app to enable capture"). [A1]
- `SCShareableContent` is also the DTS-recommended way to enumerate windows and apps; the Core Graphics window-image APIs are deprecated in favour of SCK. [A5]
- macOS 15 re-approval prompt: Sequoia betas prompted weekly, then monthly; 15.1 "fewer dialogs for apps they regularly use". The release note heading names ScreenCaptureKit; whether `SCScreenshotManager` one-shots count is not stated. [P1] **UNVERIFIED** that periodic screenshots trigger the same cadence as a stream.
- Purple indicator: from macOS 15.1 a purple "screen recording" dot appears in Control Center while an app reads the screen (previously only for audio). Bartender confirms it fires even for menu-bar-only reads and "cannot be hidden or disabled". [P2][P3] Expect it to be lit for the whole meeting while this app snapshots. Whether a one-shot `captureImage` lights it for the interval between shots is **UNVERIFIED**; plan the UI copy as if it is always on.
- `SCContentSharingPicker` (macOS 14.0+) is the system picker; Apple: "Avoid creating your own sharing picker." [A6] On macOS 15 an app that enumerates with `SCShareableContent` and skips the picker can show the warning "[APP] is requesting to bypass the system private window picker" (third-party report). [P4] **UNVERIFIED** whether this fires for `SCScreenshotManager`-only apps; the existing Swift helper runs this path on macOS 14/15 and the reference notes do not mention the warning. Confirm on a Sequoia machine before shipping.
- Shared-window badge: macOS draws a small "shared window" badge in the title bar of some windows while they are captured; a Sept 2025 forum question reports it is inconsistent and unanswered. [A7] Expect Teams' meeting window to show it while this app captures that window.

---

## 3. Enumerating content: `SCShareableContent`, `SCWindow`, `SCDisplay`

Primary doc [A8][A9][A10]. Availability: class macOS 12.3+; `info(for:)` and `SCShareableContentInfo` 14.0+; `getCurrentProcessShareableContent` is newer (listed without version on the page; the `screencapturekit` crate gates it behind `macos_14_4`). [A8][R1]

```swift
// Swift (what the helper does today)
let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
// content.displays: [SCDisplay], content.windows: [SCWindow], content.applications: [SCRunningApplication]
```

`SCWindow` (12.3+): `windowID: CGWindowID`, `title: String?`, `owningApplication: SCRunningApplication?`, `windowLayer: Int`, `frame: CGRect` (points, global coordinates), `isOnScreen: Bool`, `isActive: Bool` (13.1+). [A9]

`isActive` is documented as "A Boolean value that indicates if the window is currently streaming. When this value is `true`, the window is currently streaming, even if offscreen." [A11] Whether "streaming" means *any* SCK client (e.g. Teams native sharing) or only the calling app's streams is not stated. **UNVERIFIED**; worth a one-line experiment because it would be a free "this window is being shared" signal when Teams uses native macOS sharing (§5.4).

`SCDisplay` (12.3+): `displayID: CGDirectDisplayID`, `frame: CGRect`, `width: Int` / `height: Int` **in points**. [A10]

Filter geometry (14.0+): `SCContentFilter.contentRect` ("in screen points") and `pointPixelScale: Float`; the same two plus `style` are on `SCShareableContentInfo` from `SCShareableContent.info(for:)`. [A12][A13] `SCShareableContentStyle` is `.none | .window | .display | .application`. [A14]

Variants: `excludingDesktopWindows(_:onScreenWindowsOnlyAbove:)` / `...Below:` return windows in front of or behind a given window. Useful to answer "is anything covering the Teams meeting window" without AX. [A8]

---

## 4. Filters: per display vs per window

Initializers (macOS 12.3+ unless noted) [A3]:

| Initializer | Captures | Use here |
| --- | --- | --- |
| `init(desktopIndependentWindow: SCWindow)` | One window, independent of desktop/Space/occlusion | Teams meeting window (remote share, default) |
| `init(display:, including: [SCWindow])` | Only those windows, composited on the display | Teams meeting window **plus** a popped-out content window |
| `init(display:, excludingWindows: [SCWindow])` | Whole display minus windows | Local share with our own windows removed |
| `init(display:, including: [SCRunningApplication], exceptingWindows:)` | Only those apps' windows | Not needed |
| `init(display:, excludingApplications: [SCRunningApplication], exceptingWindows:)` | Whole display minus apps | Local share, exclude Meetings Tracker by bundle id (helper's `--exclude-bundle-id`) |

Properties: `style`, `contentRect`, `pointPixelScale`, `includeMenuBar` (14.2+ per the crate feature map), `includedDisplays/Windows/Applications`. [A3][R1]

Sizing: `SCStreamConfiguration.width/height` are pixels; `SCDisplay.width/height` and `SCWindow.frame` are points. Passing points yields a blurry up-scaled image (forum, answered). [A15] Use `filter.pointPixelScale` (14.0+) rather than an `NSScreen` lookup:

```swift
let cfg = SCStreamConfiguration()
let scale = Double(filter.pointPixelScale)                  // 2.0 on Retina
var w = Int(filter.contentRect.width  * scale)
var h = Int(filter.contentRect.height * scale)
let shrink = min(1.0, 1920.0 / Double(max(w, h)))            // DESIGN.md cap
cfg.width = max(1, Int(Double(w) * shrink)); cfg.height = max(1, Int(Double(h) * shrink))
cfg.showsCursor = false
cfg.captureResolution = .best                                // .automatic | .best | .nominal (1 pt = 1 px) [A16]
```

If the window straddles displays, `sourceRect` is relative to the display origin, not global coordinates. [C1] With `desktopIndependentWindow` this does not arise.

---

## 5. Teams on macOS: where the shared content is, and how to know someone is sharing

### 5.1 Identity

- Bundle ids: new Teams `com.microsoft.teams2`, classic `com.microsoft.teams`. Classic was renamed "Microsoft Teams classic.app" (Sept–Oct 2023); new Teams was "Microsoft Teams (work or school).app" and became "Microsoft Teams.app". [M1] Process/executable name of new Teams: `MSTeams` (used by `pgrep` in a third-party probe; also in the helper's reference notes). [O1] `kCGWindowOwnerName` for its windows is "Microsoft Teams" (same probe, `cg_window_owner("teams") // → "Microsoft Teams"`). [O1]
- A third-party crate that classifies meeting apps matches Teams by bundle substring `com.microsoft.teams`, process name `msteams`/`teams`, and notes "Teams pre-join titles are indistinguishable from in-meeting titles by window name alone". [O2] A Keyboard Maestro user confirms the call window's title "is not unique, but the name of the meeting". [O3] **Conclusion: do not key on window titles.** Record `title` in `frames.json` for the user, select windows by bundle id + layer + size.

### 5.2 Where shared content appears

- Microsoft's current "Present content" article: when *you* share, "your meeting window will get smaller" and you see a presenter toolbar; when *another presenter* shares, attendees "can select Open in new window from the meeting toolbar to view shared content in a separate window" (Teams desktop). [M2] The 2022 pop-out announcement calls the default area "the meeting stage" and says pop-out "opens in a separate window that can be resized and repositioned"; it does not name the window. [M3]
- So by default the shared content is rendered **inside the meeting window** (the stage). A separate content window exists only when the user clicks "Open in new window"/"Pop out". The popped-out window's title and layer are **UNVERIFIED** (no Microsoft source names it).
- Practical rule, matching the helper: meeting window = largest Teams window with `windowLayer == 0 && isOnScreen && frame ≥ 320x240 pt` ("the main chat window is usually behind it or smaller"). [O4] Extension for pop-out: if two Teams layer-0 windows both exceed 320x240, capture both with `init(display:including:[meetingWindow, popOut])` or hash both and keep whichever changes; mark **UNVERIFIED** until tested with a pop-out.
- Minimized meeting window (rolling out May 2026): an "expanded" view with up to four participant videos and a "compact" view with no video; the note says nothing about shared content. [M4] Treat a Teams window under 320x240 as not the stage.

### 5.3 Detecting that a remote participant is sharing

There is no SCK or CGWindow signal: the remote share is just pixels inside Teams' own window. Options, in order of cost:

1. **Hash dynamics.** In gallery view the per-tile video changes constantly in small regions (the helper's thumbnail diff was tuned so "faces moving in video tiles stay under" 10 % changed pixels). A slide share produces long static stretches with step changes. Treat "≥ 1 kept frame per 30 s with low in-between distance" as "content is being shared". Heuristic, calibrate.
2. **AX tree.** DESIGN.md §3.2 already plans an AX adapter for active-speaker names; Teams' web content exposes the stage; the exact element is **UNVERIFIED** and needs probing on a real call (`AXRole`, `AXDescription` strings). A third-party probe walks Teams' AX tree to depth 25 and reads `AXTitle`/`AXDescription`/`AXPosition`/`AXSize` per tile. [O1]
3. **Pop-out window appears** (second large layer-0 Teams window): strong signal that content is being shared.

### 5.4 Detecting that the local user is sharing, and what to capture

Two Teams sharing paths now exist on macOS:

**(a) Teams' own sharing (default).** Presenter sees a red border around the shared screen or window ("a red box encloses the edges of the shared screen"; for a window "a red box encloses the edges of the shared application") [M5], plus a presenter toolbar that appears when the cursor moves to the top of the shared screen, is draggable/pinnable, is "only visible to the person presenting", and offers Stop sharing. [M2] Users report hiding it with Cmd+W on Mac, and that on Sequoia with multiple displays it may not be movable. [M6] The helper's `auto` heuristic looks for a Teams window with `windowLayer > 0 && frame.height <= 120 && frame.width >= 200` and captures the display intersecting it; its author marked the layer/size as **TODO: confirm on a real call**. [O4] The red-border window is presumably also Teams-owned, layer > 0, display-sized; **UNVERIFIED**. Plan: log every Teams-owned window (`windowID, title, windowLayer, frame`) once per state change in a debug build and derive both the toolbar and border signatures from a real call.

**(b) Native macOS sharing (opt-in, Settings > General > Screen sharing > "Use macOS content sharing").** Rolled out Dec 2025 → GA by May 2026 (Roadmap 502523); uses "Apple's macOS native screen sharing APIs"; does not support give/take control. [M7][M2] This is the `SCContentSharingPicker` path. Webex's equivalent documents what then changes: "No orange outline appears around the shared screen or application" and the app's own "You're sharing" bar is gone; requires macOS 15.0+. [W1] So with native sharing there may be **no Teams red border and no Teams toolbar**; the system shows its own indicator (purple dot in Control Center, 15.1+) and, per the picker design, a system-level stop control (**UNVERIFIED** where exactly it appears; no Apple doc fetched describes it). Candidate detection signals for this path, all **UNVERIFIED**: `SCWindow.isActive == true` on the window being shared (§3); a system-owned (`com.apple.controlcenter` / WindowServer) layer > 0 window appearing; or simply the AX state of Teams' share button.

**What to capture when the local user shares:** the display (or window) they chose, not the Teams window, which has shrunk. Display filter with `excludingApplications: [MeetingsTracker]` so our own live-meeting pill is not in the frame. When the share target is a single window and the user picked it from the system picker, we cannot learn which; fall back to display under cursor (`CGEvent(source: nil)?.location` → `displays.first { $0.frame.contains(point) }`, as the helper does) and let the user override in the UI (`presenting on|off|auto` command already exists). [O4]

### 5.5 Zoom / Meet / FaceTime

Out of scope for this note; the helper has nothing Zoom- or Meet-specific. Zoom's bundle id `us.zoom.xos`; Meet has no app-level bundle id (browser), so window selection must be by title substring `Google Meet` / `meet.google.com` within a browser bundle. [O2]

---

## 6. One-shot capture: `SCScreenshotManager`

Availability: class and `captureImage(contentFilter:configuration:completionHandler:)` / `captureSampleBuffer(...)` macOS 14.0+; `captureImage(in: CGRect)` newer (crate gates it `macos_15_2`); `captureScreenshot(contentFilter:configuration: SCScreenshotConfiguration)` → `SCScreenshotOutput` macOS 26.0+. [A2][A17][A18][R1]

```swift
class func captureImage(contentFilter: SCContentFilter,
                        configuration config: SCStreamConfiguration,
                        completionHandler: (@Sendable (CGImage?, (any Error)?) -> Void)? = nil)
// async form used by the helper:
let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: cfg)
```
[A2][O4]

Notes
- Output `CGImage` is BGRA when `captureDynamicRange` is SDR (objc2 binding doc). [R2]
- No queue, no `SCStreamFrameInfo.status` to check; errors surface as `SCStreamError`, `.userDeclined` when permission is missing (helper maps it to `permission_denied`). [O4]
- Cost: each call does a `SCShareableContent` fetch (if you re-enumerate) plus a WindowServer composite. The helper runs at 1 s ticks on Apple Silicon without issue; at 5 s it is negligible. Re-enumerate every tick (windows move, pop-outs appear) or every N ticks with `windowID` caching; a stale `SCWindow` whose window closed makes `captureImage` throw, so catch and re-enumerate.

### 6.1 Stream alternative (fallback only)

`SCStreamConfiguration.minimumFrameInterval: CMTime` "The desired minimum time between frame updates, in seconds... default value is 0, which indicates that the system uses the maximum supported frame rate." `CMTime(value: 1, timescale: 60)` = 60 fps; `CMTime(value: 5, timescale: 1)` = one frame per 5 s. [A19] `queueDepth` default 3, "Don't exceed a queue depth of eight frames." [A20] Frames arrive via `stream(_:didOutputSampleBuffer:of:)`; check `SCStreamFrameInfo.status == .complete`; the buffer is an `IOSurface`-backed `CVPixelBuffer`. Filter/config can be swapped live with `updateContentFilter` / `updateConfiguration`. [A1] Reasons not to start here: a stream delivers frames only when content changes (an idle window may deliver nothing, which complicates heartbeats), it holds the purple indicator permanently, and the sidecar already proves the screenshot path.

---

## 7. Rust bindings

Two viable crates, both on docs.rs as of this date:

**`objc2-screen-capture-kit` 0.3.2** (raw objc2 bindings) [R2][R3]
- `SCContentFilter`: `initWithDesktopIndependentWindow`, `initWithDisplay_excludingWindows`, `initWithDisplay_includingWindows`, `initWithDisplay_includingApplications_exceptingWindows`, `initWithDisplay_excludingApplications_exceptingWindows`; props `style`, `pointPixelScale`, `contentRect` (needs `objc2-core-foundation` feature), `includeMenuBar/setIncludeMenuBar`, `includedDisplays/Windows/Applications`. Features: `SCStream` for the struct, `SCShareableContent` for the inits.
- `SCScreenshotManager` (feature `SCScreenshotManager`): `captureImageWithFilter_configuration_completionHandler(&SCContentFilter, &SCStreamConfiguration, Option<&DynBlock<...>>)` (features `block2`, `objc2-core-graphics`, `SCStream`); `captureSampleBufferWithFilter_configuration_completionHandler`; `captureImageInRect_completionHandler`; macOS 26 `captureScreenshotWithFilter_configuration_completionHandler`. All `unsafe fn`.
- Completion blocks: wrap with `block2::RcBlock::new(move |img: *mut CGImage, err: *mut NSError| ...)` and bridge to a `tokio::sync::oneshot`. Exact block parameter types: read the generated signature on docs.rs before writing; **UNVERIFIED** here beyond the summary above.
- `SCShareableContent` enumeration method name follows objc2 convention (`getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler`); listed in `docs/reference/screen-capture.md`, not re-verified on docs.rs in this pass.

**`screencapturekit` 11.1.1** (safe wrapper, doom-fish) [R1][R4]
- Feature ladder (cumulative): `macos_13_0`, `macos_14_0` (screenshots, content picker/info, stream names), `macos_14_2` (menu bar, child windows, presenter overlay), `macos_14_4` (current-process shareable content), `macos_15_0`, `macos_15_2` (screenshot in rect), `macos_26_0`.
- `SCShareableContent::get()?`; `SCContentFilter::create().with_display(display).with_excluding_windows(&[]).build()`; `SCStreamConfiguration::new().with_width(1920).with_height(1080).with_minimum_frame_interval(&CMTime::new(1, 60))`.
- `screencapturekit::screenshot_manager::SCScreenshotManager::capture_image(&SCContentFilter, &SCStreamConfiguration) -> Result<CGImage, SCError>` (feature `macos_14_0`); `capture_sample_buffer`; `capture_image_in_rect(CGRect)` (feature `macos_15_2`).

Recommendation: start the Rust port on `screencapturekit` with `features = ["macos_14_0"]` for the screenshot path (synchronous `Result`, no block plumbing), keep `objc2-screen-capture-kit` for anything the wrapper lacks (window `isActive`, `contentRect`), and convert `CGImage` → RGB bytes with `objc2-core-graphics` (`CGDataProvider`) or `core-graphics` for hashing and JPEG encoding via the `image` crate. Whether `screencapturekit`'s `SCWindow` exposes `window_layer`, `is_on_screen`, `is_active`, `owning_application().bundle_identifier()` was not checked in this pass: **UNVERIFIED**, read `docs.rs/screencapturekit/11.1.1/screencapturekit/shareable_content/`.

Sketch (`mt-capture`):

```rust
use screencapturekit::{shareable_content::SCShareableContent, stream::content_filter::SCContentFilter,
                       stream::configuration::SCStreamConfiguration, screenshot_manager::SCScreenshotManager};

fn snapshot(target: &Target) -> anyhow::Result<image::RgbImage> {
    let content = SCShareableContent::get()?;
    let (filter, pts_w, pts_h, scale) = match target {
        Target::Window(id) => { let w = content.windows().into_iter().find(|w| w.window_id() == *id)?;
            let f = SCContentFilter::create().with_desktop_independent_window(&w).build();
            (f, w.frame().size.width, w.frame().size.height, /* f.point_pixel_scale() */ 2.0) }
        Target::Display(id) => { let d = content.displays().into_iter().find(|d| d.display_id() == *id)?;
            let f = SCContentFilter::create().with_display(&d).with_excluding_applications(&our_app(&content)).build();
            (f, d.width() as f64, d.height() as f64, 2.0) }
    };
    let (w, h) = fit_1920((pts_w * scale) as u32, (pts_h * scale) as u32);
    let cfg = SCStreamConfiguration::new().with_width(w).with_height(h).with_shows_cursor(false);
    let cg = SCScreenshotManager::capture_image(&filter, &cfg)?;
    cgimage_to_rgb(&cg)   // BGRA -> RGB, drop alpha
}
```
Method names in the sketch beyond those quoted in [R1] are **UNVERIFIED** placeholders; check against docs.rs before use.

---

## 8. Perceptual hashing for frame dedupe

### 8.1 `image_hasher` 3.1.1 [H1][H2]

- Depends on `image >=0.25, <0.26`. "Supports images opened with the image crate."
- `HasherConfig::new()` defaults: `hash_size(8, 8)` ("The default hash size requires 64 bits / 8 bytes of storage"), `hash_alg(HashAlg::Gradient)`, `resize_filter(FilterType::Lanczos3)`. `.preproc_dct()` enables DCT preprocessing ("usually adds an additional 50-100% to the average hash time"); after grayscale the image is scaled to `width*2 x height*2`, DCT'd, and the low `width x height` corner kept; "having width and height be the same value will improve hashing performance". `.to_hasher()` panics if the hash size exceeds the byte container.
- `HashAlg` doc comments: `Mean` ("resistant only to changes in resolution, aspect ratio, and overall brightness"); `Median` ("Median hashing in combination with preproc_dct is the basis for pHash"); `Gradient` (dHash: scale to `(w+1) x h`, compare row neighbours; "as fast or faster than Mean ... and is more resistant to changes"); `VertGradient`; `DoubleGradient` (rows + columns at `(w/2+1) x (h/2+1)`; rounds size to multiple of 2; "you might want to consider increasing hash_size"); `Blockhash` (no resize, multiple of 4, "some resilience" lost).
- `ImageHash::dist(&other) -> u32`: Hamming distance = popcount of XOR; "meaningless for hashes from different sizes or algorithms". `to_base64()/from_base64()`, `as_bytes()`.

```rust
use image_hasher::{HasherConfig, HashAlg};

// pHash-equivalent: 64 bits, DCT, median
let phasher = HasherConfig::new().hash_size(8, 8).hash_alg(HashAlg::Median).preproc_dct().to_hasher();
// dHash at 16x16: 256 bits, cheaper, good for crisp slide text
let dhasher = HasherConfig::new().hash_size(16, 16).hash_alg(HashAlg::Gradient).to_hasher();

let h1 = phasher.hash_image(&img_a);   // img_a: image::DynamicImage (RgbImage via .into())
let h2 = phasher.hash_image(&img_b);
let changed = h1.dist(&h2) > PHASH_THRESHOLD;
// frames.json: store h1.to_base64() in "phash"
```

### 8.2 Thresholds

Published guidance (64-bit hashes):
- Near-duplicate detection guide: 0–~5 bits "almost certainly the same image"; ~6–~10 grey zone; > ~12 different; unrelated images typically 25–35 apart; random pairs ~32. Recommends calibrating per hash type on labelled pairs. [H3]
- phash.org (original DCT hash): comparison by Hamming distance on the 64-bit hash; the design page states "a threshold of twenty-two, T=22, can be applied to determine if two images are indeed the same source image" (a loose, same-source criterion, not a slide-change criterion). [H4]
- A slide-extraction tool for lecture video (pHash on 64x64 frames) defaults to **threshold 5** with a minimum segment length of 1.5 s at 24 fps and starts a new slide when `distance > threshold`. [H5]
- The existing helper's equivalent: 64x36 grey thumbnail, pixel changed if |Δ| > 24, new frame if ≥ 10 % of pixels changed, then a 1.5 s settle. [O4]

Recommendation for slides captured every 5 s at ≤ 1920 px:
- Hash the frame at the capture resolution after converting to grayscale (the crate does it); do not pre-shrink below ~320 px wide or small text edits vanish.
- **pHash (8x8 DCT, 64 bits): new frame if `dist > 10`.** 5 catches one-bullet reveals but also catches a cursor sweep across a title; 10 ignores cursor/mouse and small webcam tiles but still catches a slide change (which typically moves 20+ bits). Both numbers are starting points to tune on three real decks; log `dist` for every tick to `frames.json` so the threshold can be revisited offline.
- **dHash 16x16 (256 bits)** is a good second hash when the pHash distance is in the grey zone 6–10: it is sensitive to text-edge structure, so compare with `dist > 8`.
- Keep the helper's **settle rule**: on a change, hold the candidate until two consecutive ticks are within half the threshold of each other before saving, so an animated transition or scroll yields one frame.
- Keep a heartbeat (60 s) and always save on source switch (window ↔ display), as the helper does.
- Exclude the webcam strip when possible: Teams gallery tiles in the stage's sidebar vary continuously; cropping `contentRect` to the stage is not possible without AX, so rely on the threshold instead. If false positives from video tiles dominate, hash only the central 80 % of the frame (`image::imageops::crop`) before hashing.

### 8.3 Storage

`frames.json` entry per DESIGN.md: `{offset_ms, file, phash, window_title}`. Store `phash` as base64 (`to_base64()`), 12 chars for 64 bits; add `"hash_alg": "phash8-dct"` once so a later algorithm change does not mix incomparable hashes (the crate warns `dist` is meaningless across algorithms). [H1]

---

## 9. Open items to verify on a real Mac (one Teams call, ~15 minutes)

1. Dump all Teams-owned `SCWindow`s (`windowID, title, windowLayer, frame, isOnScreen, isActive`) every second while: idle in chat → in meeting gallery → remote share → local display share (Teams path) → local share (native macOS path) → pop-out. This fixes §5.2–5.4's UNVERIFIED rows.
2. Does `SCWindow.isActive` become true for the window Teams shares via native macOS sharing?
3. Does periodic `SCScreenshotManager.captureImage` trigger the Sequoia "bypass the system private window picker" warning or the monthly re-approval dialog?
4. Measure pHash distances across three slide decks (cursor movement, bullet reveal, slide change, webcam tile motion) and fix the threshold in §8.2.
5. Confirm `screencapturekit` 11.x exposes `window_layer`, `is_on_screen`, `owning_application().bundle_identifier()` and `point_pixel_scale`; otherwise take those from `objc2-screen-capture-kit`.

---

## Sources

Apple
- [A1] Capturing screen content in macOS (sample, macOS 15 / Xcode 16): https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-in-macos
- [A2] `SCScreenshotManager.captureImage(contentFilter:configuration:completionHandler:)` (macOS 14.0+): https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager/captureimage(contentfilter:configuration:completionhandler:)
- [A3] `SCContentFilter`: https://developer.apple.com/documentation/screencapturekit/sccontentfilter
- [A4] `SCContentFilter.init(display:excludingWindows:)`: https://developer.apple.com/documentation/screencapturekit/sccontentfilter/init(display:excludingwindows:)
- [A5] Apple DTS on `CGWindowListCopyWindowInfo` owner names, `CGPreflightScreenCaptureAccess`, SCK recommended: https://origin-devforums.apple.com/forums/thread/839069
- [A6] `SCContentSharingPicker` (macOS 14.0+): https://developer.apple.com/documentation/screencapturekit/sccontentsharingpicker
- [A7] Forum: window sharing indicator inconsistent (Sept 2025, unanswered): https://developer.apple.com/forums/thread/799748
- [A8] `SCShareableContent`: https://developer.apple.com/documentation/screencapturekit/scshareablecontent
- [A9] `SCWindow`: https://developer.apple.com/documentation/screencapturekit/scwindow
- [A10] `SCDisplay`: https://developer.apple.com/documentation/screencapturekit/scdisplay
- [A11] `SCWindow.isActive` (macOS 13.1+): https://developer.apple.com/documentation/screencapturekit/scwindow/isactive
- [A12] `SCContentFilter.contentRect` (macOS 14.0+): https://developer.apple.com/documentation/screencapturekit/sccontentfilter/contentrect
- [A13] `SCShareableContentInfo` (macOS 14.0+): https://developer.apple.com/documentation/screencapturekit/scshareablecontentinfo
- [A14] `SCShareableContentStyle`: https://developer.apple.com/documentation/screencapturekit/scshareablecontentstyle
- [A15] Forum: blurry `captureImage` output, points vs pixels: https://developer.apple.com/forums/thread/739593
- [A16] `SCCaptureResolutionType`: https://developer.apple.com/documentation/screencapturekit/sccaptureresolutiontype
- [A17] `SCScreenshotManager` class page: https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager
- [A18] `captureScreenshot(contentFilter:configuration:completionHandler:)` (macOS 26.0+): https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager/capturescreenshot(contentfilter:configuration:completionhandler:)
- [A19] `SCStreamConfiguration.minimumFrameInterval`: https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/minimumframeinterval
- [A20] `SCStreamConfiguration.queueDepth`: https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/queuedepth
- `SCStreamConfiguration` overview: https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration

Privacy / indicators
- [P1] 9to5Mac on Sequoia re-approval cadence (15.1): https://9to5mac.com/2024/10/07/macos-sequoia-screen-recording-popups/
- [P2] Forum: 15.1 purple screen-recording indicator in Control Center: https://developer.apple.com/forums/thread/769968
- [P3] Bartender: purple screen capture menu bar item cannot be hidden: https://www.macbartender.com/Bartender5/ScreenCaptureMenuBarItem/
- [P4] addpipe on the system private window picker and the Sequoia bypass warning: https://blog.addpipe.com/screen-sharing-got-smarter-and-more-private-on-macos-understanding-the-system-private-window-picker/

Microsoft Teams
- [M1] Classic vs new Teams bundle ids and app names: https://m365admin.handsontek.net/?p=8408
- [M2] Present content in Microsoft Teams meetings (presenter toolbar, window shrinks, "Open in new window", native macOS sharing opt-in): https://support.microsoft.com/en-US/teams/meetings/present-content-in-microsoft-teams-meetings
- [M3] Pop out shared content (2022): https://petri.com/microsoft-teams-meetings-pop-out-shared-content/
- [M4] Minimized meeting window enhancements (RM557179, 2026): https://mc.merill.net/message/RM557179
- [M5] UVM KB: red box around shared screen/window: https://www.uvm.edu/it/kb/article/share-content-in-meeting/
- [M6] Tech Community: hide bar at top of Teams sharing (Cmd+W on Mac, Sequoia multi-display): https://techcommunity.microsoft.com/discussions/microsoftteams/hide-bar-at-top-of-teams-sharing/3256203
- [M7] MC1187801 native macOS screen and window sharing (Dec 2025 → May 2026): https://www.itelio.com/en/microsoft-message-center/MC1187801
- [W1] Webex: Mac system screen sharing picker behaviour (no outline, macOS 15+): https://help.webex.com/article/jgczxu

Open-source probes
- [O1] side-huddle `speaker_probe.rs` (Teams `MSTeams` process, owner "Microsoft Teams", AX walk): https://docs.rs/crate/side-huddle/0.1.2/source/examples/speaker_probe.rs
- [O2] side-huddle `apps.rs` (bundle ids, title heuristics): https://docs.rs/crate/side-huddle/0.2.1/source/src/apps.rs
- [O3] Keyboard Maestro forum: Teams call window title is the meeting name: https://forum.keyboardmaestro.com/t/identify-microsoft-teams-call-window/28843
- [O4] Existing helper: `/home/claude/reference/openwhispr/resources/macos-screen-keyframes.swift` and `docs/reference/screen-capture.md`

Rust crates
- [R1] `screencapturekit` 11.1.1 README / feature map: https://docs.rs/screencapturekit ; `SCScreenshotManager`: https://docs.rs/screencapturekit/latest/screencapturekit/screenshot_manager/struct.SCScreenshotManager.html
- [R2] `objc2-screen-capture-kit` 0.3.2 `SCScreenshotManager`: https://docs.rs/objc2-screen-capture-kit/latest/objc2_screen_capture_kit/struct.SCScreenshotManager.html
- [R3] `objc2-screen-capture-kit` `SCContentFilter`: https://docs.rs/objc2-screen-capture-kit/latest/objc2_screen_capture_kit/struct.SCContentFilter.html
- [R4] `screencapturekit` 8.0.1 stream module (older builder API): https://docs.rs/crate/screencapturekit/8.0.1/source/src/stream/mod.rs

Hashing
- [H1] `image_hasher` 3.1.1 lib.rs: https://docs.rs/crate/image_hasher/latest/source/src/lib.rs ; index: https://docs.rs/image_hasher/latest/image_hasher/
- [H2] `image_hasher` `HashAlg` docs: https://docs.rs/crate/image_hasher/latest/source/src/alg/mod.rs
- [H3] Mixpeek, perceptual hashing near-duplicate thresholds: https://mixpeek.com/guides/perceptual-image-hashing-near-duplicate-detection
- [H4] phash.org design page (T=22): https://phash.org/docs/design.html
- [H5] Slide extraction from lecture video, pHash threshold 5: https://huggingface.co/spaces/gigant/slideshow_extraction/blob/3dbe87ab6293e8710df265ce6c2ee45efa2a4469/app.py
- [C1] zenn.dev: `sourceRect` is relative to the `SCDisplay` origin: https://zenn.dev/iseebi/articles/macos_screencapturekit_capture_image
- Not retrievable (robots): hackerfactor dHash/pHash articles; cited only through [H2]'s doc links.
