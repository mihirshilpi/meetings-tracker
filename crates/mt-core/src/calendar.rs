//! Calendar linking: which calendar event a recorded call belongs to (docs/DETECTION.md, "Calendar").
//!
//! The events come from the `macos-calendar-events` helper (EventKit, so every account macOS Calendar syncs,
//! Exchange / Outlook included). Everything here is pure: [`best_match`] picks the event for a call from its start
//! time, the app it runs in and the title of its window, and says how sure it is. Only a [`Confidence::Confident`]
//! match may title a meeting.

use chrono::{DateTime, Duration, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ipc::App;

/// A call may start this long before its event.
pub const EARLY_JOIN_MIN: i64 = 10;
/// A call may start this long after its event's end (meetings that run over and are re-joined).
pub const LATE_JOIN_MIN: i64 = 5;
/// "Starts about now": within this of the event's start.
const NEAR_START_MIN: i64 = 10;
/// Title similarity from which two titles count as the same meeting.
const SAME_TITLE: f64 = 0.8;
/// Title similarity from which two titles count as related.
const RELATED_TITLE: f64 = 0.5;

/// One line of the helper's output.
#[derive(Clone, Debug, Deserialize)]
pub struct CalendarReply {
    /// Calendar access is granted.
    pub authorized: bool,
    /// `not_determined` | `denied` | `restricted` | `write_only` when not authorized.
    #[serde(default)]
    pub status: Option<String>,
    /// Events overlapping the asked window (empty when not authorized).
    #[serde(default)]
    pub events: Vec<CalendarEvent>,
}

/// A calendar event as the helper reports it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CalendarEvent {
    /// EventKit `eventIdentifier` of this occurrence.
    pub event_id: String,
    /// Stable id of the recurring series (`calendarItemExternalIdentifier`), None for a one-off event.
    #[serde(default)]
    pub series_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(with = "chrono::serde::ts_milliseconds", rename = "start_ms")]
    #[schemars(with = "i64")]
    pub start: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_milliseconds", rename = "end_ms")]
    #[schemars(with = "i64")]
    pub end: DateTime<Utc>,
    #[serde(default)]
    pub all_day: bool,
    /// Calendar name.
    #[serde(default)]
    pub calendar: Option<String>,
    #[serde(default)]
    pub organizer: Option<CalendarPerson>,
    #[serde(default)]
    pub attendees: Vec<CalendarPerson>,
    /// `teams` | `zoom` | `meet` | `slack`: the kind of join link found in the event.
    #[serde(default)]
    pub join_kind: Option<String>,
    /// `confirmed` | `tentative` | `cancelled` | `none`
    #[serde(default)]
    pub status: Option<String>,
}

/// An invitee (or the organizer) of an event.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CalendarPerson {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    /// `accepted` | `declined` | `tentative` | `pending` | `unknown`
    #[serde(default)]
    pub status: Option<String>,
    /// The calendar's owner.
    #[serde(default)]
    pub is_self: bool,
}

/// How sure the match is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    /// Good enough to take the title from.
    Confident,
    /// The best guess; kept for reference, never used as the title.
    Weak,
}

/// Why an event was picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MatchReason {
    /// The call started inside the event's time (with the join tolerances).
    TimeOverlap,
    /// The call started within ten minutes of the event's start.
    NearStart,
    /// The event carries a join link of the app the call runs in.
    JoinLink,
    /// The window title is the event's title.
    SameTitle,
    /// The window title shares most of its words with the event's title.
    RelatedTitle,
    /// The window title is the name of an invitee (a 1:1 call window is titled with the other person).
    PersonInTitle,
    /// No other event was in question.
    OnlyCandidate,
}

/// The event chosen for a call.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarMatch {
    pub event: CalendarEvent,
    pub confidence: Confidence,
    pub matched_by: Vec<MatchReason>,
}

impl CalendarMatch {
    /// Counts as "a meeting on my calendar" for the calendar-only auto-record preference: a confident match, or
    /// an event with this app's join link (an unrelated block such as "Lunch" never does).
    pub fn is_calendar_meeting(&self) -> bool {
        self.confidence == Confidence::Confident || self.matched_by.contains(&MatchReason::JoinLink)
    }
}

