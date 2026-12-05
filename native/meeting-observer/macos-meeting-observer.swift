/**
 * macOS Meeting Observer
 *
 * Everything about Microsoft Teams that needs AppKit, CoreGraphics or
 * Accessibility, in one process: which Teams apps run (and which helper pids
 * belong to them), which of their windows is the call window, and (with the
 * Accessibility permission) the participant roster and the active speaker read
 * from the Chromium AX tree. It never records anything.
 *
 * Output is NDJSON on stdout, one object per line, `v: 1` and `ts` (epoch ms)
 * on every line. Diagnostics go to stderr as free text. stdin takes line
 * commands (`ax on`, `ax off`, `dump`, `windows now`, `roster now`); EOF on
 * stdin, SIGTERM and SIGINT all exit 0.
 *
 * Spec: docs/BACKEND-SPEC.md section 2.2. Teams strings live in the adapter
 * table (embedded below, overridable with --adapter teams-adapter.json); a
 * Teams UI change is a change to that file, not a rebuild.
 *
 * Compile: xcrun swiftc -O -target arm64-apple-macos14.0 macos-meeting-observer.swift \
 *   -o macos-meeting-observer -framework AppKit -framework ApplicationServices \
 *   -framework CoreGraphics -framework Foundation
 */

import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

let observerVersion = "0.3.0"

// MARK: - Adapter (data-driven Teams string tables)

struct Adapter {
    var version = "2026-11-17"
    var bundlePrefixes = ["com.microsoft.teams"]
    var ownerNameContains = ["teams"]
    var titleSuffix = " | Microsoft Teams"
    var mainTitle = "Microsoft Teams"
    var mainPrefixes = ["Chat", "Calendar", "Activity", "Calls", "OneDrive", "Teams NRC", "Viva", "Engage", "Copilot", "Apps"]
    var compactTitles = ["Microsoft Teams Call in progress"]
    // Seen on Teams 26289 (2026-11-17): while you share, Teams adds a large layer-0 window with exactly this
    // title. It is not the meeting; it means "sharing".
    var sharingIndicatorTitles = ["Sharing Indicator"]
    var toolbarMinLayer = 1
    var toolbarMaxHeight = 120.0
    var toolbarMinWidth = 200.0
    var callWindowMinW = 320.0
    var callWindowMinH = 240.0
    var tileRoles = ["AXMenuItem", "AXGroup", "AXButton"]
    var stateSuffixes = ["muted", "unmuted", "speaking", "not speaking", "Context menu", "pinned", "spotlighted"]
    var roleSuffixes = ["Organizer", "Presenter", "Attendee"]
    var galleryMarkers = ["Gallery", "Participants", "video"]
    var rosterMarkers = ["Attendees", "In this meeting"]
    // "Myself video, <name>, …" is the real label of the own tile (Teams 26289); "(You)" was a guess, kept.
    var selfMarkers = ["Myself video", "(You)"]
    // Labels that sit above the tiles and are not people. Teams wraps the stage in a landmark labelled "Shared
    // content view" whether or not anyone shares; the search for a speaker's name stops there.
    var nonPersonLabels = ["Shared content view", "Shared content", "Meeting stage", "Meeting content"]
    // Teams (web client inside the desktop app) draws the ring around whoever is talking by adding this CSS
    // class to an element of that participant's tile. Chromium exposes class lists as AXDOMClassList.
    var speakingClasses = ["vdi-frame-occlusion"]
    // Save the call window's tree once per call when the first speaker is resolved, so the result can be
    // checked against what Teams exposed. Turn off once the rules are verified on real calls.
    var dumpOnFirstSpeaker = true
    var leaveLabels = ["Hang up", "Leave"]
    var muteLabels = ["Mute microphone", "Unmute microphone"]

    /// The embedded table as JSON (what `teams-adapter.json` next to this file contains).
    func jsonObject() -> [String: Any] {
        [
            "version": version,
            "bundle_prefixes": bundlePrefixes,
            "owner_name_contains": ownerNameContains,
            "title_suffix": titleSuffix,
            "main_title": mainTitle,
            "main_prefixes": mainPrefixes,
            "compact_titles": compactTitles,
            "sharing_indicator_titles": sharingIndicatorTitles,
            "toolbar": ["min_layer": toolbarMinLayer, "max_height": toolbarMaxHeight, "min_width": toolbarMinWidth],
            "call_window_min": ["w": callWindowMinW, "h": callWindowMinH],
            "tile_roles": tileRoles,
            "state_suffixes": stateSuffixes,
            "role_suffixes": roleSuffixes,
            "gallery_markers": galleryMarkers,
            "roster_markers": rosterMarkers,
            "self_markers": selfMarkers,
            "non_person_labels": nonPersonLabels,
            "speaking_classes": speakingClasses,
            "dump_on_first_speaker": dumpOnFirstSpeaker,
            "control_labels": ["leave": leaveLabels, "mute": muteLabels],
        ]
    }

    enum LoadError: Error, CustomStringConvertible {
        case unreadable(String)
        case notAnObject
        case badField(String)

        var description: String {
            switch self {
            case .unreadable(let why): return "cannot read adapter file: \(why)"
            case .notAnObject: return "adapter file is not a JSON object"
            case .badField(let name): return "adapter field has the wrong type: \(name)"
            }
        }
    }

    /// Reads a `teams-adapter.json`; keys that are absent keep the embedded default,
    /// keys that are present with the wrong type are an error.
    static func load(path: String) throws -> Adapter {
        let data: Data
        do {
            data = try Data(contentsOf: URL(fileURLWithPath: path))
        } catch {
            throw LoadError.unreadable(error.localizedDescription)
        }
        guard let root = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
            throw LoadError.notAnObject
        }
        var adapter = Adapter()

        func string(_ key: String, _ into: inout String) throws {
            guard let raw = root[key] else { return }
            guard let value = raw as? String else { throw LoadError.badField(key) }
            into = value
        }
        func strings(_ key: String, _ into: inout [String]) throws {
            guard let raw = root[key] else { return }
            guard let value = raw as? [String] else { throw LoadError.badField(key) }
            into = value
        }
        func number(_ dict: [String: Any], _ key: String, _ path: String, _ into: inout Double) throws {
            guard let raw = dict[key] else { return }
            guard let value = raw as? NSNumber else { throw LoadError.badField(path) }
            into = value.doubleValue
        }

        try string("version", &adapter.version)
        try strings("bundle_prefixes", &adapter.bundlePrefixes)
        try strings("owner_name_contains", &adapter.ownerNameContains)
        try string("title_suffix", &adapter.titleSuffix)
        try string("main_title", &adapter.mainTitle)
        try strings("main_prefixes", &adapter.mainPrefixes)
        try strings("compact_titles", &adapter.compactTitles)
        try strings("sharing_indicator_titles", &adapter.sharingIndicatorTitles)
        try strings("tile_roles", &adapter.tileRoles)
        try strings("state_suffixes", &adapter.stateSuffixes)
        try strings("role_suffixes", &adapter.roleSuffixes)
        try strings("gallery_markers", &adapter.galleryMarkers)
        try strings("roster_markers", &adapter.rosterMarkers)
        try strings("self_markers", &adapter.selfMarkers)
        try strings("non_person_labels", &adapter.nonPersonLabels)
        try strings("speaking_classes", &adapter.speakingClasses)
        if let raw = root["dump_on_first_speaker"] {
            guard let value = raw as? Bool else { throw LoadError.badField("dump_on_first_speaker") }
            adapter.dumpOnFirstSpeaker = value
        }

        if let raw = root["toolbar"] {
            guard let toolbar = raw as? [String: Any] else { throw LoadError.badField("toolbar") }
            var minLayer = Double(adapter.toolbarMinLayer)
            try number(toolbar, "min_layer", "toolbar.min_layer", &minLayer)
            adapter.toolbarMinLayer = Int(minLayer)
            try number(toolbar, "max_height", "toolbar.max_height", &adapter.toolbarMaxHeight)
            try number(toolbar, "min_width", "toolbar.min_width", &adapter.toolbarMinWidth)
        }
        if let raw = root["call_window_min"] {
            guard let minimum = raw as? [String: Any] else { throw LoadError.badField("call_window_min") }
            try number(minimum, "w", "call_window_min.w", &adapter.callWindowMinW)
            try number(minimum, "h", "call_window_min.h", &adapter.callWindowMinH)
        }
        if let raw = root["control_labels"] {
            guard let labels = raw as? [String: Any] else { throw LoadError.badField("control_labels") }
            if let leave = labels["leave"] {
                guard let value = leave as? [String] else { throw LoadError.badField("control_labels.leave") }
                adapter.leaveLabels = value
            }
            if let mute = labels["mute"] {
                guard let value = mute as? [String] else { throw LoadError.badField("control_labels.mute") }
                adapter.muteLabels = value
            }
        }
        return adapter
    }
}

// MARK: - Configuration (CLI)

enum RunMode {
    case serve
    case probe
    case once
    case dumpAx
    case classify
    case replay
    case version
    case help
}

struct Config {
    var mode = RunMode.serve
    var bundlePrefixes: [String]? = nil   // nil = adapter's list
    var selfPid: pid_t = 0
    var appsIntervalMs = 1000
    var windowsIntervalMs = 1000
    var axIntervalMs = 1000
    var rosterIntervalMs = 5000
    var axMode: Bool? = nil               // nil = on if trusted
    var axTimeoutMs = 600
    var axMaxDepth = 32
    var axMaxNodes = 4000
    var adapterPath: String? = nil
    var prompt = false
    var dumpPid: pid_t? = nil
    var dumpDepth = 40
    var dumpOut: String? = nil
    var diagnosticsDir: String? = nil     // where the call-window AX tree is saved when no names are found
    var classifyPath: String? = nil       // --classify-windows <file>: classify windows from JSON, no system access
}

