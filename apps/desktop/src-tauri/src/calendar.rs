//! Calendar lookups for the recorder (docs/DETECTION.md, "Calendar").
//!
//! [`CalendarSource`] answers "which events are around this time"; [`HelperCalendar`] does it by running the
//! `macos-calendar-events` helper once per question. A lookup never fails a recording: a missing helper, a missing
//! permission or a slow answer are all just "no events known".

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use mt_core::calendar::{CalendarEvent, CalendarReply};
use serde::Serialize;

/// A helper that has not answered by then is not waited for (a recording must not hang on the calendar).
pub const LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);
/// The permission prompt is answered by a person.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(130);
/// Events are asked for this long around a call's start.
pub const LOOKUP_MARGIN_MIN: i64 = 15;

/// The answer to a lookup.
#[derive(Clone, Debug, PartialEq)]
pub enum CalendarLookup {
    /// Access is granted; the events overlapping the window (possibly none).
    Events(Vec<CalendarEvent>),
    /// Access is not granted: `not_determined` | `denied` | `restricted` | `write_only`.
    Unauthorized(String),
    /// No helper, not macOS, a timeout or unreadable output; the reason is for the log.
    Unavailable(String),
}

/// Calendar access as the Settings pane shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CalendarStatus {
    pub authorized: bool,
    /// `authorized` | `not_determined` | `denied` | `restricted` | `write_only` | `unavailable`
    pub status: String,
}

impl From<&CalendarLookup> for CalendarStatus {
    fn from(l: &CalendarLookup) -> Self {
        match l {
            CalendarLookup::Events(_) => Self {
                authorized: true,
                status: "authorized".into(),
            },
            CalendarLookup::Unauthorized(s) => Self {
                authorized: false,
                status: s.clone(),
            },
            CalendarLookup::Unavailable(_) => Self {
                authorized: false,
                status: "unavailable".into(),
            },
        }
    }
}

/// Where calendar events come from.
pub trait CalendarSource: Send + Sync {
    /// The events overlapping `[from, to]`. `request_access` may show the system's permission prompt once.
    fn events(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        request_access: bool,
    ) -> BoxFuture<'static, CalendarLookup>;
}

/// Runs the bundled `macos-calendar-events` helper.
pub struct HelperCalendar {
    path: Option<PathBuf>,
}

impl HelperCalendar {
    /// `path`: the resolved helper, `None` when it is not installed (every lookup is then `Unavailable`).
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }
}

/// Parses the helper's one stdout line.
pub fn parse_reply(stdout: &[u8]) -> CalendarLookup {
    let text = String::from_utf8_lossy(stdout);
    let Some(line) = text.lines().find(|l| !l.trim().is_empty()) else {
        return CalendarLookup::Unavailable("the calendar helper printed nothing".into());
    };
    match serde_json::from_str::<CalendarReply>(line) {
        Ok(r) if r.authorized => CalendarLookup::Events(r.events),
        Ok(r) => CalendarLookup::Unauthorized(r.status.unwrap_or_else(|| "denied".into())),
        Err(e) => CalendarLookup::Unavailable(format!("unreadable calendar helper output: {e}")),
    }
}

impl CalendarSource for HelperCalendar {
    fn events(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        request_access: bool,
    ) -> BoxFuture<'static, CalendarLookup> {
        let path = self.path.clone();
        Box::pin(async move {
            let Some(path) = path else {
                return CalendarLookup::Unavailable("the calendar helper is not installed".into());
            };
            let mut cmd = tokio::process::Command::new(&path);
            cmd.arg("--from-ms")
                .arg(from.timestamp_millis().to_string())
                .arg("--to-ms")
                .arg(to.timestamp_millis().to_string())
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            if request_access {
                cmd.arg("--request-access");
            }
            let limit = if request_access {
                REQUEST_TIMEOUT
            } else {
                LOOKUP_TIMEOUT
            };
            match tokio::time::timeout(limit, cmd.output()).await {
                Ok(Ok(out)) => parse_reply(&out.stdout),
                Ok(Err(e)) => {
                    CalendarLookup::Unavailable(format!("the calendar helper did not run: {e}"))
                }
                Err(_) => CalendarLookup::Unavailable("the calendar helper timed out".into()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_map_to_lookups() {
        assert_eq!(
            parse_reply(br#"{"type":"events","authorized":false,"status":"not_determined"}"#),
            CalendarLookup::Unauthorized("not_determined".into())
        );
        let CalendarLookup::Events(events) = parse_reply(
            br#"{"type":"events","authorized":true,"events":[{"event_id":"E","title":"AI Sync","start_ms":1,"end_ms":2}]}"#,
        ) else {
            panic!("events expected")
        };
        assert_eq!(events[0].title, "AI Sync");
        assert!(matches!(parse_reply(b""), CalendarLookup::Unavailable(_)));
        assert!(matches!(
            parse_reply(b"oops"),
            CalendarLookup::Unavailable(_)
        ));
        assert_eq!(
            CalendarStatus::from(&CalendarLookup::Unauthorized("denied".into())),
            CalendarStatus {
                authorized: false,
                status: "denied".into()
            }
        );
    }

    #[tokio::test]
    async fn a_missing_helper_is_unavailable_not_an_error() {
        let now = Utc::now();
        let got = HelperCalendar::new(None).events(now, now, false).await;
        assert!(matches!(got, CalendarLookup::Unavailable(_)));
    }
}
