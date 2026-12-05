import CoreGraphics
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers

// Saves a JPEG keyframe of the meeting whenever the picture changes, plus a
// heartbeat frame, so a transcript timestamp can be matched to what was on
// screen. Watches the Teams meeting window normally and switches to the
// display the user is sharing while they present (Teams shrinks to a control
// bar then). Events go to stderr as line-delimited JSON, like the audio tap;
// stdin takes `presenting on|off|auto` and `snapshot` commands from the host.

@available(macOS 14.0, *)
struct Config {
    var outputDir = URL(fileURLWithPath: NSTemporaryDirectory())
    var startEpochMs: Double = Date().timeIntervalSince1970 * 1000
    var intervalMs = 1000
    var heartbeatMs = 60000
    var settleMs = 1500
    // Share of thumbnail pixels that must change for a new keyframe. Small
    // regions (faces moving in video tiles) stay under it.
    var changeThreshold = 0.10
    var maxLongEdge = 1920
    // Long edge of the small capture that is compared every tick. Only a tick
    // that keeps a frame pays for a second capture at `maxLongEdge`.
    var probeLongEdge = 320
    // How long one window list is reused. Listing every window on screen is
    // the most expensive call in a tick and the list rarely changes.
    var contentRefreshMs = 3000
    var jpegQuality = 0.8
    var bundleIds = ["com.microsoft.teams2", "com.microsoft.teams"]
    var excludeBundleIds: [String] = []
}

enum PresentingMode: String {
    case auto, on, off
}

enum CaptureSource: String {
    case teamsWindow = "teams_window"
    case display
}

// What one tick captures: the filter, its size in points and where it came from.
@available(macOS 14.0, *)
struct CaptureTarget {
    let filter: SCContentFilter
    let width: Int
    let height: Int
    let source: CaptureSource
}

struct KeepDecision {
    let reason: String
    let score: Double
    // A `snapshot` command was pending when this was decided; saving the frame answers it.
    var answersSnapshot = false
}

let thumbWidth = 64
let thumbHeight = 36
let pixelDeltaThreshold = 24

@available(macOS 14.0, *)
// State is only touched on `queue`, so the Task hop in tick() is safe.
final class KeyframeRecorder: @unchecked Sendable {
    private let config: Config
    private let queue = DispatchQueue(label: "com.mihirshilpi.meetingstracker.screen-frames")
    private var timer: DispatchSourceTimer?
    private var busy = false

    private var presentingMode = PresentingMode.auto
    private var lastSource: CaptureSource?
    private var lastSavedThumb: [UInt8]?
    private var lastSavedAt: Double = 0
    private var candidateThumb: [UInt8]?
    private var candidateSince: Double = 0
    private var forceNext = false
    // The window list. Only the capture Task touches these two, and `busy`
    // lets one Task run at a time.
    private var cachedContent: SCShareableContent?
    private var cachedContentAt: Double = 0
    // Set on `queue` when the cached list must not be used again.
    private var contentStale = false
    // Last error code sent to the host; a failure repeats every tick, so it is
    // reported once and again only after a capture succeeds or the code changes.
    private var lastErrorCode: String?

    init(config: Config) {
        self.config = config
    }