func parseConfig() -> Config {
    var config = Config()
    let args = Array(CommandLine.arguments.dropFirst())
    var index = 0
    func next() -> String? {
        index += 1
        return index < args.count ? args[index] : nil
    }
    func peekInt() -> Int? {
        guard index + 1 < args.count, let n = Int(args[index + 1]) else { return nil }
        index += 1
        return n
    }
    while index < args.count {
        switch args[index] {
        case "--bundle-prefixes":
            if let v = next() {
                let list = v.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
                if !list.isEmpty { config.bundlePrefixes = list }
            }
        case "--self-pid": if let v = next(), let n = Int32(v) { config.selfPid = n }
        case "--apps-interval-ms": if let v = next(), let n = Int(v) { config.appsIntervalMs = max(250, n) }
        case "--windows-interval-ms": if let v = next(), let n = Int(v) { config.windowsIntervalMs = n <= 0 ? 0 : max(250, n) }
        case "--ax-interval-ms": if let v = next(), let n = Int(v) { config.axIntervalMs = max(250, n) }
        case "--roster-interval-ms": if let v = next(), let n = Int(v) { config.rosterIntervalMs = max(1000, n) }
        case "--ax":
            if let v = next() {
                switch v.lowercased() {
                case "on": config.axMode = true
                case "off": config.axMode = false
                default: config.axMode = nil
                }
            }
        case "--ax-timeout-ms": if let v = next(), let n = Int(v) { config.axTimeoutMs = max(50, n) }
        case "--ax-max-depth": if let v = next(), let n = Int(v) { config.axMaxDepth = max(1, n) }
        case "--ax-max-nodes": if let v = next(), let n = Int(v) { config.axMaxNodes = max(10, n) }
        case "--adapter": if let v = next() { config.adapterPath = v }
        case "--prompt": config.prompt = true
        case "--dump-ax":
            config.mode = .dumpAx
            if let n = peekInt() { config.dumpPid = pid_t(n) }
        case "--dump-depth": if let v = next(), let n = Int(v) { config.dumpDepth = max(1, n) }
        case "--dump-out": if let v = next() { config.dumpOut = v }
        case "--diagnostics-dir": if let v = next() { config.diagnosticsDir = v }
        case "--replay-ax":
            config.mode = .replay
            if let v = next() { config.classifyPath = v }
        case "--classify-windows":
            config.mode = .classify
            if let v = next() { config.classifyPath = v }
        case "--probe": config.mode = .probe
        case "--once": config.mode = .once
        case "--version": config.mode = .version
        case "--help", "-h": config.mode = .help
        default:
            diag("ignoring unknown argument: \(args[index])")
        }
        index += 1
    }
    return config
}

let usageText = """
macos-meeting-observer \(observerVersion)
  [--bundle-prefixes com.microsoft.teams]   comma list of bundle id prefixes to watch
  [--self-pid <pid>]                        our app pid; excluded from `apps` (with its children)
  [--apps-interval-ms 1000] [--windows-interval-ms 1000] [--ax-interval-ms 1000] [--roster-interval-ms 5000]
  [--ax on|off] [--ax-timeout-ms 600] [--ax-max-depth 32] [--ax-max-nodes 4000]
  [--adapter <path/to/teams-adapter.json>]  overrides the embedded string tables
  [--prompt]                                ask macOS to show the Accessibility prompt when not trusted
  [--diagnostics-dir <dir>]                 save the call window's AX tree there (once per call) when no names are found
  --dump-ax [pid] [--dump-depth 40] [--dump-out <path>]   dump the AX tree of every watched pid, exit 0
  --replay-ax <dump.ndjson>                 run the speaker rules on a saved dump; prints one `replay` line; exit 0
  --classify-windows <file.json>            classify [{id,title,layer,bounds:{x,y,w,h}}] and print one `windows` line; exit 0
  --probe                                   one hello, apps, windows; exit 0
  --once                                    probe plus one AX pass (roster, active_speaker); exit 0
  --version
"""

// MARK: - Output plumbing

let emitQueue = DispatchQueue(label: "com.mihirshilpi.meetingstracker.meeting-observer.emit")

func nowMs() -> Int64 {
    Int64(Date().timeIntervalSince1970 * 1000)
}

/// One NDJSON line on stdout. `v` and `ts` are added here so every line has them.
func emit(_ event: [String: Any]) {
    var line = event
    line["v"] = 1
    if line["ts"] == nil { line["ts"] = nowMs() }
    guard JSONSerialization.isValidJSONObject(line),
          let data = try? JSONSerialization.data(withJSONObject: line)
    else {
        diag("dropped an event that is not valid JSON: \(line["type"] ?? "?")")
        return
    }
    emitQueue.sync {
        FileHandle.standardOutput.write(data)
        FileHandle.standardOutput.write(Data([0x0a]))
    }
}

/// Free-text diagnostics on stderr (the host logs them).
func diag(_ message: String) {
    guard let data = ("[observer] " + message + "\n").data(using: .utf8) else { return }
    emitQueue.sync {
        FileHandle.standardError.write(data)
    }
}

func jsonOrNull(_ value: String?) -> Any {
    value.map { $0 as Any } ?? NSNull()
}

func jsonOrNull(_ value: Bool?) -> Any {
    value.map { $0 as Any } ?? NSNull()
}

func jsonOrNull(_ value: Int64?) -> Any {
    value.map { $0 as Any } ?? NSNull()
}

// MARK: - Process helpers (libproc)

/// Executable path of a pid, or nil (process gone, or not ours to read).
func executablePath(of pid: pid_t) -> String? {
    var buffer = [CChar](repeating: 0, count: 4096)   // PROC_PIDPATHINFO_MAXSIZE = 4 * MAXPATHLEN
    let length = proc_pidpath(pid, &buffer, UInt32(buffer.count))
    guard length > 0 else { return nil }
    return String(cString: buffer)
}

func parentPid(of pid: pid_t) -> pid_t? {
    var info = proc_bsdinfo()
    let size = Int32(MemoryLayout<proc_bsdinfo>.size)
    let got = proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size)
    guard got == size else { return nil }
    return pid_t(info.pbi_ppid)
}

func allPids() -> [pid_t] {
    let estimate = proc_listallpids(nil, 0)
    guard estimate > 0 else { return [] }
    var pids = [pid_t](repeating: 0, count: Int(estimate) + 64)
    let count = pids.withUnsafeMutableBytes { raw in
        proc_listallpids(raw.baseAddress, Int32(raw.count))
    }
    guard count > 0 else { return [] }
    return Array(pids.prefix(Int(count))).filter { $0 > 0 }
}

/// `root` and every descendant of it (used to keep our own app and its sidecars out of `apps`).
func descendants(of root: pid_t, among pids: [pid_t]) -> Set<pid_t> {
    guard root > 0 else { return [] }
    var parentOf: [pid_t: pid_t] = [:]
    for pid in pids {
        if let parent = parentPid(of: pid) { parentOf[pid] = parent }
    }
    var result: Set<pid_t> = [root]
    var grew = true
    while grew {
        grew = false
        for (pid, parent) in parentOf where !result.contains(pid) && result.contains(parent) {
            result.insert(pid)
            grew = true
        }
    }
    return result
}

// MARK: - Apps

struct WatchedApp {
    let bundleId: String
    let pid: pid_t
    let name: String
    let bundlePath: String?
    var helperPids: [pid_t]
    let launchedAt: Int64?

    func json() -> [String: Any] {
        [
            "bundle_id": bundleId,
            "pid": Int(pid),
            "name": name,
            "helper_pids": helperPids.map { Int($0) },
            "launched_at": jsonOrNull(launchedAt),
        ]
    }

    var familyPids: Set<pid_t> {
        Set(helperPids).union([pid])
    }
}

/// A watched-bundle pattern: a plain prefix ("com.microsoft.teams" also matches "com.microsoft.teams2"), or, ending
/// in "$", the id itself and its dotted children only ("com.apple.Safari$" matches "com.apple.Safari" but not
/// "com.apple.SafariPlatformSupport.Helper").
func bundleMatches(_ id: String, _ pattern: String) -> Bool {
    guard pattern.hasSuffix("$") else { return id.hasPrefix(pattern) }
    let base = String(pattern.dropLast())
    return id == base || id.hasPrefix(base + ".")
}

/// Scans NSWorkspace for apps whose bundle id starts with one of `prefixes`, and maps
/// every running process whose executable lies inside such an app's bundle to it.
func scanWatchedApps(prefixes: [String], selfPid: pid_t) -> [WatchedApp] {
    let running = NSWorkspace.shared.runningApplications.filter { app in
        guard let id = app.bundleIdentifier, !app.isTerminated else { return false }
        return prefixes.contains { bundleMatches(id, $0) }
    }
    guard !running.isEmpty else { return [] }

    let pids = allPids()
    let excluded = selfPid > 0 ? descendants(of: selfPid, among: pids) : []

    // Paths ending in "/" so ".../Microsoft Teams.app" does not match ".../Microsoft Teams.app2".
    func bundleDir(_ app: NSRunningApplication) -> String? {
        guard let path = app.bundleURL?.standardizedFileURL.path else { return nil }
        return path.hasSuffix("/") ? path : path + "/"
    }
    let candidates = running.filter { !excluded.contains($0.processIdentifier) }
    // A helper .app nested inside another watched .app (Teams WebView inside Teams.app)
    // is not an app of its own; its pid is listed as a helper of the outer one.
    let outer = candidates.filter { app in
        guard let dir = bundleDir(app) else { return true }
        return !candidates.contains { other in
            guard other.processIdentifier != app.processIdentifier, let otherDir = bundleDir(other) else { return false }
            return dir != otherDir && dir.hasPrefix(otherDir)
        }
    }

    var paths: [pid_t: String] = [:]
    for pid in pids where !excluded.contains(pid) {
        if let path = executablePath(of: pid) { paths[pid] = path }
    }

    var result: [WatchedApp] = []
    for app in outer {
        let dir = bundleDir(app)
        var helpers: [pid_t] = []
        if let dir {
            for (pid, path) in paths where pid != app.processIdentifier && path.hasPrefix(dir) {
                helpers.append(pid)
            }
        }
        helpers.sort()
        result.append(WatchedApp(
            bundleId: app.bundleIdentifier ?? "",
            pid: app.processIdentifier,
            name: app.localizedName ?? (app.bundleIdentifier ?? ""),
            bundlePath: dir,
            helperPids: helpers,
            launchedAt: app.launchDate.map { Int64($0.timeIntervalSince1970 * 1000) }
        ))
    }
    result.sort { ($0.bundleId, $0.pid) < ($1.bundleId, $1.pid) }
    return result
}

// MARK: - Windows

enum WindowClass: String {
    case main, call, compact, popout, toolbar, stub
    case chatPopout = "chat_popout"
    case sharingIndicator = "sharing_indicator"
    case unknown
}

struct WindowInfo {
    let id: CGWindowID
    let ownerPid: pid_t
    let title: String?
    let bounds: CGRect
    let layer: Int
    let onScreen: Bool
    var cls: WindowClass = .unknown
    var meetingName: String? = nil

    var area: Double { Double(bounds.width * bounds.height) }

    func json(includeClass: Bool = true) -> [String: Any] {
        var out: [String: Any] = [
            "id": Int(id),
            "title": jsonOrNull(title),
            "meeting_name": jsonOrNull(meetingName),
            "bounds": [
                "x": Double(bounds.origin.x), "y": Double(bounds.origin.y),
                "w": Double(bounds.width), "h": Double(bounds.height),
            ],
            "layer": layer,
            "on_screen": onScreen,
        ]
        if includeClass { out["class"] = cls.rawValue }
        return out
    }
}

struct WindowSnapshot {
    let ownerPid: pid_t
    var all: [WindowInfo] = []
    var callWindow: WindowInfo? = nil
    var mainWindow: WindowInfo? = nil
    var compactWindow: WindowInfo? = nil
    var popouts: [WindowInfo] = []
    var toolbar: WindowInfo? = nil
    var sharingIndicator: WindowInfo? = nil
    var titlesAvailable = true

