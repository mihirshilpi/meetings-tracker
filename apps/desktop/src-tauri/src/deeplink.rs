//! `meetingstracker://` handling and single-instance args (BACKEND-SPEC 1.5.5).
//!
//! The only route in v1 is `meetingstracker://open_meeting/<id>?t=<ms>`, which shows `main` on that meeting and
//! emits `ui://open_meeting{meeting_id, offset_ms}`. `t` also accepts `mm:ss` / `h:mm:ss` (what a human pastes).

use mt_core::ids::MeetingId;

use crate::consts::DEEP_LINK_SCHEME;

/// Command-line flag (autostart) that suppresses showing `main` at launch.
pub const BACKGROUND_FLAG: &str = "--background";

/// A parsed deep link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeepLink {
    /// `meetingstracker://open_meeting/<id>?t=<ms>`
    OpenMeeting {
        /// The meeting folder name.
        meeting_id: MeetingId,
        /// Playhead to jump to.
        offset_ms: Option<u64>,
    },
}

/// Parses a `meetingstracker://` URL. Anything else (other schemes, unknown routes, invalid ids) is `None`.
pub fn parse_url(url: &str) -> Option<DeepLink> {
    let url = url.trim();
    let (scheme, rest) = url.split_once(':')?;
    if !scheme.eq_ignore_ascii_case(DEEP_LINK_SCHEME) {
        return None;
    }
    let rest = rest.trim_start_matches('/');
    let (path, query) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest, None),
    };
    let path = path.split('#').next().unwrap_or_default();
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let route = parts.next()?;
    if !route.eq_ignore_ascii_case("open_meeting") {
        return None;
    }
    let raw_id = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let decoded = urlencoding::decode(raw_id).ok()?;
    let meeting_id = MeetingId::parse(&decoded).ok()?;
    if meeting_id.is_test() {
        return None;
    }
    let offset_ms = query.and_then(|q| {
        q.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k == "t").then(|| parse_offset(v)).flatten()
        })
    });
    Some(DeepLink::OpenMeeting {
        meeting_id,
        offset_ms,
    })
}

fn parse_offset(v: &str) -> Option<u64> {
    let v = urlencoding::decode(v).ok()?;
    v.parse::<u64>()
        .ok()
        .or_else(|| mt_core::time::parse_offset(&v))
}

/// Builds the link the MCP `get_meeting` header includes.
pub fn meeting_url(id: &MeetingId, offset_ms: Option<u64>) -> String {
    let mut s = format!(
        "{DEEP_LINK_SCHEME}://open_meeting/{}",
        urlencoding::encode(id.as_str())
    );
    if let Some(t) = offset_ms {
        s.push_str(&format!("?t={t}"));
    }
    s
}

/// Every deep link among process arguments (single-instance forwards the second instance's argv).
pub fn links_in_args(args: &[String]) -> Vec<DeepLink> {
    args.iter().filter_map(|a| parse_url(a)).collect()
}

/// Whether the args ask for a background launch (autostart).
pub fn is_background(args: &[String]) -> bool {
    args.iter().any(|a| a == BACKGROUND_FLAG)
}

/// Single-instance callback: forwards args (deep links, `--background`) and shows `main`.
#[cfg(feature = "desktop")]
pub fn handle_args(app: &tauri::AppHandle, args: &[String]) {
    let links = links_in_args(args);
    tracing::info!(
        links = links.len(),
        background = is_background(args),
        "single instance: args forwarded"
    );
    if links.is_empty() {
        if !is_background(args)
            && let Err(e) = crate::windows::show_main(app)
        {
            tracing::warn!(error = %e, "single instance: could not show main");
        }
        return;
    }
    for link in links {
        open(app, link);
    }
}

/// Acts on one link: show `main` and ask it to open the meeting.
#[cfg(feature = "desktop")]
pub fn open(app: &tauri::AppHandle, link: DeepLink) {
    match link {
        DeepLink::OpenMeeting {
            meeting_id,
            offset_ms,
        } => crate::windows::open_meeting(app, meeting_id, offset_ms),
    }
}

/// Parses a batch of URLs delivered by the deep-link plugin and opens each.
#[cfg(feature = "desktop")]
pub fn handle_urls(app: &tauri::AppHandle, urls: &[String]) {
    for u in urls {
        match parse_url(u) {
            Some(link) => open(app, link),
            None => tracing::warn!(url = %u, "deep link: unsupported url ignored"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "2026-10-31T14-02-11Z-k3m9qa";

    fn open(id: &str, t: Option<u64>) -> Option<DeepLink> {
        Some(DeepLink::OpenMeeting {
            meeting_id: MeetingId::parse(id).ok()?,
            offset_ms: t,
        })
    }

    #[test]
    fn parses_open_meeting() {
        assert_eq!(
            parse_url(&format!("meetingstracker://open_meeting/{ID}")),
            open(ID, None)
        );
        assert_eq!(
            parse_url(&format!("meetingstracker://open_meeting/{ID}?t=754000")),
            open(ID, Some(754_000))
        );
        assert_eq!(
            parse_url(&format!("MeetingsTracker://open_meeting/{ID}/?x=1&t=12:34")),
            open(ID, Some(754_000))
        );
        assert_eq!(
            parse_url(&format!("meetingstracker:///open_meeting/{ID}#frag")),
            open(ID, None)
        );
    }

    #[test]
    fn rejects_bad_links() {
        assert_eq!(parse_url("https://open_meeting/x"), None);
        assert_eq!(parse_url("meetingstracker://other/x"), None);
        assert_eq!(parse_url("meetingstracker://open_meeting/"), None);
        assert_eq!(parse_url("meetingstracker://open_meeting/..%2Fetc"), None);
        assert_eq!(parse_url("meetingstracker://open_meeting/a/b"), None);
        assert_eq!(parse_url("meetingstracker://open_meeting/test"), None);
        assert_eq!(parse_url("not a url"), None);
        // A bad `t` keeps the link and drops the offset.
        assert_eq!(
            parse_url(&format!("meetingstracker://open_meeting/{ID}?t=soon")),
            open(ID, None)
        );
    }

    #[test]
    fn url_round_trip() {
        let id = MeetingId::parse(ID).expect("id");
        assert_eq!(parse_url(&meeting_url(&id, Some(5))), open(ID, Some(5)));
        assert_eq!(parse_url(&meeting_url(&id, None)), open(ID, None));
    }

    #[test]
    fn args() {
        let args = vec![
            "/Applications/Meetings Tracker.app/Contents/MacOS/app".to_owned(),
            "--background".to_owned(),
            format!("meetingstracker://open_meeting/{ID}"),
        ];
        assert!(is_background(&args));
        assert_eq!(links_in_args(&args).len(), 1);
        assert!(!is_background(&args[..1]));
    }
}