    func start() throws {
        try FileManager.default.createDirectory(at: config.outputDir, withIntermediateDirectories: true)
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now(), repeating: .milliseconds(config.intervalMs))
        timer.setEventHandler { [weak self] in self?.tick() }
        timer.resume()
        self.timer = timer
        emit(event: ["type": "ready", "outputDir": config.outputDir.path])
    }

    func stop() {
        timer?.cancel()
        timer = nil
    }

    func handleCommand(_ line: String) {
        let parts = line.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: " ")
        queue.async {
            if parts.first == "presenting", parts.count > 1, let mode = PresentingMode(rawValue: String(parts[1])) {
                self.presentingMode = mode
                self.contentStale = true
                emit(event: ["type": "presenting_mode", "mode": mode.rawValue])
            } else if parts.first == "snapshot" {
                self.forceNext = true
            }
        }
    }

    private func nowOffsetMs() -> Double {
        Date().timeIntervalSince1970 * 1000 - config.startEpochMs
    }

    private func tick() {
        guard !busy else { return }
        busy = true
        Task {
            defer { queue.async { self.busy = false } }
            do {
                guard let target = try await currentTarget() else { return }
                let probe = try await capture(target: target, longEdge: config.probeLongEdge)
                guard let thumb = thumbnail(probe) else { return }
                let decision = queue.sync { () -> KeepDecision? in
                    self.lastErrorCode = nil
                    return self.consider(thumb: thumb, source: target.source)
                }
                guard let decision else { return }
                let image = try await capture(target: target, longEdge: config.maxLongEdge)
                queue.sync {
                    // A failed full-size capture throws before this, so a pending `snapshot` is tried again next tick.
                    if decision.answersSnapshot { self.forceNext = false }
                    self.save(image: image, thumb: thumb, source: target.source, reason: decision.reason, score: decision.score)
                }
            } catch {
                let code = isPermissionError(error) ? "permission_denied" : "capture_failed"
                queue.sync {
                    // The cached window may be gone (meeting window closed): look again next tick.
                    self.contentStale = true
                    guard self.lastErrorCode != code else { return }
                    self.lastErrorCode = code
                    emit(event: ["type": "error", "code": code, "message": error.localizedDescription])
                }
            }
        }
    }

    // MARK: - Choosing what to capture

    private func shareableContent() async throws -> SCShareableContent {
        let now = Date().timeIntervalSince1970 * 1000
        let stale = queue.sync { () -> Bool in
            let value = self.contentStale
            self.contentStale = false
            return value
        }
        if !stale, let cached = cachedContent, now - cachedContentAt < Double(config.contentRefreshMs) {
            return cached
        }
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        cachedContent = content
        cachedContentAt = now
        return content
    }

    private func currentTarget() async throws -> CaptureTarget? {
        let content = try await shareableContent()
        let teamsWindows = content.windows.filter { window in
            guard let bundleId = window.owningApplication?.bundleIdentifier else { return false }
            // "Sharing Indicator" is the big frame Teams draws around what you share, not the meeting.
            if window.title == "Sharing Indicator" { return false }
            return config.bundleIds.contains(bundleId) && window.isOnScreen && window.windowLayer == 0
        }
        let excluded = content.applications.filter { config.excludeBundleIds.contains($0.bundleIdentifier) }

        if let display = presentingDisplay(content: content) {
            let filter = SCContentFilter(display: display, excludingApplications: excluded, exceptingWindows: [])
            return CaptureTarget(filter: filter, width: display.width, height: display.height, source: .display)
        }

        // The meeting window is the largest Teams window; the main chat
        // window is usually behind it or smaller.
        guard let meeting = teamsWindows.max(by: { area($0.frame) < area($1.frame) }),
              meeting.frame.width >= 320, meeting.frame.height >= 240
        else {
            return nil
        }
        let filter = SCContentFilter(desktopIndependentWindow: meeting)
        return CaptureTarget(filter: filter, width: Int(meeting.frame.width), height: Int(meeting.frame.height), source: .teamsWindow)
    }

    // While presenting, Teams shows a small always-on-top sharing toolbar on
    // the shared display. TODO: confirm the toolbar's layer and size on a
    // real call; the manual `presenting on` command covers the gap until then.
    private func presentingDisplay(content: SCShareableContent) -> SCDisplay? {
        switch presentingMode {
        case .off:
            return nil
        case .on:
            return displayUnderCursor(content: content) ?? content.displays.first
        case .auto:
            let toolbar = content.windows.first { window in
                guard let bundleId = window.owningApplication?.bundleIdentifier,
                      config.bundleIds.contains(bundleId)
                else { return false }
                return window.windowLayer > 0 && window.frame.height <= 120 && window.frame.width >= 200
            }
            guard let toolbar else { return nil }
            return content.displays.first { $0.frame.intersects(toolbar.frame) }
        }
    }

    private func displayUnderCursor(content: SCShareableContent) -> SCDisplay? {
        guard let event = CGEvent(source: nil) else { return nil }
        let point = event.location
        return content.displays.first { $0.frame.contains(point) }
    }

    private func capture(target: CaptureTarget, longEdge: Int) async throws -> CGImage {
        let filter = target.filter
        let scale = min(1.0, Double(longEdge) / Double(max(target.width, target.height, 1)))
        let configuration = SCStreamConfiguration()
        configuration.width = max(1, Int(Double(target.width) * scale * Double(filter.pointPixelScale)))
        configuration.height = max(1, Int(Double(target.height) * scale * Double(filter.pointPixelScale)))
        if max(configuration.width, configuration.height) > longEdge {
            let shrink = Double(longEdge) / Double(max(configuration.width, configuration.height))
            configuration.width = max(1, Int(Double(configuration.width) * shrink))
            configuration.height = max(1, Int(Double(configuration.height) * shrink))
        }
        configuration.showsCursor = false
        return try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration)
    }

    // MARK: - Change detection

    // Decides from the small capture whether this tick keeps a frame. The
    // caller then captures at full size and calls `save`.
    private func consider(thumb: [UInt8], source: CaptureSource) -> KeepDecision? {
        let now = nowOffsetMs()

        if lastSavedThumb == nil || source != lastSource || forceNext {
            let reason = lastSavedThumb == nil ? "first" : (forceNext ? "manual" : "source_switch")
            return KeepDecision(reason: reason, score: 1, answersSnapshot: forceNext)
        }

        let changeScore = changedFraction(lastSavedThumb!, thumb)
        if changeScore >= config.changeThreshold {
            // Wait for the picture to settle (slide transitions, scrolling)
            // before keeping it, so one change saves one frame.
            if let candidate = candidateThumb, changedFraction(candidate, thumb) < config.changeThreshold / 2 {
                if now - candidateSince >= Double(config.settleMs) {
                    return KeepDecision(reason: "change", score: changeScore)
                }
            } else {
                candidateThumb = thumb
                candidateSince = now
            }
            return nil
        }

        candidateThumb = nil
        if now - lastSavedAt >= Double(config.heartbeatMs) {
            return KeepDecision(reason: "heartbeat", score: changeScore)
        }
        return nil
    }

    private func save(image: CGImage, thumb: [UInt8], source: CaptureSource, reason: String, score: Double) {
        let offsetMs = max(0, Int(nowOffsetMs().rounded()))
        let url = config.outputDir.appendingPathComponent(String(format: "frame-%09d.jpg", offsetMs))
        guard writeJPEG(image, to: url, quality: config.jpegQuality) else {
            emit(event: ["type": "error", "code": "write_failed", "message": "Could not write \(url.path)"])
            return
        }
        lastSavedThumb = thumb
        lastSavedAt = Double(offsetMs)
        lastSource = source
        candidateThumb = nil
        emit(event: [
            "type": "frame",
            "path": url.path,
            "offsetMs": offsetMs,
            "source": source.rawValue,
            "reason": reason,
            "changeScore": (score * 1000).rounded() / 1000,
            "width": image.width,
            "height": image.height,
        ])
    }
}