    var sharing: String {
        if toolbar != nil || sharingIndicator != nil { return "local" }
        return titlesAvailable ? "none" : "unknown"
    }

    func json() -> [String: Any] {
        [
            "type": "windows",
            "owner_pid": Int(ownerPid),
            "call_window": callWindow.map { $0.json() as Any } ?? NSNull(),
            "main_window": mainWindow.map { $0.json() as Any } ?? NSNull(),
            "compact_window": compactWindow.map { $0.json() as Any } ?? NSNull(),
            "popout_windows": popouts.map { $0.json() },
            "presenting_toolbar": toolbar.map { $0.json() as Any } ?? NSNull(),
            "sharing": sharing,
            "all": all.map { $0.json() },
        ]
    }
}

/// All on-screen windows, grouped by owner pid.
func listWindows(ownerPids: Set<pid_t>) -> [WindowInfo] {
    guard !ownerPids.isEmpty,
          let raw = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]
    else { return [] }
    var out: [WindowInfo] = []
    for entry in raw {
        guard let ownerNumber = entry[kCGWindowOwnerPID as String] as? NSNumber else { continue }
        let owner = pid_t(ownerNumber.int32Value)
        guard ownerPids.contains(owner) else { continue }
        guard let idNumber = entry[kCGWindowNumber as String] as? NSNumber else { continue }
        var rect = CGRect.zero
        if let boundsDict = entry[kCGWindowBounds as String] as? NSDictionary,
           let parsed = CGRect(dictionaryRepresentation: boundsDict as CFDictionary) {
            rect = parsed
        }
        let title = (entry[kCGWindowName as String] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let layer = (entry[kCGWindowLayer as String] as? NSNumber)?.intValue ?? 0
        let onScreen = (entry[kCGWindowIsOnscreen as String] as? NSNumber)?.boolValue ?? true
        out.append(WindowInfo(id: CGWindowID(idNumber.uint32Value), ownerPid: owner, title: title,
                              bounds: rect, layer: layer, onScreen: onScreen))
    }
    return out
}

final class WindowClassifier {
    let adapter: Adapter
    private let chatPopRegex: NSRegularExpression?

    init(adapter: Adapter) {
        self.adapter = adapter
        let suffix = NSRegularExpression.escapedPattern(for: adapter.titleSuffix)
        chatPopRegex = try? NSRegularExpression(pattern: "^[^,|]+, [^,|]+(\(suffix))?$")
    }

    func meetingName(_ title: String?) -> String? {
        guard var name = title else { return nil }
        if !adapter.titleSuffix.isEmpty, name.hasSuffix(adapter.titleSuffix) {
            name = String(name.dropLast(adapter.titleSuffix.count))
        }
        name = name.trimmingCharacters(in: .whitespaces)
        return name.isEmpty ? nil : name
    }

    private func isChatPopout(_ title: String) -> Bool {
        guard let regex = chatPopRegex else { return false }
        let range = NSRange(title.startIndex..<title.endIndex, in: title)
        return regex.firstMatch(in: title, options: [], range: range) != nil
    }

    private func isMain(_ title: String) -> Bool {
        if title == adapter.mainTitle { return true }
        return adapter.mainPrefixes.contains { title.hasPrefix($0) }
    }

    /// Classifies the windows of one app family (app pid + helper pids). Rules: BACKEND-SPEC 2.2.4.
    func classify(ownerPid: pid_t, windows input: [WindowInfo]) -> WindowSnapshot {
        var snapshot = WindowSnapshot(ownerPid: ownerPid)
        let titlesAvailable = input.isEmpty || input.contains { $0.title != nil }
        snapshot.titlesAvailable = titlesAvailable
        let compactMaxArea = 320.0 * 240.0 * 4.0
        var callCandidates: [Int] = []
        var windows = input

        for index in windows.indices {
            let w = Double(windows[index].bounds.width)
            let h = Double(windows[index].bounds.height)
            let layer = windows[index].layer
            let area = w * h
            let title = windows[index].title ?? ""
            let isStub = area < 10_000 || w < 200 || h < 200
            let isToolbar = layer >= adapter.toolbarMinLayer && layer > 0 && h <= adapter.toolbarMaxHeight && w >= adapter.toolbarMinWidth

            let isSharingIndicator = adapter.sharingIndicatorTitles.contains {
                $0.caseInsensitiveCompare(title) == .orderedSame
            }

            var cls = WindowClass.unknown
            if isSharingIndicator {
                // Before every size/layer rule: whatever its geometry, it must never become the call window.
                cls = .sharingIndicator
            } else if isToolbar {
                cls = .toolbar
            } else if isStub {
                cls = .stub
            } else if layer != 0 {
                cls = .unknown
            } else if !titlesAvailable {
                if w >= adapter.callWindowMinW && h >= adapter.callWindowMinH { callCandidates.append(index) }
            } else if title.isEmpty {
                cls = .unknown
            } else if isMain(title) {
                cls = .main
            } else if isChatPopout(title) {
                cls = .chatPopout
            } else if area < compactMaxArea && adapter.compactTitles.contains(where: { title.hasPrefix($0) }) {
                cls = .compact
            } else {
                callCandidates.append(index)
            }
            windows[index].cls = cls
        }

        callCandidates.sort { windows[$0].area > windows[$1].area }
        if !titlesAvailable {
            // Same rule as the keyframes helper: the largest big layer-0 window is the call.
            if let first = callCandidates.first { windows[first].cls = .call }
        } else {
            for (rank, index) in callCandidates.enumerated() {
                windows[index].cls = rank == 0 ? .call : .popout
                windows[index].meetingName = meetingName(windows[index].title)
            }
        }

        snapshot.all = windows
        snapshot.callWindow = windows.first { $0.cls == .call }
        snapshot.mainWindow = windows.filter { $0.cls == .main }.max { $0.area < $1.area }
        snapshot.compactWindow = windows.first { $0.cls == .compact }
        snapshot.popouts = windows.filter { $0.cls == .popout }
        snapshot.toolbar = windows.filter { $0.cls == .toolbar }.max { $0.area < $1.area }
        snapshot.sharingIndicator = windows.first { $0.cls == .sharingIndicator }
        return snapshot
    }
}

/// Whether an AX window title is one of Teams' main (non-meeting) windows, by the adapter's tables.
func classifierIsMainTitle(_ title: String) -> Bool {
    let adapter = currentAdapter
    if title == adapter.mainTitle { return true }
    let bare = title.hasSuffix(adapter.titleSuffix) ? String(title.dropLast(adapter.titleSuffix.count)) : title
    return adapter.mainPrefixes.contains { bare.hasPrefix($0) }
}

// MARK: - Accessibility primitives

// Private but long-stable HIServices call (used by window managers such as
// AltTab and Rectangle): the CGWindowID behind an AX window. Matching by id is
// exact; findAXWindow falls back to title and frame when it fails.
@_silgen_name("_AXUIElementGetWindow")
func _AXUIElementGetWindow(_ element: AXUIElement, _ windowId: UnsafeMutablePointer<CGWindowID>) -> AXError

func axIsTrusted(prompt: Bool) -> Bool {
    let key = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
    return AXIsProcessTrustedWithOptions([key: prompt] as CFDictionary)
}

/// Sets the two attributes that make Chromium (Teams' Edge WebView) build its platform AX tree.
func axAssertEnablement(_ app: AXUIElement) {
    _ = AXUIElementSetAttributeValue(app, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)
    _ = AXUIElementSetAttributeValue(app, "AXManualAccessibility" as CFString, kCFBooleanTrue)
}

struct AXRead {
    var value: CFTypeRef?
    var error: AXError
}

func axCopy(_ element: AXUIElement, _ attribute: String) -> AXRead {
    var value: CFTypeRef?
    let error = AXUIElementCopyAttributeValue(element, attribute as CFString, &value)
    return AXRead(value: error == .success ? value : nil, error: error)
}

func axString(_ element: AXUIElement, _ attribute: String) -> String? {
    guard let value = axCopy(element, attribute).value, CFGetTypeID(value) == CFStringGetTypeID() else { return nil }
    let string = (value as! CFString) as String
    return string.isEmpty ? nil : string
}

func axElements(_ element: AXUIElement, _ attribute: String) -> [AXUIElement] {
    guard let value = axCopy(element, attribute).value, CFGetTypeID(value) == CFArrayGetTypeID() else { return [] }
    return (value as? [AXUIElement]) ?? []
}

func axFrame(_ element: AXUIElement) -> CGRect? {
    guard let posValue = axCopy(element, kAXPositionAttribute).value,
          let sizeValue = axCopy(element, kAXSizeAttribute).value,
          CFGetTypeID(posValue) == AXValueGetTypeID(), CFGetTypeID(sizeValue) == AXValueGetTypeID()
    else { return nil }
    var point = CGPoint.zero
    var size = CGSize.zero
    guard AXValueGetValue(posValue as! AXValue, .cgPoint, &point),
          AXValueGetValue(sizeValue as! AXValue, .cgSize, &size)
    else { return nil }
    return CGRect(origin: point, size: size)
}

/// The attributes read for every node in one IPC round trip.
let nodeAttributes = ["AXRole", "AXSubrole", "AXTitle", "AXDescription", "AXValue", "AXHelp", "AXChildren",
                      "AXDOMIdentifier", "AXDOMClassList"]

struct AXNodeInfo {
    var role = ""
    var subrole: String?
    var title: String?
    var description: String?
    var value: String?
    var help: String?
    var children: [AXUIElement] = []
    var domId: String?
    var domClasses: [String] = []
    var error: AXError = .success
}

func axReadNode(_ element: AXUIElement) -> AXNodeInfo {
    var info = AXNodeInfo()
    var values: CFArray?
    let error = AXUIElementCopyMultipleAttributeValues(element, nodeAttributes as CFArray, AXCopyMultipleAttributeOptions(rawValue: 0), &values)
    info.error = error
    if error == .cannotComplete { return info }
    guard error == .success, let array = values as? [AnyObject], array.count == nodeAttributes.count else {
        // Some elements refuse the batched call; read the essentials one by one.
        info.role = axString(element, "AXRole") ?? ""
        info.subrole = axString(element, "AXSubrole")
        info.title = axString(element, "AXTitle")
        info.description = axString(element, "AXDescription")
        info.value = axString(element, "AXValue")
        info.children = axElements(element, "AXChildren")
        info.domId = axString(element, "AXDOMIdentifier")
        if let value = axCopy(element, "AXDOMClassList").value, CFGetTypeID(value) == CFArrayGetTypeID() {
            info.domClasses = (value as? [String]) ?? []
        }
        if !info.role.isEmpty { info.error = .success }
        return info
    }

    func string(_ index: Int) -> String? {
        let object = array[index] as CFTypeRef
        guard CFGetTypeID(object) == CFStringGetTypeID() else { return nil }
        let s = (object as! CFString) as String
        return s.isEmpty ? nil : s
    }
    info.role = string(0) ?? ""
    info.subrole = string(1)
    info.title = string(2)
    info.description = string(3)
    info.value = string(4)
    info.help = string(5)
    let childrenObject = array[6] as CFTypeRef
    if CFGetTypeID(childrenObject) == CFArrayGetTypeID() {
        info.children = (childrenObject as? [AXUIElement]) ?? []
    }
    info.domId = string(7)
    let classesObject = array[8] as CFTypeRef
    if CFGetTypeID(classesObject) == CFArrayGetTypeID() {
        info.domClasses = (classesObject as? [String]) ?? []
    }
    // Large containers (chat history, big galleries): only what is on screen.
    if info.children.count > 64 {
        let visible = axElements(element, "AXVisibleChildren")
        if !visible.isEmpty { info.children = visible }
    }
    return info
}

