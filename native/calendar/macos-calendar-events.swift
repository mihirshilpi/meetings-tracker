// macos-calendar-events: prints the calendar events that overlap a time window as one JSON line, then exits.
//
//   macos-calendar-events --from-ms <epoch ms> --to-ms <epoch ms> [--request-access]
//   macos-calendar-events --status
//
// stdout, exactly one line:
//   {"type":"events","authorized":true,"events":[ ... ]}
//   {"type":"events","authorized":false,"status":"not_determined|denied|restricted|write_only"}
//
// EventKit covers every account macOS Calendar syncs (iCloud, Google, Exchange / Outlook). Without
// --request-access the helper never shows a permission prompt: it answers from the current authorisation. The
// prompt belongs to the app that runs this helper, which carries NSCalendarsFullAccessUsageDescription.
// Notes bodies are read only to find a join link and are never printed.

import EventKit
import Foundation

func emit(_ object: [String: Any]) {
    let data = (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])) ?? Data("{}".utf8)
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data("\n".utf8))
}

func orNull(_ value: String?) -> Any {
    guard let value, !value.isEmpty else { return NSNull() }
    return value
}

func statusName() -> (authorized: Bool, name: String) {
    switch EKEventStore.authorizationStatus(for: .event) {
    case .fullAccess, .authorized: return (true, "authorized")
    case .writeOnly: return (false, "write_only")
    case .denied: return (false, "denied")
    case .restricted: return (false, "restricted")
    case .notDetermined: return (false, "not_determined")
    @unknown default: return (false, "restricted")
    }
}

/// The first meeting link in the given texts and which app it belongs to.
func joinLink(in texts: [String?]) -> (url: String, kind: String)? {
    let patterns: [(String, String)] = [
        ("teams", #"https://teams\.microsoft\.com/l/meetup-join/[^\s<>"']+"#),
        ("teams", #"https://teams\.microsoft\.com/meet/[^\s<>"']+"#),
        ("teams", #"https://teams\.live\.com/meet/[^\s<>"']+"#),
        ("zoom", #"https://[A-Za-z0-9.-]*zoom\.us/(j|my|w|s)/[^\s<>"']+"#),
        ("meet", #"https://meet\.google\.com/[a-z0-9-]+[^\s<>"']*"#),
        ("slack", #"https://app\.slack\.com/huddle/[^\s<>"']+"#),
    ]
    for text in texts {
        guard let text, !text.isEmpty else { continue }
        var best: (location: Int, url: String, kind: String)?
        for (kind, pattern) in patterns {
            guard let regex = try? NSRegularExpression(pattern: pattern),
                  let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
                  let range = Range(match.range, in: text)
            else { continue }
            if best == nil || match.range.location < best!.location {
                best = (match.range.location, String(text[range]), kind)
            }
        }
        if let best { return (best.url, best.kind) }
    }
    return nil
}

func person(_ p: EKParticipant) -> [String: Any] {
    let status: String
    switch p.participantStatus {
    case .accepted: status = "accepted"
    case .declined: status = "declined"
    case .tentative: status = "tentative"
    case .pending: status = "pending"
    default: status = "unknown"
    }
    var email: String?
    let url = p.url
    if url.scheme?.lowercased() == "mailto" {
        email = String(url.absoluteString.dropFirst("mailto:".count)).removingPercentEncoding
    }
    return ["name": orNull(p.name), "email": orNull(email), "status": status, "is_self": p.isCurrentUser]
}

func describe(_ event: EKEvent) -> [String: Any] {
    let link = joinLink(in: [event.url?.absoluteString, event.location, event.notes])
    let status: String
    switch event.status {
    case .confirmed: status = "confirmed"
    case .tentative: status = "tentative"
    case .canceled: status = "cancelled"
    default: status = "none"
    }
    let recurring = event.hasRecurrenceRules || event.isDetached
    return [
        "event_id": event.eventIdentifier ?? event.calendarItemIdentifier,
        "series_id": recurring ? orNull(event.calendarItemExternalIdentifier) : NSNull(),
        "title": event.title ?? "",
        "start_ms": Int64((event.startDate.timeIntervalSince1970 * 1000).rounded()),
        "end_ms": Int64((event.endDate.timeIntervalSince1970 * 1000).rounded()),
        "all_day": event.isAllDay,
        "calendar": orNull(event.calendar?.title),
        "organizer": event.organizer.map { person($0) as Any } ?? NSNull(),
        "attendees": (event.attendees ?? []).map(person),
        "location": orNull(event.location),
        "url": orNull(event.url?.absoluteString),
        "join_url": orNull(link?.url),
        "join_kind": orNull(link?.kind),
        "status": status,
    ]
}

var fromMs: Int64?
var toMs: Int64?
var requestAccess = false
var statusOnly = false
var args = Array(CommandLine.arguments.dropFirst())
while !args.isEmpty {
    let arg = args.removeFirst()
    switch arg {
    case "--from-ms": fromMs = args.isEmpty ? nil : Int64(args.removeFirst())
    case "--to-ms": toMs = args.isEmpty ? nil : Int64(args.removeFirst())
    case "--request-access": requestAccess = true
    case "--status": statusOnly = true
    default:
        FileHandle.standardError.write(Data("unknown argument \(arg)\n".utf8))
        exit(2)
    }
}

let store = EKEventStore()
if requestAccess && statusName().name == "not_determined" {
    let done = DispatchSemaphore(value: 0)
    store.requestFullAccessToEvents { _, _ in done.signal() }
    _ = done.wait(timeout: .now() + 120)
}
let access = statusName()
guard access.authorized else {
    emit(["type": "events", "authorized": false, "status": access.name])
    exit(0)
}
if statusOnly {
    emit(["type": "events", "authorized": true, "events": [Any]()])
    exit(0)
}
guard let fromMs, let toMs, toMs >= fromMs else {
    FileHandle.standardError.write(Data("usage: macos-calendar-events --from-ms <ms> --to-ms <ms> [--request-access] | --status\n".utf8))
    exit(2)
}
let from = Date(timeIntervalSince1970: Double(fromMs) / 1000)
let to = Date(timeIntervalSince1970: Double(toMs) / 1000)
let predicate = store.predicateForEvents(withStart: from, end: to, calendars: nil)
let events = store.events(matching: predicate).sorted { $0.startDate < $1.startDate }
emit(["type": "events", "authorized": true, "events": events.map(describe)])