// MARK: - Image helpers

func area(_ rect: CGRect) -> CGFloat {
    rect.width * rect.height
}

func thumbnail(_ image: CGImage) -> [UInt8]? {
    var pixels = [UInt8](repeating: 0, count: thumbWidth * thumbHeight)
    let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
        guard let context = CGContext(
            data: buffer.baseAddress,
            width: thumbWidth,
            height: thumbHeight,
            bitsPerComponent: 8,
            bytesPerRow: thumbWidth,
            space: CGColorSpaceCreateDeviceGray(),
            bitmapInfo: CGImageAlphaInfo.none.rawValue
        ) else { return false }
        context.interpolationQuality = .medium
        context.draw(image, in: CGRect(x: 0, y: 0, width: thumbWidth, height: thumbHeight))
        return true
    }
    return drawn ? pixels : nil
}

func changedFraction(_ a: [UInt8], _ b: [UInt8]) -> Double {
    guard a.count == b.count, !a.isEmpty else { return 1 }
    var changed = 0
    for i in 0..<a.count where abs(Int(a[i]) - Int(b[i])) > pixelDeltaThreshold {
        changed += 1
    }
    return Double(changed) / Double(a.count)
}

func writeJPEG(_ image: CGImage, to url: URL, quality: Double) -> Bool {
    guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.jpeg.identifier as CFString, 1, nil) else {
        return false
    }
    CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary)
    return CGImageDestinationFinalize(destination)
}

func isPermissionError(_ error: Error) -> Bool {
    let nsError = error as NSError
    return nsError.domain == SCStreamErrorDomain && nsError.code == SCStreamError.userDeclined.rawValue
}