// MARK: - Label parsing (tiles and roster rows)

struct ParsedLabel {
    var name: String
    var muted: Bool?
    var speaking: Bool?
    var role: String?
    var stateCount: Int
}

final class LabelParser {
    let adapter: Adapter
    private let states: [String]
    private let roles: [String]

    init(adapter: Adapter) {
        self.adapter = adapter
        // Longest first so "not speaking" wins over "speaking" and "unmuted" over "muted".
        states = adapter.stateSuffixes.sorted { $0.count > $1.count }
        roles = adapter.roleSuffixes.sorted { $0.count > $1.count }
    }

    /// `^(name)(, (state|role))*$`, case-insensitive suffixes, stripped right to left.
    func parse(_ label: String, allowRoles: Bool) -> ParsedLabel? {
        var rest = label.trimmingCharacters(in: .whitespacesAndNewlines)
        var parsed = ParsedLabel(name: "", muted: nil, speaking: nil, role: nil, stateCount: 0)
        var progress = true
        while progress {
            progress = false
            for state in states {
                let suffix = ", " + state
                if rest.count > suffix.count, rest.lowercased().hasSuffix(suffix.lowercased()) {
                    rest = String(rest.dropLast(suffix.count))
                    parsed.stateCount += 1
                    switch state.lowercased() {
                    case "muted": if parsed.muted == nil { parsed.muted = true }
                    case "unmuted": if parsed.muted == nil { parsed.muted = false }
                    case "speaking": if parsed.speaking == nil { parsed.speaking = true }
                    case "not speaking": if parsed.speaking == nil { parsed.speaking = false }
                    default: break
                    }
                    progress = true
                    break
                }
            }
            if progress || !allowRoles { continue }
            for role in roles {
                let suffix = ", " + role
                if rest.count > suffix.count, rest.lowercased().hasSuffix(suffix.lowercased()) {
                    rest = String(rest.dropLast(suffix.count))
                    if parsed.role == nil { parsed.role = role }
                    parsed.stateCount += 1
                    progress = true
                    break
                }
            }
        }
        parsed.name = rest.trimmingCharacters(in: .whitespacesAndNewlines)
        return parsed.name.isEmpty ? nil : parsed
    }

    func isSelf(_ label: String) -> Bool {
        adapter.selfMarkers.contains { !$0.isEmpty && label.contains($0) }
    }

    /// A label of the meeting window that stands where a name is looked for but is not a participant.
    func isNonPerson(_ label: String) -> Bool {
        let lower = label.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return adapter.nonPersonLabels.contains { $0.lowercased() == lower }
    }

    /// Labels that are UI chrome, never a person.
    func isChrome(_ label: String) -> Bool {
        let lower = label.lowercased()
        if adapter.leaveLabels.contains(where: { $0.lowercased() == lower }) { return true }
        if adapter.muteLabels.contains(where: { $0.lowercased() == lower }) { return true }
        if adapter.galleryMarkers.contains(where: { lower.contains($0.lowercased()) }) { return true }
        if adapter.rosterMarkers.contains(where: { lower.contains($0.lowercased()) }) { return true }
        return label.count > 80
    }
}

// MARK: - Tree walk

struct Participant: Equatable {
    var name: String
    var muted: Bool?
    var speaking: Bool?
    var role: String?

    func json() -> [String: Any] {
        ["name": name, "muted": jsonOrNull(muted), "speaking": jsonOrNull(speaking), "role": jsonOrNull(role)]
    }
}

/// One node of a walked tree, reduced to what the speaker rules need. `path` is the child-index path from the
/// walk root ("r0.3.1"); a node's parent is its path minus the last component. The same shape is rebuilt from a
/// saved dump by `--replay-ax`, so the rules can be run on a recorded tree.
struct TreeRecord {
    var path: String
    var role: String
    var label: String?        // AXDescription, else AXTitle
    var value: String?
    var domClasses: [String]
}

struct SolvedSpeakers {
    var names: [String] = []      // other participants with the speaking mark, in tree order
    var selfSpeaking = false
    var markers = 0               // nodes carrying a speaking class (named or not)
    var unnamedMarkers = 0
}