/// What a meeting stores about its calendar event (`meeting.json` `calendar`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CalendarLink {
    pub event_id: String,
    /// Meetings of one recurring series share this id; they file together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_id: Option<String>,
    pub event_title: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organizer: Option<CalendarPerson>,
    /// Who was invited. Kept apart from `participants` / `roster`, which are the people seen or heard in the call.
    #[serde(default)]
    pub expected_attendees: Vec<CalendarPerson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_kind: Option<String>,
    pub confidence: Confidence,
    #[serde(default)]
    pub matched_by: Vec<MatchReason>,
}

impl From<&CalendarMatch> for CalendarLink {
    fn from(m: &CalendarMatch) -> Self {
        let e = &m.event;
        Self {
            event_id: e.event_id.clone(),
            series_id: e.series_id.clone(),
            event_title: e.title.trim().to_owned(),
            start: e.start,
            end: e.end,
            organizer: e.organizer.clone(),
            expected_attendees: e.attendees.clone(),
            join_kind: e.join_kind.clone(),
            confidence: m.confidence,
            matched_by: m.matched_by.clone(),
        }
    }
}

/// The join-link kind a call in `app` would have.
pub fn join_kind_of(app: App) -> Option<&'static str> {
    match app {
        App::Teams => Some("teams"),
        App::Zoom => Some("zoom"),
        App::Meet => Some("meet"),
        App::Slack => Some("slack"),
        App::Manual => None,
    }
}