// MARK: - Process plumbing

let emitQueue = DispatchQueue(label: "com.mihirshilpi.meetingstracker.screen-frames.emit")

func emit(event: [String: Any]) {
    guard JSONSerialization.isValidJSONObject(event),
          let data = try? JSONSerialization.data(withJSONObject: event)
    else { return }
    emitQueue.sync {
        FileHandle.standardError.write(data)
        FileHandle.standardError.write(Data([0x0a]))
    }
}

@available(macOS 14.0, *)
func parseConfig() -> Config {
    var config = Config()
    let args = Array(CommandLine.arguments.dropFirst())
    var index = 0
    func next() -> String? {
        index += 1
        return index < args.count ? args[index] : nil
    }
    while index < args.count {
        switch args[index] {
        case "--output-dir": if let v = next() { config.outputDir = URL(fileURLWithPath: v) }
        case "--start-epoch-ms": if let v = next(), let n = Double(v) { config.startEpochMs = n }
        case "--interval-ms": if let v = next(), let n = Int(v) { config.intervalMs = max(250, n) }
        case "--heartbeat-ms": if let v = next(), let n = Int(v) { config.heartbeatMs = max(5000, n) }
        case "--settle-ms": if let v = next(), let n = Int(v) { config.settleMs = max(0, n) }
        case "--threshold": if let v = next(), let n = Double(v) { config.changeThreshold = min(1, max(0.01, n)) }
        case "--max-long-edge": if let v = next(), let n = Int(v) { config.maxLongEdge = max(640, n) }
        case "--bundle-id": if let v = next() { config.bundleIds = v.split(separator: ",").map(String.init) }
        case "--exclude-bundle-id": if let v = next() { config.excludeBundleIds.append(v) }
        default: break
        }
        index += 1
    }
    return config
}

// A command-line process has no window-server connection until something asks
// for one. ScreenCaptureKit assumes it exists: SCContentFilter(desktopIndependentWindow:)
// calls SLSGetDisplaysWithRect, which aborts with "Assertion failed: (did_initialize),
// function CGS_REQUIRE_INIT" when it does not. That killed this helper in every
// meeting where the Teams window (not a display) was the capture target. Asking
// for the main display on the main thread first makes the connection.
func connectToWindowServer() {
    _ = CGMainDisplayID()
}

/// `--selftest`: exercises the same CoreGraphics call ScreenCaptureKit makes for a
/// window filter, off the main thread and without needing Screen Recording.
/// Exits 0 when it returns; the process aborts (SIGABRT) if the connection is missing.
func runSelfTest() -> Never {
    DispatchQueue.global().async {
        var ids = [CGDirectDisplayID](repeating: 0, count: 8)
        var count: UInt32 = 0
        let error = CGGetDisplaysWithRect(CGRect(x: 0, y: 0, width: 64, height: 64), 8, &ids, &count)
        emit(event: ["type": "selftest", "ok": true, "cgError": Int(error.rawValue), "displays": Int(count)])
        exit(0)
    }
    dispatchMain()
}

if #available(macOS 14.0, *) {
    connectToWindowServer()
    if CommandLine.arguments.contains("--selftest") { runSelfTest() }
    let recorder = KeyframeRecorder(config: parseConfig())
    var signalSources: [DispatchSourceSignal] = []

    signal(SIGINT, SIG_IGN)
    signal(SIGTERM, SIG_IGN)
    for signalValue in [SIGINT, SIGTERM] {
        let source = DispatchSource.makeSignalSource(signal: signalValue, queue: .main)
        source.setEventHandler {
            recorder.stop()
            exit(0)
        }
        source.resume()
        signalSources.append(source)
    }

    Thread.detachNewThread {
        while let line = readLine() {
            recorder.handleCommand(line)
        }
        // Host closed stdin: it is gone, so stop with it.
        recorder.stop()
        exit(0)
    }

    do {
        try recorder.start()
        dispatchMain()
    } catch {
        emit(event: ["type": "error", "code": "start_failed", "message": error.localizedDescription])
        exit(1)
    }
} else {
    emit(event: ["type": "error", "code": "unsupported_os", "message": "macOS 14.0 or later is required"])
    exit(1)
}