/// Who has the speaking mark. Pure: no AX calls.
///
/// A node carrying one of `adapter.speakingClasses` belongs to the tile of the participant who is talking. The
/// name is not on that node, so it is looked for (1) on the node and its ancestors, nearest first, up to the web
/// area, and failing that (2) in the text nodes inside the nearest enclosing ancestors. A label is read as
/// "Name, more, more": the name is what precedes the first comma.
func solveSpeakers(records: [TreeRecord], parser: LabelParser) -> SolvedSpeakers {
    var solved = SolvedSpeakers()
    let marks = Set(parser.adapter.speakingClasses.filter { !$0.isEmpty })
    guard !marks.isEmpty else { return solved }
    var byPath: [String: Int] = [:]
    for (index, record) in records.enumerated() { byPath[record.path] = index }

    func parent(_ path: String) -> String? {
        guard let dot = path.lastIndex(of: ".") else { return nil }
        return String(path[..<dot])
    }
    enum Candidate { case person(String), me, none, stage }
    func candidate(_ text: String?) -> Candidate {
        guard let text else { return .none }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty || trimmed.contains(" | ") { return .none }   // window titles
        if parser.isSelf(trimmed) { return .me }
        if parser.isNonPerson(trimmed) { return .stage }
        // Judge the name, not the whole label. A tile reads "Name, video is on, Has control of …, Context menu
        // is available": with the camera on that contains the gallery word "video" and runs past 80 characters,
        // so the whole label used to be thrown out as chrome and the search went on up to the stage landmark,
        // whose label then became the speaker ("Shared content view", real meetings 2026-11-19 to 2026-12-04).
        let head = trimmed.split(separator: ",", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? trimmed
        let name = head.trimmingCharacters(in: .whitespacesAndNewlines)
        if parser.isNonPerson(name) { return .stage }
        // A person, not a sentence or a control: letters present, short, at most five words.
        guard name.count >= 2, name.count <= 60, name.split(separator: " ").count <= 5,
              name.rangeOfCharacter(from: .letters) != nil
        else { return .none }
        if parser.isChrome(name) { return .none }
        return .person(name)
    }

    var seen = Set<String>()
    for record in records where !marks.isDisjoint(with: record.domClasses) {
        solved.markers += 1
        var found = Candidate.none
        // (1) the node and its ancestors
        var chain: [String] = []
        var cursor: String? = record.path
        while let path = cursor, chain.count < 10, let index = byPath[path] {
            let node = records[index]
            if node.role == "AXWebArea" || node.role == "AXWindow" { break }
            let here = candidate(node.label)
            // The stage landmark encloses every tile: nothing above it names the speaker.
            if case .stage = here { break }
            chain.append(path)
            if case .none = found { found = here }
            cursor = parent(path)
        }
        // (2) text inside the nearest enclosing ancestors (the tile), smallest enclosure first
        if case .none = found {
            for ancestor in chain.dropFirst().prefix(4) {
                let prefix = ancestor + "."
                for node in records where node.path.hasPrefix(prefix) && node.role == "AXStaticText" {
                    found = candidate(node.value ?? node.label)
                    if case .stage = found { found = .none }
                    if case .none = found { continue }
                    break
                }
                if case .none = found { continue }
                break
            }
        }
        switch found {
        case .person(let name):
            if seen.insert(name.lowercased()).inserted { solved.names.append(name) }
        case .me:
            solved.selfSpeaking = true
        case .none, .stage:
            solved.unnamedMarkers += 1
        }
    }
    return solved
}

struct WalkResult {
    var records: [TreeRecord] = []
    var tiles: [Participant] = []
    var selfTiles = 0
    var rosterRows: [Participant] = []
    var foundWebArea = false
    var foundWindow = false
    var nodes = 0
    var truncated = false
    var timedOut = false
    var hasLeaveControl = false
    var hasJoinControl = false
    var hasHoldControl = false
    var hasStopSharing = false
}

/// Breadth-first walk of one AX subtree collecting tiles and People-pane rows.
func walkMeetingTree(root: AXUIElement, rootPath: String, parser: LabelParser, maxDepth: Int, maxNodes: Int, result: inout WalkResult) {
    struct Item {
        let element: AXUIElement
        let depth: Int
        let inGallery: Bool
        let inRoster: Bool
        let path: String
        let insideTile: Bool    // under a node already taken as a tile or roster row
    }
    let adapter = parser.adapter
    let tileRoles = Set(adapter.tileRoles)
    var queue: [Item] = [Item(element: root, depth: 0, inGallery: false, inRoster: false, path: rootPath, insideTile: false)]
    var head = 0
    var timeouts = 0

    func containsAny(_ text: String?, _ markers: [String]) -> Bool {
        guard let text, !text.isEmpty else { return false }
        let lower = text.lowercased()
        return markers.contains { !$0.isEmpty && lower.contains($0.lowercased()) }
    }

    while head < queue.count {
        if result.nodes >= maxNodes {
            result.truncated = true
            break
        }
        let item = queue[head]
        head += 1
        result.nodes += 1
        let node = axReadNode(item.element)
        if node.error == .cannotComplete {
            timeouts += 1
            if timeouts >= 3 { result.timedOut = true; break }
            continue
        }
        if node.role == "AXWebArea" { result.foundWebArea = true }
        result.records.append(TreeRecord(path: item.path, role: node.role, label: node.description ?? node.title,
                                         value: node.value, domClasses: node.domClasses))

        let ownText = node.description ?? node.title
        let label: String? = {
            if let own = ownText { return own }
            guard tileRoles.contains(node.role) || item.inRoster else { return nil }
            return firstStaticText(under: node.children, depth: 3) ?? node.help
        }()

        if node.role == "AXButton", let text = ownText,
           adapter.leaveLabels.contains(where: { $0.caseInsensitiveCompare(text) == .orderedSame }) {
            result.hasLeaveControl = true
        }
        // Other call-state buttons, matched by exact label. "Stop sharing" is in the presenting dumps of
        // 2026-12-03 (Teams hides Leave while the user shares); "Join now" and "Resume" are Teams' English labels
        // for the pre-join screen and a held call and have not been seen in a dump yet.
        if node.role == "AXButton", let text = ownText {
            let lower = text.lowercased()
            if lower == "join now" { result.hasJoinControl = true }
            if lower == "resume" { result.hasHoldControl = true }
            if lower == "stop sharing" { result.hasStopSharing = true }
        }

        let isRosterContainer = ["AXOutline", "AXList", "AXTable"].contains(node.role)
            && (containsAny(node.description, adapter.rosterMarkers) || containsAny(node.title, adapter.rosterMarkers))
        let isGalleryContainer = !tileRoles.contains(node.role) && containsAny(ownText, adapter.galleryMarkers)
        let inRoster = item.inRoster || isRosterContainer
        let inGallery = item.inGallery || isGalleryContainer

        var consumed = false
        if let label, !item.insideTile {
            let isRow = node.role == "AXRow" || node.role == "AXOutlineRow" || node.subrole == "AXOutlineRow"
            if item.inRoster && isRow {
                if parser.isSelf(label) {
                    consumed = true
                } else if !parser.isChrome(label), let parsed = parser.parse(label, allowRoles: true) {
                    result.rosterRows.append(Participant(name: parsed.name, muted: parsed.muted, speaking: parsed.speaking, role: parsed.role))
                    consumed = true
                }
            } else if tileRoles.contains(node.role) && !parser.isChrome(label) {
                // A label with a state suffix is a tile anywhere; without one only inside a
                // gallery container, and never a plain button (gallery chrome is buttons).
                if let parsed = parser.parse(label, allowRoles: false),
                   parsed.stateCount > 0 || (item.inGallery && node.role != "AXButton") {
                    if parser.isSelf(label) {
                        result.selfTiles += 1
                    } else {
                        result.tiles.append(Participant(name: parsed.name, muted: parsed.muted, speaking: parsed.speaking, role: nil))
                    }
                    consumed = true
                }
            }
        }
        // A tile's own subtree holds no further tiles, but the speaking mark can sit inside it.
        if item.depth >= maxDepth { continue }
        for (offset, child) in node.children.enumerated() {
            queue.append(Item(element: child, depth: item.depth + 1, inGallery: inGallery, inRoster: inRoster,
                              path: "\(item.path).\(offset)", insideTile: item.insideTile || consumed))
        }
    }
}

func firstStaticText(under children: [AXUIElement], depth: Int) -> String? {
    guard depth > 0 else { return nil }
    for child in children.prefix(16) {
        let role = axString(child, "AXRole") ?? ""
        if role == "AXStaticText", let value = axString(child, "AXValue") ?? axString(child, "AXTitle") {
            return value
        }
    }
    for child in children.prefix(16) {
        if let text = firstStaticText(under: axElements(child, "AXChildren"), depth: depth - 1) { return text }
    }
    return nil
}

/// The AX window of `app` that is the CG window `target` (by id, then title, then frame).
func findAXWindow(app: AXUIElement, target: WindowInfo) -> AXUIElement? {
    let windows = axElements(app, "AXWindows")
    for window in windows {
        var id: CGWindowID = 0
        if _AXUIElementGetWindow(window, &id) == .success, id == target.id { return window }
    }
    if let title = target.title {
        if let match = windows.first(where: { axString($0, "AXTitle") == title }) { return match }
    }
    for window in windows {
        if let frame = axFrame(window),
           abs(frame.origin.x - target.bounds.origin.x) <= 4, abs(frame.origin.y - target.bounds.origin.y) <= 4,
           abs(frame.width - target.bounds.width) <= 4, abs(frame.height - target.bounds.height) <= 4 {
            return window
        }
    }
    return nil
}

// MARK: - AX controller (runs only on its own serial queue; the main run loop never blocks on AX)

/// What the AX side needs from the window side, handed over under a lock.
struct AXTarget {
    let appPid: pid_t
    let helperPids: [pid_t]
    let callWindow: WindowInfo?
    var sharing = false                 // the user is presenting (toolbar or sharing indicator)
    var skipWindowIds: Set<CGWindowID> = []   // main (chat/calendar) windows: never walked for speakers
}

final class AXController: @unchecked Sendable {
    private let config: Config
    private let parser: LabelParser
    let queue = DispatchQueue(label: "com.mihirshilpi.meetingstracker.meeting-observer.ax")
    private var timer: DispatchSourceTimer?

    // All below: only touched on `queue`.
    private var enabled: Bool
    private var trusted = false
    private var reportedUntrusted = false
    private var enabledAt: [pid_t: Date] = [:]          // when the enablement attributes were first set
    private var emptyPolls = 0
    private var available: Bool? = nil                  // last ax_status sent
    private var lastStatusReason: String? = nil
    private var backoffUntil = Date.distantPast
    private var lastRosterKey: String?
    private var lastRosterEmit = Date.distantPast
    private var lastSpeaker: String?? = nil              // nil = never emitted
    private var lastSpeakerConfidence = ""
    private var lastSpeakerAvailable = true
    private var lastSpeakerEmit = Date.distantPast
    private var tileLabels: [String: (key: String, changedAt: Date)] = [:]
    private var lastTick = Date.distantPast
    private var lastRosterWalk = Date.distantPast
    private var lastControlsKey = ""
    private var forceRoster = false
    private var hadCallWindow = false
    private var dumpedCallWindows: Set<CGWindowID> = []  // one diagnostics dump per call window
    private var firstSpeakerDumps: Set<CGWindowID> = []
    private var layoutDumps: Set<String> = []
    private var pendingLayout = ""
    private var pendingLayoutTicks = 0
    private var knownNames: [String] = []                // everyone resolved in this call so far (insertion order)
    private var domSolvedNames: Set<String> = []         // lowercased; speaking came from the DOM class this tick

    private let targetsLock = NSLock()
    private var targets: [AXTarget] = []

    init(config: Config) {
        self.config = config
        let adapter = currentAdapter
        parser = LabelParser(adapter: adapter)
        enabled = config.axMode ?? true
    }

    func setTargets(_ newTargets: [AXTarget]) {
        targetsLock.lock()
        targets = newTargets
        targetsLock.unlock()
    }

    private func currentTargets() -> [AXTarget] {
        targetsLock.lock()
        defer { targetsLock.unlock() }
        return targets
    }

    func start() {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + .milliseconds(200), repeating: .milliseconds(min(config.axIntervalMs, 1000)))
        timer.setEventHandler { [weak self] in self?.tick(force: false) }
        timer.resume()
        self.timer = timer
    }

    func setEnabled(_ on: Bool) {
        queue.async {
            guard self.enabled != on else { return }
            self.enabled = on
            diag("ax \(on ? "on" : "off")")
            if on {
                self.available = nil
                self.emptyPolls = 0
                self.backoffUntil = .distantPast
                self.tick(force: true)
            } else {
                self.sendStatus(available: false, reason: "disabled", webAreaPid: nil)
                self.emitSpeaker(name: nil, confidence: "none", available: false, force: true)
            }
        }
    }

    func rosterNow() {
        queue.async {
            self.forceRoster = true
            self.backoffUntil = .distantPast
            self.tick(force: true)
        }
    }

    /// One synchronous pass for `--once`: waits for Chromium after enabling (2 s).
    func runOnce() {
        queue.sync {
            self.trusted = axIsTrusted(prompt: false)
            if self.trusted {
                for target in self.currentTargets() where target.callWindow != nil {
                    for pid in [target.appPid] + target.helperPids { self.prepare(pid: pid) }
                }
            }
        }
        if queue.sync(execute: { self.trusted }) && currentTargets().contains(where: { $0.callWindow != nil }) {
            Thread.sleep(forTimeInterval: 2.1)
        }
        queue.sync {
            self.forceRoster = true
            self.tick(force: true)
            if self.lastRosterKey == nil {
                // Nothing was emitted (no call window): say so explicitly.
                self.emitRoster(tiles: [], rows: [], truncated: false, available: false, force: true)
            }
            if self.lastSpeaker == nil {
                self.emitSpeaker(name: nil, confidence: "none", available: false, force: true)
            }
        }
    }

    // MARK: per-tick work

    private func prepare(pid: pid_t) {
        let app = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(app, Float(config.axTimeoutMs) / 1000)
        axAssertEnablement(app)
        if enabledAt[pid] == nil {
            enabledAt[pid] = Date()
            // Asking for roles is what flips Chromium into its basic AX mode.
            for window in axElements(app, "AXWindows") { _ = axString(window, "AXRole") }
        }
    }

    private func tick(force: Bool) {
        let now = Date()
        if !force {
            let slow = lastStatusReason == "empty_tree" ? 2.0 : 10.0
            let interval = available == false ? slow : Double(config.axIntervalMs) / 1000
            if now.timeIntervalSince(lastTick) < interval - 0.05 { return }
            if now < backoffUntil { return }
        }
        lastTick = now

        guard enabled else { return }
        let wasTrusted = trusted
        trusted = AXIsProcessTrusted()
        if !trusted {
            if !reportedUntrusted {
                reportedUntrusted = true
                emit(["type": "error", "code": "permission_denied", "permission": "accessibility",
                      "message": "Accessibility permission is not granted; roster and active speaker are unavailable. Windows and apps keep working."])
                sendStatus(available: false, reason: "not_trusted", webAreaPid: nil)
                emitRoster(tiles: [], rows: [], truncated: false, available: false, force: true)
                emitSpeaker(name: nil, confidence: "none", available: false, force: true)
            }
            return
        }
        if !wasTrusted && reportedUntrusted {
            diag("accessibility permission granted")
            reportedUntrusted = false
            available = nil
        }

        let calls = currentTargets().filter { $0.callWindow != nil }
        guard !calls.isEmpty else {
            if hadCallWindow {
                hadCallWindow = false
                emptyPolls = 0
                lastControlsKey = ""
                tileLabels.removeAll()
                knownNames.removeAll()
                layoutDumps.removeAll()
                emitSpeaker(name: nil, confidence: "none", available: available ?? true, force: true)
            }
            return
        }
        hadCallWindow = true

        var result = WalkResult()
        var webAreaPid: pid_t? = nil
        var walkedRoots: [(pid: pid_t, element: AXUIElement)] = []
        for target in calls {
            guard let callWindow = target.callWindow else { continue }
            var ready = true
            for pid in [target.appPid] + target.helperPids {
                prepare(pid: pid)
                if let since = enabledAt[pid], now.timeIntervalSince(since) < 2.0 { ready = false }
            }
            guard ready else { return }   // Chromium needs ~2 s after enablement

            for pid in [target.appPid] + target.helperPids {
                let app = AXUIElementCreateApplication(pid)
                AXUIElementSetMessagingTimeout(app, Float(config.axTimeoutMs) / 1000)
                var roots: [AXUIElement] = []
                if let window = findAXWindow(app: app, target: callWindow) {
                    roots = [window]
                } else if pid != target.appPid {
                    roots = axElements(app, "AXWindows")
                }
                // While the user presents, Teams shrinks the meeting to a small floating window and the big
                // one goes away or is minimised; which of them carries the tiles is not fixed. Walk every other
                // window of the app except the main (chat/calendar) ones. AXWindows lists minimised windows too.
                if pid == target.appPid {
                    for window in axElements(app, "AXWindows") where !roots.contains(where: { CFEqual($0, window) }) {
                        var id: CGWindowID = 0
                        if _AXUIElementGetWindow(window, &id) == .success, target.skipWindowIds.contains(id) { continue }
                        if let title = axString(window, "AXTitle"), classifierIsMainTitle(title) { continue }
                        roots.append(window)
                    }
                }
                if roots.isEmpty { continue }
                result.foundWindow = true
                let hadWebArea = result.foundWebArea
                for root in roots {
                    let rootPath = "r\(walkedRoots.count)"
                    walkedRoots.append((pid: pid, element: root))
                    walkMeetingTree(root: root, rootPath: rootPath, parser: parser, maxDepth: config.axMaxDepth,
                                    maxNodes: config.axMaxNodes, result: &result)
                }
                if !hadWebArea && result.foundWebArea && webAreaPid == nil { webAreaPid = pid }
                if !result.tiles.isEmpty || !result.rosterRows.isEmpty
                    || result.records.contains(where: { !Set(parser.adapter.speakingClasses).isDisjoint(with: $0.domClasses) }) { break }
            }
        }

        // What the call window's buttons say about the call's state; the detector uses it to tell the pre-join
        // screen from the call when window titles alone cannot. Sent on change only.
        if result.foundWindow && !result.timedOut {
            let controls: [String: Any] = [
                "type": "call_controls", "leave": result.hasLeaveControl, "join": result.hasJoinControl,
                "hold": result.hasHoldControl, "presenting": result.hasStopSharing,
            ]
            let key = "\(result.hasLeaveControl)\(result.hasJoinControl)\(result.hasHoldControl)\(result.hasStopSharing)"
            if key != lastControlsKey {
                lastControlsKey = key
                emit(controls)
            }
        }

        // Speaking marks (DOM class) on top of whatever the label rules found.
        let solved = solveSpeakers(records: result.records, parser: parser)
        domSolvedNames = Set(solved.names.map { $0.lowercased() })
        for name in solved.names {
            if let at = result.tiles.firstIndex(where: { $0.name.caseInsensitiveCompare(name) == .orderedSame }) {
                result.tiles[at].speaking = true
            } else {
                result.tiles.append(Participant(name: name, muted: nil, speaking: true, role: nil))
            }
        }
        if solved.selfSpeaking { result.selfTiles += 1 }
        let hadNames = !knownNames.isEmpty
        for person in result.tiles + result.rosterRows
        where !knownNames.contains(where: { $0.caseInsensitiveCompare(person.name) == .orderedSame }) {
            knownNames.append(person.name)
        }
        // People who are in the call but silent right now leave no trace in the tree once names come from the
        // speaking mark alone; keep them in the roster for the rest of the call.
        for name in knownNames where !result.tiles.contains(where: { $0.name.caseInsensitiveCompare(name) == .orderedSame }) {
            result.tiles.append(Participant(name: name, muted: nil, speaking: false, role: nil))
        }
        if !hadNames, !knownNames.isEmpty, parser.adapter.dumpOnFirstSpeaker, let dir = config.diagnosticsDir,
           let callWindow = calls.first?.callWindow, firstSpeakerDumps.insert(callWindow.id).inserted, !walkedRoots.isEmpty {
            if let path = saveDiagnosticsDump(dir: dir, roots: walkedRoots, reason: "first_speaker", windowTitle: callWindow.meetingName) {
                emit(["type": "ax_dump", "path": path, "reason": "first_speaker", "nodes_walked": result.nodes])
            }
        }

        // The tree looks different when the user starts or stops presenting, or the meeting moves to another
        // window. Keep one tree per layout (at most four per call) so rules can be checked for each.
        if let dir = config.diagnosticsDir, let target = calls.first, !walkedRoots.isEmpty, !knownNames.isEmpty {
            let layout = "\(target.callWindow?.id ?? 0)|\(target.sharing)|\(walkedRoots.count)"
            if layout == pendingLayout { pendingLayoutTicks += 1 } else { pendingLayout = layout; pendingLayoutTicks = 0 }
            if pendingLayoutTicks == 5, !layoutDumps.contains(layout), layoutDumps.count < 4 {
                layoutDumps.insert(layout)
                // The first layout of a call is already covered by the first_speaker dump.
                if layoutDumps.count > 1 || !parser.adapter.dumpOnFirstSpeaker {
                    let reason = target.sharing ? "layout_presenting" : "layout_changed"
                    if let path = saveDiagnosticsDump(dir: dir, roots: walkedRoots, reason: reason, windowTitle: target.callWindow?.meetingName) {
                        emit(["type": "ax_dump", "path": path, "reason": reason, "nodes_walked": result.nodes])
                    }
                }
            }
        }

        if result.tiles.isEmpty && result.rosterRows.isEmpty && result.selfTiles == 0 {
            emptyPolls += 1
            let reason = result.timedOut ? "timeout" : (!result.foundWindow || !result.foundWebArea ? "no_webarea" : "empty_tree")
            // Names now come from whoever is talking, so a readable tree is legitimately empty until someone
            // other than the user speaks: give that 45 polls before calling it a failure.
            if emptyPolls >= (reason == "empty_tree" ? 45 : 10) && available != false {
                if result.timedOut { emitError(code: "ax_timeout", message: "AX messaging timed out walking the call window") }
                sendStatus(available: false, reason: reason, webAreaPid: webAreaPid)
                emitRoster(tiles: [], rows: [], truncated: result.truncated, available: false, force: true)
                emitSpeaker(name: nil, confidence: "none", available: false, force: true)
                // The tree is there but nothing in it matched: keep what Teams actually exposes, so the
                // adapter can be written against it instead of guessed.
                if let dir = config.diagnosticsDir, let callWindow = calls.first?.callWindow,
                   !dumpedCallWindows.contains(callWindow.id), !walkedRoots.isEmpty {
                    dumpedCallWindows.insert(callWindow.id)
                    if let path = saveDiagnosticsDump(dir: dir, roots: walkedRoots, reason: reason, windowTitle: callWindow.meetingName) {
                        emit(["type": "ax_dump", "path": path, "reason": reason, "nodes_walked": result.nodes])
                    }
                }
                backoffUntil = now.addingTimeInterval(reason == "empty_tree" ? 2 : 10)
            } else if available == false {
                // A readable tree with nobody talking yet looks the same as one we cannot parse: keep looking
                // often, or the first speaker is found up to 10 s late.
                backoffUntil = now.addingTimeInterval(lastStatusReason == "empty_tree" ? 2 : 10)
            }
            return
        }
        emptyPolls = 0
        if available != true {
            sendStatus(available: true, reason: nil, webAreaPid: webAreaPid)
        }

        updateSpeaker(tiles: result.tiles, now: now)
        if forceRoster || now.timeIntervalSince(lastRosterWalk) >= Double(config.rosterIntervalMs) / 1000 - 0.05 {
            lastRosterWalk = now
            emitRoster(tiles: result.tiles, rows: result.rosterRows, truncated: result.truncated, available: true, force: forceRoster)
            forceRoster = false
        }
    }

    private func updateSpeaker(tiles: [Participant], now: Date) {
        // Track when each tile's state last changed (tie-break between several "speaking").
        for tile in tiles {
            let key = "\(tile.muted.map { String($0) } ?? "-")|\(tile.speaking.map { String($0) } ?? "-")"
            if tileLabels[tile.name]?.key != key { tileLabels[tile.name] = (key: key, changedAt: now) }
        }
        let speaking = tiles.filter { $0.speaking == true }
        var name: String? = nil
        var confidence = "none"
        if !speaking.isEmpty {
            name = speaking.max { (tileLabels[$0.name]?.changedAt ?? .distantPast) < (tileLabels[$1.name]?.changedAt ?? .distantPast) }?.name
            confidence = name.map { domSolvedNames.contains($0.lowercased()) } == true ? "ax_dom_class" : "ax_speaking_suffix"
        } else {
            let unmuted = tiles.filter { $0.muted == false }
            let muted = tiles.filter { $0.muted == true }
            if unmuted.count == 1 && muted.count == tiles.count - 1 {
                name = unmuted[0].name
                confidence = "ax_single_unmuted"
            }
        }
        emitSpeaker(name: name, confidence: confidence, available: true, force: false)
    }

    // MARK: emitters (on `queue`)

    private func emitSpeaker(name: String?, confidence: String, available: Bool, force: Bool) {
        let now = Date()
        if let last = lastSpeaker, last == name, lastSpeakerConfidence == confidence, lastSpeakerAvailable == available {
            return
        }
        // At most 1 Hz; a change inside the window is picked up on the next tick.
        if !force && now.timeIntervalSince(lastSpeakerEmit) < 0.95 { return }
        lastSpeaker = .some(name)
        lastSpeakerConfidence = confidence
        lastSpeakerAvailable = available
        lastSpeakerEmit = now
        emit(["type": "active_speaker", "name": jsonOrNull(name), "confidence": confidence, "available": available])
    }

    private func emitRoster(tiles: [Participant], rows: [Participant], truncated: Bool, available: Bool, force: Bool) {
        var merged: [Participant] = []
        var index: [String: Int] = [:]
        func add(_ person: Participant) {
            let key = person.name.lowercased()
            if let at = index[key] {
                if merged[at].muted == nil { merged[at].muted = person.muted }
                if merged[at].speaking == nil { merged[at].speaking = person.speaking }
                if merged[at].role == nil { merged[at].role = person.role }
            } else {
                index[key] = merged.count
                merged.append(person)
            }
        }
        tiles.forEach(add)
        rows.forEach(add)
        let source: String
        switch (tiles.isEmpty, rows.isEmpty) {
        case (false, false): source = "both"
        case (true, false): source = "people_pane"
        default: source = "tiles"
        }
        var event: [String: Any] = [
            "type": "roster",
            "source": source,
            "participants": merged.map { $0.json() },
            "count": merged.count,
            "truncated": truncated,
            "available": available,
        ]
        // Change detection ignores live speaking/muted flags so a talking room does not
        // re-send the roster every 5 s; names, roles and availability matter.
        let key = "\(available)|" + merged.map { "\($0.name)#\($0.role ?? "")" }.sorted().joined(separator: "\u{1f}")
        if !force && key == lastRosterKey { return }
        lastRosterKey = key
        lastRosterEmit = Date()
        event["ts"] = nowMs()
        emit(event)
    }

    private func sendStatus(available: Bool, reason: String?, webAreaPid: pid_t?) {
        if self.available == available && lastStatusReason == reason { return }
        self.available = available
        lastStatusReason = reason
        emit(["type": "ax_status", "available": available, "reason": jsonOrNull(reason),
              "web_area_pid": webAreaPid.map { Int($0) as Any } ?? NSNull()])
    }
}

