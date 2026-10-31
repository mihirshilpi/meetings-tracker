//! `meetingstracker://` handling and single-instance args (BACKEND-SPEC 1.5.5).

use mt_core::ids::MeetingId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeepLink {
    /// `meetingstracker://open_meeting/<id>?t=<ms>`
    OpenMeeting {
        meeting_id: MeetingId,
        offset_ms: Option<u64>,
    },
}

pub fn parse_url(url: &str) -> Option<DeepLink> {
    todo!()
}

/// Builds the link the MCP `get_meeting` header includes.
pub fn meeting_url(id: &MeetingId, offset_ms: Option<u64>) -> String {
    todo!()
}

/// Single-instance callback: forwards args (deep links, `--background`) and shows `main`.
#[cfg(feature = "desktop")]
pub fn handle_args(app: &tauri::AppHandle, args: &[String]) {
    todo!()
}