fn tokens(text: &str) -> Vec<String> {
    let t = text.trim();
    let t = t.strip_suffix("| Microsoft Teams").unwrap_or(t);
    let t = t.trim().strip_prefix("Meeting join |").unwrap_or(t);
    t.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// 0..=1: 1 when the titles are the same words, else the Dice overlap of their words (shared words, twice, over
/// the words of both). A single shared word of a longer title does not make titles related.
pub fn title_similarity(a: &str, b: &str) -> f64 {
    let (ta, tb) = (tokens(a), tokens(b));
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    if ta == tb {
        return 1.0;
    }
    let (short, long) = if ta.len() <= tb.len() {
        (&ta, &tb)
    } else {
        (&tb, &ta)
    };
    let shared = short.iter().filter(|w| long.contains(w)).count();
    2.0 * shared as f64 / (ta.len() + tb.len()) as f64
}

fn person_in_title(event: &CalendarEvent, title: &str) -> bool {
    let wanted = tokens(title);
    if wanted.len() < 2 {
        return false;
    }
    event
        .attendees
        .iter()
        .chain(event.organizer.iter())
        .filter(|p| !p.is_self)
        .filter_map(|p| p.name.as_deref())
        .any(|name| {
            let mut have = tokens(name);
            let mut want = wanted.clone();
            have.sort();
            want.sort();
            have == want
        })
}

fn is_candidate(e: &CalendarEvent, at: DateTime<Utc>) -> bool {
    let cancelled = e.status.as_deref() == Some("cancelled");
    let declined = e
        .attendees
        .iter()
        .any(|p| p.is_self && p.status.as_deref() == Some("declined"));
    !e.all_day
        && !cancelled
        && !declined
        && at >= e.start - Duration::minutes(EARLY_JOIN_MIN)
        && at <= e.end + Duration::minutes(LATE_JOIN_MIN)
}

/// The calendar event of a call that started at `started_at` in `app`, whose window is titled `window_title`.
///
/// Candidates are the events (not all-day, not cancelled, not declined by the owner) whose time contains
/// `started_at`, from ten minutes before their start to five minutes after their end. Among them the title decides
/// first, then a join link of the same app, then how close the call started to the event's start, so of two
/// back-to-back meetings the one starting now wins unless the window names the other.
///
/// Confident: the titles are the same; or it is the only candidate and has this app's join link; or it has the
/// join link, leads the next candidate clearly, and either the window title is related to it or names an invitee,
/// or it is the only event with such a link and the call started near its start. Anything else is Weak.
pub fn best_match(
    events: &[CalendarEvent],
    started_at: DateTime<Utc>,
    app: App,
    window_title: Option<&str>,
) -> Option<CalendarMatch> {
    let kind = join_kind_of(app);
    struct Scored<'a> {
        event: &'a CalendarEvent,
        score: f64,
        reasons: Vec<MatchReason>,
        link: bool,
        same_title: bool,
        near: bool,
        strong: bool,
    }
    let mut scored: Vec<Scored<'_>> = events
        .iter()
        .filter(|e| is_candidate(e, started_at))
        .map(|event| {
            let mut reasons = vec![MatchReason::TimeOverlap];
            let mut score = 0.0;
            let near = (started_at - event.start).num_seconds().abs() <= NEAR_START_MIN * 60;
            if near {
                reasons.push(MatchReason::NearStart);
                score += 1.0;
            } else if started_at <= event.end {
                score += 0.5;
            }
            let link = kind.is_some() && event.join_kind.as_deref() == kind;
            if link {
                reasons.push(MatchReason::JoinLink);
                score += 3.0;
            }
            let sim = window_title.map_or(0.0, |t| title_similarity(t, &event.title));
            let same_title = sim >= SAME_TITLE;
            let related = !same_title && sim >= RELATED_TITLE;
            let person = window_title.is_some_and(|t| person_in_title(event, t));
            if same_title {
                reasons.push(MatchReason::SameTitle);
                score += 6.0;
            } else if related {
                reasons.push(MatchReason::RelatedTitle);
                score += 2.0;
            }
            if person {
                reasons.push(MatchReason::PersonInTitle);
                score += 2.0;
            }
            Scored {
                event,
                score,
                reasons,
                link,
                same_title,
                near,
                strong: related || person,
            }
        })
        .collect();
    if scored.is_empty() {
        return None;
    }
    // Highest score; ties go to the event starting nearest the call, then the earlier one (stable output).
    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                let da = (started_at - a.event.start).num_seconds().abs();
                let db = (started_at - b.event.start).num_seconds().abs();
                da.cmp(&db)
            })
            .then_with(|| a.event.start.cmp(&b.event.start))
            .then_with(|| a.event.event_id.cmp(&b.event.event_id))
    });
    let only = scored.len() == 1;
    let links = scored.iter().filter(|s| s.link).count();
    let runner_up = scored.get(1).map_or(f64::MIN, |s| s.score);
    let best = &scored[0];
    let clear = best.score - runner_up >= 1.0;
    let confident = (best.same_title && (clear || only))
        || (best.link && only)
        || (best.link && clear && (best.strong || (best.near && links == 1)));
    let mut reasons = best.reasons.clone();
    if only {
        reasons.push(MatchReason::OnlyCandidate);
    }
    Some(CalendarMatch {
        event: best.event.clone(),
        confidence: if confident {
            Confidence::Confident
        } else {
            Confidence::Weak
        },
        matched_by: reasons,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(h: u32, m: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 3, h, m, s)
            .single()
            .expect("time")
    }

    fn ev(
        id: &str,
        title: &str,
        start: (u32, u32),
        end: (u32, u32),
        kind: Option<&str>,
    ) -> CalendarEvent {
        CalendarEvent {
            event_id: id.into(),
            series_id: None,
            title: title.into(),
            start: at(start.0, start.1, 0),
            end: at(end.0, end.1, 0),
            all_day: false,
            calendar: Some("Calendar".into()),
            organizer: None,
            attendees: Vec::new(),
            join_kind: kind.map(str::to_owned),
            status: Some("confirmed".into()),
        }
    }

    fn person(name: &str, status: &str, is_self: bool) -> CalendarPerson {
        CalendarPerson {
            name: Some(name.into()),
            email: None,
            status: Some(status.into()),
            is_self,
        }
    }

    #[test]
    fn the_helper_reply_parses() {
        let line = r#"{"type":"events","authorized":true,"events":[{"event_id":"E1","series_id":"S1",
            "title":"Weekly CS-Product Sync","start_ms":1796310000000,"end_ms":1796311800000,"all_day":false,
            "calendar":"Calendar","organizer":{"name":"Janet Jozwik","email":"j@example.com"},
            "attendees":[{"name":"Mihir Shilpi","email":"m@example.com","status":"accepted","is_self":true}],
            "location":"Microsoft Teams Meeting","url":null,"join_url":"https://teams.microsoft.com/l/meetup-join/x",
            "join_kind":"teams","status":"confirmed"}]}"#;
        let reply: CalendarReply = serde_json::from_str(line).expect("reply");
        assert!(reply.authorized);
        let e = &reply.events[0];
        assert_eq!(e.series_id.as_deref(), Some("S1"));
        assert_eq!((e.end - e.start).num_minutes(), 30);
        assert!(e.attendees[0].is_self);
        let denied: CalendarReply =
            serde_json::from_str(r#"{"type":"events","authorized":false,"status":"denied"}"#)
                .expect("reply");
        assert!(!denied.authorized && denied.events.is_empty());
    }

    #[test]
    fn same_title_is_confident_and_wins_over_everything_else() {
        let events = [
            ev(
                "a",
                "Weekly CS-Product Sync",
                (15, 0),
                (15, 30),
                Some("teams"),
            ),
            ev("b", "Focus time", (14, 0), (16, 0), None),
        ];
        let m = best_match(
            &events,
            at(15, 0, 39),
            App::Teams,
            Some("Weekly CS-Product Sync"),
        )
        .expect("match");
        assert_eq!(m.event.event_id, "a");
        assert_eq!(m.confidence, Confidence::Confident);
        assert!(m.matched_by.contains(&MatchReason::SameTitle));
        // Teams decorations and case do not matter.
        let m = best_match(
            &events,
            at(15, 0, 39),
            App::Teams,
            Some("Meeting join | weekly cs-product sync | Microsoft Teams"),
        )
        .expect("match");
        assert_eq!(
            (m.event.event_id.as_str(), m.confidence),
            ("a", Confidence::Confident)
        );
    }

    /// 3 Dec: "Userpilot 2" 16:00 to 16:30 was joined at 15:59:49 while the 15:00 meeting was still on the calendar,
    /// and the next one was joined at 16:38:07, after its neighbour had ended.
    #[test]
    fn back_to_back_meetings_resolve_to_the_one_starting_now() {
        let events = [
            ev(
                "a",
                "Weekly CS-Product Sync",
                (15, 0),
                (16, 0),
                Some("teams"),
            ),
            ev("b", "Userpilot 2", (16, 0), (16, 30), Some("teams")),
        ];
        // No readable title: the one starting now, but two Teams events are in question, so only a weak guess.
        let m = best_match(&events, at(15, 59, 49), App::Teams, None).expect("match");
        assert_eq!(
            (m.event.event_id.as_str(), m.confidence),
            ("b", Confidence::Weak)
        );
        // With the title it is certain, either way round.
        let m =
            best_match(&events, at(15, 59, 49), App::Teams, Some("Userpilot 2")).expect("match");
        assert_eq!(
            (m.event.event_id.as_str(), m.confidence),
            ("b", Confidence::Confident)
        );
        let m = best_match(
            &events,
            at(15, 59, 49),
            App::Teams,
            Some("Weekly CS-Product Sync"),
        )
        .expect("match");
        assert_eq!(
            (m.event.event_id.as_str(), m.confidence),
            ("a", Confidence::Confident)
        );
    }

    #[test]
    fn a_lone_event_with_the_apps_join_link_is_confident_without_a_title() {
        let events = [ev(
            "a",
            "RaaS QC Showcase [8:00am ET/ 6:30pm IST]",
            (13, 0),
            (13, 30),
            Some("teams"),
        )];
        let m = best_match(&events, at(13, 0, 15), App::Teams, None).expect("match");
        assert_eq!(m.confidence, Confidence::Confident);
        assert!(m.matched_by.contains(&MatchReason::OnlyCandidate));
        assert!(m.is_calendar_meeting());
        // A link of another app is no evidence.
        let m = best_match(&events, at(13, 0, 15), App::Zoom, None).expect("match");
        assert_eq!(m.confidence, Confidence::Weak);
        assert!(!m.is_calendar_meeting());
    }

    #[test]
    fn an_unrelated_block_is_only_a_weak_guess_and_never_a_calendar_meeting() {
        let events = [ev("lunch", "Lunch", (17, 0), (18, 0), None)];
        let m = best_match(
            &events,
            at(17, 29, 19),
            App::Teams,
            Some("New vs Legacy Map"),
        )
        .expect("match");
        assert_eq!(m.confidence, Confidence::Weak);
        assert!(!m.is_calendar_meeting());
    }

    /// A 1:1 Teams call window is titled with the other person's name.
    #[test]
    fn a_call_window_named_after_an_invitee_supports_the_match() {
        let mut one = ev("a", "Catch-up", (16, 45), (17, 0), Some("teams"));
        one.attendees = vec![
            person("Mihir Shilpi", "accepted", true),
            person("Patrick Doherty", "accepted", false),
        ];
        // Another Teams meeting is about to start, so the join link alone would not decide it.
        let other = ev("b", "ARR reconciliation", (16, 50), (17, 30), Some("teams"));
        let events = [one, other];
        let m = best_match(&events, at(16, 46, 19), App::Teams, Some("Patrick Doherty"))
            .expect("match");
        assert_eq!(m.event.event_id, "a");
        assert!(m.matched_by.contains(&MatchReason::PersonInTitle));
        assert_eq!(m.confidence, Confidence::Confident);
        // Without the name in the window it stays a guess.
        let m = best_match(&events, at(16, 46, 19), App::Teams, None).expect("match");
        assert_eq!(m.confidence, Confidence::Weak);
    }

    #[test]
    fn all_day_cancelled_declined_and_far_events_are_not_candidates() {
        let mut all_day = ev("d", "Offsite", (0, 0), (23, 59), None);
        all_day.all_day = true;
        let mut cancelled = ev("c", "AI Sync", (14, 30), (15, 0), Some("teams"));
        cancelled.status = Some("cancelled".into());
        let mut declined = ev("x", "AI Sync", (14, 30), (15, 0), Some("teams"));
        declined.attendees = vec![person("Mihir Shilpi", "declined", true)];
        let later = ev("l", "AI Sync", (16, 0), (16, 30), Some("teams"));
        let events = [all_day, cancelled, declined, later];
        assert!(best_match(&events, at(14, 30, 19), App::Teams, Some("AI Sync")).is_none());
        assert!(best_match(&[], at(14, 30, 19), App::Teams, Some("AI Sync")).is_none());
    }

    #[test]
    fn join_tolerances() {
        let events = [ev("a", "AI Sync", (14, 30), (15, 0), Some("teams"))];
        assert!(
            best_match(&events, at(14, 20, 0), App::Teams, None).is_some(),
            "ten minutes early"
        );
        assert!(best_match(&events, at(14, 19, 59), App::Teams, None).is_none());
        assert!(
            best_match(&events, at(15, 5, 0), App::Teams, None).is_some(),
            "five minutes after the end"
        );
        assert!(best_match(&events, at(15, 5, 1), App::Teams, None).is_none());
    }

    #[test]
    fn a_shared_word_does_not_make_titles_the_same() {
        assert_eq!(title_similarity("AI Sync", "ai sync"), 1.0);
        assert!(title_similarity("Sync", "Weekly CS-Product Sync") < RELATED_TITLE);
        assert!(title_similarity("Dashboard Review", "Dashboard Review (weekly)") >= SAME_TITLE);
        assert_eq!(title_similarity("Lunch", "New vs Legacy Map"), 0.0);
        assert_eq!(title_similarity("", "x"), 0.0);
    }

    #[test]
    fn the_stored_link_keeps_invitees_and_the_series() {
        let mut e = ev("a", " AI Sync ", (14, 30), (15, 0), Some("teams"));
        e.series_id = Some("S9".into());
        e.attendees = vec![person("Janet Jozwik", "accepted", false)];
        let m = best_match(&[e], at(14, 30, 19), App::Teams, Some("AI Sync")).expect("match");
        let link = CalendarLink::from(&m);
        assert_eq!(link.event_title, "AI Sync");
        assert_eq!(link.series_id.as_deref(), Some("S9"));
        assert_eq!(link.expected_attendees.len(), 1);
        let json = serde_json::to_value(&link).expect("json");
        assert_eq!(json["confidence"], "confident");
        let back: CalendarLink = serde_json::from_value(json).expect("round trip");
        assert_eq!(back, link);
    }
}