// MARK: - Error de-duplication (by code; re-sent when the code changes or after 60 s)

let errorLock = NSLock()
var lastErrorAt: [String: Date] = [:]

func emitError(code: String, message: String) {
    errorLock.lock()
    let last = lastErrorAt[code]
    let due = last == nil || Date().timeIntervalSince(last!) >= 60
    if due { lastErrorAt[code] = Date() }
    errorLock.unlock()
    if due { emit(["type": "error", "code": code, "message": message]) }
}

// MARK: - Adapter singleton (set once in main before anything starts)

var currentAdapter = Adapter()

/// Whether a window title of a watched app other than Teams can be a call of that app: a Zoom meeting or its
/// sharing bar, a Slack huddle, a Google Meet tab in a browser. Every other title is withheld (sent as null), so
/// what the user browses or reads never leaves this process. The app decides what a passed title means
/// (crates/mt-capture/src/adapters.rs).
func callTitleHint(bundleId: String, title: String) -> Bool {
    let lower = title.lowercased()
    if bundleId.hasPrefix("us.zoom.xos") {
        return lower.hasPrefix("zoom meeting") || lower.hasPrefix("zoom webinar") || lower.hasPrefix("zoom share")
    }
    if bundleId.hasPrefix("com.tinyspeck.slackmacgap") {
        return lower.hasPrefix("huddle")
    }
    return ["Meet - ", "Meet – ", "Meet — ", "Google Meet - Meet", "Google Meet – Meet"].contains { title.hasPrefix($0) }
}

// MARK: - Observer core (apps + windows on one serial queue)

final class Observer: @unchecked Sendable {
    private let config: Config
    private let prefixes: [String]
    private let classifier: WindowClassifier
    let ax: AXController
    private let queue = DispatchQueue(label: "com.mihirshilpi.meetingstracker.meeting-observer")
    private let startedAt = Date()
    private var timers: [DispatchSourceTimer] = []
    private var workspaceObservers: [NSObjectProtocol] = []

    // Only touched on `queue`.
    private var apps: [WatchedApp] = []
    private var lastAppsKey: String?
    private var lastWindowsKey: [pid_t: String] = [:]
    private var lastWindowsPoll = Date.distantPast
    private var lastCallSeen = Date.distantPast
    private var reportedNoTitles = false

    init(config: Config, adapter: Adapter) {
        self.config = config
        prefixes = config.bundlePrefixes ?? adapter.bundlePrefixes
        classifier = WindowClassifier(adapter: adapter)
        ax = AXController(config: config)
    }

    func hello(trusted: Bool) {
        emit([
            "type": "hello",
            "version": observerVersion,
            "ax_trusted": trusted,
            "screen_recording": CGPreflightScreenCaptureAccess(),
            "bundle_prefixes": prefixes,
            "adapter_version": classifier.adapter.version,
            "ax_enabled": config.axMode ?? true,
            "pid": Int(getpid()),
        ])
    }

    /// One synchronous apps + windows pass (probe / once / startup).
    func pollNow(forceWindows: Bool) {
        queue.sync {
            self.scanApps(force: true)
            self.pollWindows(force: forceWindows)
        }
    }

    func start() {
        let center = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.didLaunchApplicationNotification, NSWorkspace.didTerminateApplicationNotification] {
            let token = center.addObserver(forName: name, object: nil, queue: nil) { [weak self] note in
                guard let self else { return }
                let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
                guard let id = app?.bundleIdentifier, self.prefixes.contains(where: { bundleMatches(id, $0) }) else { return }
                self.queue.async {
                    self.scanApps(force: false)
                    self.pollWindows(force: false)
                }
            }
            workspaceObservers.append(token)
        }

        addTimer(intervalMs: config.appsIntervalMs) { $0.scanApps(force: false) }
        if config.windowsIntervalMs > 0 {
            addTimer(intervalMs: config.windowsIntervalMs) { $0.pollWindows(force: false) }
        }
        addTimer(intervalMs: 5000) { observer in
            emit(["type": "heartbeat", "uptime_ms": Int64(Date().timeIntervalSince(observer.startedAt) * 1000)])
        }
        ax.start()
    }

    private func addTimer(intervalMs: Int, _ body: @escaping (Observer) -> Void) {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + .milliseconds(intervalMs), repeating: .milliseconds(intervalMs))
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            body(self)
        }
        timer.resume()
        timers.append(timer)
    }

    func stop() {
        timers.forEach { $0.cancel() }
        timers.removeAll()
        workspaceObservers.forEach { NSWorkspace.shared.notificationCenter.removeObserver($0) }
        workspaceObservers.removeAll()
    }

    func windowsNow() {
        queue.async { self.pollWindows(force: true) }
    }

    // MARK: apps

    private func scanApps(force: Bool) {
        let scanned = scanWatchedApps(prefixes: prefixes, selfPid: config.selfPid)
        let key = scanned.map { app -> String in
            let helpers = app.helperPids.map { pid in String(pid) }.joined(separator: ",")
            return "\(app.bundleId):\(app.pid):\(helpers)"
        }.joined(separator: ";")
        let gone = Set(apps.map { $0.pid }).subtracting(scanned.map { $0.pid })
        apps = scanned
        for pid in gone { lastWindowsKey[pid] = nil }
        if force || key != lastAppsKey {
            lastAppsKey = key
            emit(["type": "apps", "apps": scanned.map { $0.json() }])
        }
        if scanned.isEmpty { ax.setTargets([]) }
    }

    // MARK: windows

    private func pollWindows(force: Bool) {
        let now = Date()
        // 3 s cadence once no call window has been seen for 60 s (BACKEND-SPEC 2.2.6).
        if !force && now.timeIntervalSince(lastCallSeen) > 60 && now.timeIntervalSince(lastWindowsPoll) < 2.95 { return }
        lastWindowsPoll = now
        guard !apps.isEmpty else { return }

        var family: [pid_t: pid_t] = [:]   // window owner pid -> app pid
        for app in apps {
            for pid in app.familyPids where family[pid] == nil { family[pid] = app.pid }
        }
        let windows = listWindows(ownerPids: Set(family.keys))
        var targets: [AXTarget] = []
        for app in apps {
            let own = windows.filter { family[$0.ownerPid] == app.pid }
            let isTeams = classifier.adapter.bundlePrefixes.contains { app.bundleId.hasPrefix($0) }
            if !isTeams {
                // Another meeting app or a browser: no classification and no Accessibility walk, only the windows
                // with the titles that can be a call.
                var sawCall = false
                let list: [[String: Any]] = own.map { window in
                    var title: String? = nil
                    if let t = window.title, callTitleHint(bundleId: app.bundleId, title: t) {
                        title = t
                        sawCall = true
                    }
                    return [
                        "id": Int(window.id),
                        "title": jsonOrNull(title),
                        "bounds": [
                            "x": Double(window.bounds.origin.x), "y": Double(window.bounds.origin.y),
                            "w": Double(window.bounds.width), "h": Double(window.bounds.height),
                        ],
                        "layer": window.layer,
                        "on_screen": window.onScreen,
                    ]
                }
                if sawCall { lastCallSeen = now }
                var event: [String: Any] = [
                    "type": "app_windows", "owner_pid": Int(app.pid), "bundle_id": app.bundleId, "windows": list,
                ]
                let key = canonicalKey(event)
                if force || key != lastWindowsKey[app.pid] {
                    lastWindowsKey[app.pid] = key
                    event["ts"] = nowMs()
                    emit(event)
                }
                continue
            }
            let snapshot = classifier.classify(ownerPid: app.pid, windows: own)
            if snapshot.callWindow != nil { lastCallSeen = now }
            if !own.isEmpty && !snapshot.titlesAvailable && !reportedNoTitles {
                reportedNoTitles = true
                emitError(code: "cgwindow_no_titles",
                          message: "Window titles are empty (Screen Recording not granted?); call window falls back to the largest window, meeting_name is null")
            } else if snapshot.titlesAvailable && !own.isEmpty {
                reportedNoTitles = false
            }
            targets.append(AXTarget(appPid: app.pid, helperPids: app.helperPids, callWindow: snapshot.callWindow,
                                    sharing: snapshot.sharing == "local",
                                    skipWindowIds: Set(snapshot.all.filter { $0.cls == .main || $0.cls == .chatPopout }.map { $0.id })))

            var event = snapshot.json()
            let key = canonicalKey(event)
            if force || key != lastWindowsKey[app.pid] {
                lastWindowsKey[app.pid] = key
                event["ts"] = nowMs()
                emit(event)
            }
        }
        ax.setTargets(targets)
    }

    private func canonicalKey(_ object: [String: Any]) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return UUID().uuidString }
        return String(decoding: data, as: UTF8.self)
    }
}

// MARK: - AX dump (debug: tune teams-adapter.json on the real machine)

/// Chromium-only attributes that say what a node *is* when its label does not: the DOM id and class list.
/// Teams marks state (who is speaking, muted) with classes far more reliably than with label text.
func axDomHints(_ element: AXUIElement) -> [String: Any] {
    var out: [String: Any] = [:]
    if let id = axString(element, "AXDOMIdentifier") { out["dom_id"] = id }
    if let value = axCopy(element, "AXDOMClassList").value, CFGetTypeID(value) == CFArrayGetTypeID(),
       let classes = value as? [String], !classes.isEmpty {
        out["dom_classes"] = classes
    }
    if let roleDescription = axString(element, "AXRoleDescription") { out["role_description"] = roleDescription }
    return out
}

func dumpAX(pids: [pid_t], maxDepth: Int, maxNodes: Int, timeoutMs: Int, write: (String) -> Void) {
    for pid in pids {
        let app = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(app, Float(timeoutMs) / 1000)
        axAssertEnablement(app)
        dumpAXSubtree(root: app, pid: pid, rootPath: "0", isApplication: true, maxDepth: maxDepth, maxNodes: maxNodes, write: write)
    }
}

/// Depth-first dump of one subtree as `ax_node` lines. Returns the number of nodes written.
@discardableResult
func dumpAXSubtree(root: AXUIElement, pid: pid_t, rootPath: String, isApplication: Bool, maxDepth: Int, maxNodes: Int,
                   write: (String) -> Void) -> Int {
    struct Item {
        let element: AXUIElement
        let depth: Int
        let path: String
    }
    do {
        var stack: [Item] = [Item(element: root, depth: 0, path: rootPath)]
        var count = 0
        // Depth-first keeps parent/child lines adjacent, which is easier to read.
        while let item = stack.popLast() {
            count += 1
            if count > maxNodes {
                write(lineJSON(["type": "ax_dump_truncated", "pid": Int(pid), "max_nodes": maxNodes]))
                break
            }
            let node = axReadNode(item.element)
            var line: [String: Any] = [
                "type": "ax_node",
                "pid": Int(pid),
                "depth": item.depth,
                "path": item.path,
                "role": node.role,
                "subrole": jsonOrNull(node.subrole),
                "title": jsonOrNull(node.title),
                "description": jsonOrNull(node.description),
                "value": jsonOrNull(node.value),
                "help": jsonOrNull(node.help),
                "children": node.children.count,
            ]
            if node.error != .success { line["ax_error"] = Int(node.error.rawValue) }
            for (key, value) in axDomHints(item.element) { line[key] = value }
            if let frame = axFrame(item.element) {
                line["frame"] = ["x": Double(frame.origin.x), "y": Double(frame.origin.y), "w": Double(frame.width), "h": Double(frame.height)]
            }
            if node.role == "AXWindow" {
                var id: CGWindowID = 0
                if _AXUIElementGetWindow(item.element, &id) == .success { line["window_id"] = Int(id) }
            }
            write(lineJSON(line))
            if item.depth >= maxDepth { continue }
            // The application element answers AXWindows; AXChildren may omit some windows.
            var children = node.children
            if item.depth == 0 && isApplication {
                let windows = axElements(item.element, "AXWindows")
                if !windows.isEmpty { children = windows }
            }
            for (offset, child) in children.enumerated().reversed() {
                stack.append(Item(element: child, depth: item.depth + 1, path: "\(item.path).\(offset)"))
            }
        }
        return count
    }
}

/// Saves the AX tree under `roots` (the call window as each Teams process sees it) to
/// `<dir>/teams-ax-<epoch ms>.ndjson`, mode 0600, and keeps the eight newest files. The file holds what is on
/// screen in the meeting window (participant names, visible captions or chat), so it never leaves this folder
/// by itself. Returns the path written.
func saveDiagnosticsDump(dir: String, roots: [(pid: pid_t, element: AXUIElement)], reason: String, windowTitle: String?) -> String? {
    let fm = FileManager.default
    do {
        try fm.createDirectory(atPath: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    } catch {
        diag("diagnostics: cannot create \(dir): \(error.localizedDescription)")
        return nil
    }
    let path = (dir as NSString).appendingPathComponent("teams-ax-\(nowMs()).ndjson")
    guard fm.createFile(atPath: path, contents: nil, attributes: [.posixPermissions: 0o600]),
          let handle = FileHandle(forWritingAtPath: path)
    else {
        diag("diagnostics: cannot write \(path)")
        return nil
    }
    let write: (String) -> Void = { handle.write(Data(($0 + "\n").utf8)) }
    write(lineJSON(["type": "ax_dump_header", "reason": reason, "observer": observerVersion,
                    "adapter_version": currentAdapter.version, "window_title": jsonOrNull(windowTitle),
                    "pids": roots.map { Int($0.pid) }]))
    var total = 0
    for (index, root) in roots.enumerated() {
        total += dumpAXSubtree(root: root.element, pid: root.pid, rootPath: "r\(index)", isApplication: false,
                               maxDepth: 60, maxNodes: 6000, write: write)
    }
    handle.closeFile()
    // Keep the newest five.
    if let names = try? fm.contentsOfDirectory(atPath: dir) {
        let dumps = names.filter { $0.hasPrefix("teams-ax-") && $0.hasSuffix(".ndjson") }.sorted()
        for old in dumps.dropLast(8) { try? fm.removeItem(atPath: (dir as NSString).appendingPathComponent(old)) }
    }
    diag("diagnostics: saved \(total) AX nodes to \(path) (\(reason))")
    return path
}

func lineJSON(_ object: [String: Any]) -> String {
    var line = object
    line["v"] = 1
    line["ts"] = nowMs()
    guard let data = try? JSONSerialization.data(withJSONObject: line) else { return "{}" }
    return String(decoding: data, as: UTF8.self)
}

func runDump(config: Config, adapter: Adapter, toStderr: Bool) -> Int32 {
    // Teams only, whatever else is watched: a browser's accessibility tree is the user's browsing.
    let prefixes = adapter.bundlePrefixes
    var pids: [pid_t] = []
    if let pid = config.dumpPid {
        pids = [pid]
    } else {
        for app in scanWatchedApps(prefixes: prefixes, selfPid: config.selfPid) {
            pids.append(app.pid)
            pids.append(contentsOf: app.helperPids)
        }
    }
    guard axIsTrusted(prompt: config.prompt) else {
        emit(["type": "error", "code": "permission_denied", "permission": "accessibility",
              "message": "Accessibility permission is required for --dump-ax (System Settings > Privacy & Security > Accessibility)"])
        return 1
    }
    guard !pids.isEmpty else {
        emit(["type": "error", "code": "internal", "message": "no watched app is running; pass a pid: --dump-ax <pid>"])
        return 1
    }

    var handle: FileHandle = toStderr ? FileHandle.standardError : FileHandle.standardOutput
    var ownsHandle = false
    if !toStderr, let out = config.dumpOut {
        FileManager.default.createFile(atPath: out, contents: nil)
        guard let file = FileHandle(forWritingAtPath: out) else {
            emit(["type": "error", "code": "internal", "message": "cannot open \(out) for writing"])
            return 1
        }
        handle = file
        ownsHandle = true
    }

    // Enable, let Chromium build its tree, poke it with role requests, then dump.
    for pid in pids {
        let app = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(app, Float(config.axTimeoutMs) / 1000)
        axAssertEnablement(app)
        for window in axElements(app, "AXWindows") { _ = axString(window, "AXRole") }
    }
    if !toStderr { diag("dumping AX tree of pids \(pids) after 2 s") }
    Thread.sleep(forTimeInterval: 2.0)

    let writer: (String) -> Void = { line in
        emitQueue.sync {
            handle.write(Data((line + "\n").utf8))
        }
    }
    dumpAX(pids: pids, maxDepth: config.dumpDepth, maxNodes: max(config.axMaxNodes, 20_000),
           timeoutMs: max(config.axTimeoutMs, 1000), write: writer)
    if ownsHandle { handle.closeFile() }
    return 0
}

// MARK: - Main

let config = parseConfig()

switch config.mode {
case .version:
    print(observerVersion)
    exit(0)
case .help:
    FileHandle.standardError.write(Data((usageText + "\n").utf8))
    exit(0)
default:
    break
}

// Adapter: embedded table unless --adapter points at a readable, valid file.
var adapterError: String? = nil
if let path = config.adapterPath {
    do {
        currentAdapter = try Adapter.load(path: path)
    } catch {
        adapterError = "\(error) (\(path)); using the embedded table"
    }
}

if config.mode == .replay {
    // Pure: the tree comes from a saved dump (`ax_node` lines), so the rules can be tested without Teams.
    guard let path = config.classifyPath, let text = try? String(contentsOfFile: path, encoding: .utf8) else {
        diag("--replay-ax needs a readable dump")
        exit(2)
    }
    var records: [TreeRecord] = []
    for line in text.split(separator: "\n") {
        guard let object = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
              object["type"] as? String == "ax_node", let nodePath = object["path"] as? String
        else { continue }
        records.append(TreeRecord(path: nodePath, role: object["role"] as? String ?? "",
                                  label: (object["description"] as? String) ?? (object["title"] as? String),
                                  value: object["value"] as? String,
                                  domClasses: object["dom_classes"] as? [String] ?? []))
    }
    let solved = solveSpeakers(records: records, parser: LabelParser(adapter: currentAdapter))
    emit(["type": "replay", "nodes": records.count, "speakers": solved.names, "self_speaking": solved.selfSpeaking,
          "markers": solved.markers, "unnamed_markers": solved.unnamedMarkers])
    exit(0)
}

if config.mode == .classify {
    // Pure: windows come from a JSON file, so the classification rules can be tested without Teams.
    guard let path = config.classifyPath, let data = FileManager.default.contents(atPath: path),
          let list = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]]
    else {
        diag("--classify-windows needs a readable JSON array")
        exit(2)
    }
    let windows: [WindowInfo] = list.enumerated().map { index, w in
        let b = w["bounds"] as? [String: Any] ?? [:]
        func num(_ key: String) -> Double { (b[key] as? NSNumber)?.doubleValue ?? 0 }
        return WindowInfo(id: CGWindowID((w["id"] as? NSNumber)?.uint32Value ?? UInt32(index + 1)), ownerPid: 1,
                          title: w["title"] as? String,
                          bounds: CGRect(x: num("x"), y: num("y"), width: num("w"), height: num("h")),
                          layer: (w["layer"] as? NSNumber)?.intValue ?? 0, onScreen: true)
    }
    var event = WindowClassifier(adapter: currentAdapter).classify(ownerPid: 1, windows: windows).json()
    event["v"] = 1
    event["ts"] = nowMs()
    if let data = try? JSONSerialization.data(withJSONObject: event, options: [.sortedKeys]) {
        FileHandle.standardOutput.write(data)
        FileHandle.standardOutput.write(Data([0x0a]))
    }
    exit(0)
}

if config.mode == .dumpAx {
    if let adapterError { diag(adapterError) }
    exit(runDump(config: config, adapter: currentAdapter, toStderr: false))
}

let trustedAtStart = axIsTrusted(prompt: config.prompt)
let observer = Observer(config: config, adapter: currentAdapter)
observer.hello(trusted: trustedAtStart)
if let adapterError {
    emitError(code: "adapter_invalid", message: adapterError)
}

if config.mode == .probe || config.mode == .once {
    observer.pollNow(forceWindows: true)
    if config.mode == .once {
        observer.ax.runOnce()
    }
    exit(0)
}

var signalSources: [DispatchSourceSignal] = []
signal(SIGINT, SIG_IGN)
signal(SIGTERM, SIG_IGN)
signal(SIGPIPE, SIG_IGN)
for signalValue in [SIGINT, SIGTERM] {
    let source = DispatchSource.makeSignalSource(signal: signalValue, queue: .main)
    source.setEventHandler {
        observer.stop()
        exit(0)
    }
    source.resume()
    signalSources.append(source)
}

// stdin line commands; EOF means the host is gone.
Thread.detachNewThread {
    while let raw = readLine() {
        let line = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        switch line {
        case "ax on": observer.ax.setEnabled(true)
        case "ax off": observer.ax.setEnabled(false)
        case "windows now": observer.windowsNow()
        case "roster now": observer.ax.rosterNow()
        case "dump":
            observer.ax.queue.async {
                _ = runDump(config: config, adapter: currentAdapter, toStderr: true)
            }
        case "": break
        default: diag("unknown command: \(line)")
        }
    }
    DispatchQueue.main.async {
        observer.stop()
        exit(0)
    }
}

observer.pollNow(forceWindows: true)
observer.start()
if config.axMode == false {
    emit(["type": "ax_status", "available": false, "reason": "disabled", "web_area_pid": NSNull()])
}
emit(["type": "ready", "pid": Int(getpid())])

// The main run loop delivers NSWorkspace notifications and drains the main queue.
RunLoop.main.run()
