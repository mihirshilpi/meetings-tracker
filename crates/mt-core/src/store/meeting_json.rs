//! `meeting.json` (BACKEND-SPEC 1.1.8, 5.1; schema_version 1).

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::atomic::{atomic_write_json, io_err, json_err};
use super::layout::MEETING_JSON;
pub use super::speakers::SpeakerRecord;
use super::speakers::SpeakerTable;
use crate::Result;
use crate::calendar::CalendarLink;
use crate::health::HealthBlock;
use crate::ids::{CallId, MeetingId};
use crate::ipc::{App, EngineKind};

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

fn default_engine() -> EngineKind {
    EngineKind::Orukeet
}

pub const SCHEMA_VERSION: u32 = 1;

/// `meeting.json`: everything about a meeting except its transcript and frames (BACKEND-SPEC 5.1).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct MeetingJson {
    /// 1
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: MeetingId,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub title_source: TitleSource,
    pub app: App,
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub ended_at: Option<DateTime<Utc>>,
    /// ended_at - started_at, or last segment end while recording.
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub call_id: Option<CallId>,
    #[serde(default)]
    pub speakers: Vec<SpeakerRecord>,
    /// Derived: display names in speaking-time order, "Me" last; AX roster names seen are appended even if silent.
    #[serde(default)]
    pub participants: Vec<String>,
    /// Raw AX roster names seen during the call (deduped), may be empty.
    #[serde(default)]
    pub roster: Vec<String>,
    /// Which streams ever delivered data.
    #[serde(default)]
    pub streams: StreamsSeen,
    #[serde(default)]
    pub frame_count: u32,
    #[serde(default)]
    pub recovered: bool,
    /// Any source stream finished with truncated=true (BACKEND-SPEC 1.3.5).
    #[serde(default)]
    pub truncated: bool,
    #[serde(default = "default_engine")]
    pub engine: EngineKind,
    /// "online_ws" | "offline_ws"
    #[serde(default)]
    pub engine_mode: Option<String>,
    #[serde(default)]
    pub diarization: DiarizationInfo,
    /// UI-SPEC row 12.
    #[serde(default)]
    pub resumed_count: u32,
    /// Free-form provenance lines ("recovered at launch 2026-…", "diarization failed: …").
    #[serde(default)]
    pub notes: Vec<String>,
    /// Capture health: verdict, gaps and findings. Meetings recorded before health checks read as `not_checked`.
    #[serde(default)]
    pub health: HealthBlock,
    /// Kept audio: files, pin, and when it was removed. Absent on meetings that never kept any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<crate::kept_audio::AudioBlock>,
    /// The group this meeting is in (`groups.json` id), if any.
    #[serde(default)]
    pub group_id: Option<String>,
    /// Whether a rule or the user put it there; rules never undo a user's choice.
    #[serde(default)]
    pub group_source: crate::groups::GroupSource,
    /// The calendar event this meeting was matched to (absent: none found, or no calendar access).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar: Option<CalendarLink>,
}

/// Where the title came from. Precedence: `user` > `calendar` > `ax_window`; a lower source never replaces a
/// higher one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TitleSource {
    #[default]
    None,
    AxWindow,
    /// The title of the calendar event the meeting was confidently matched to.
    Calendar,
    User,
}

/// Which streams ever delivered data during the meeting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct StreamsSeen {
    pub mic: bool,
    pub system: bool,
    pub snapshots: bool,
    pub names: bool,
}

/// Outcome of the last diarization run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct DiarizationInfo {
    pub status: DiarizationStatus,
    pub clusters: u32,
    pub ran_at: Option<DateTime<Utc>>,
    /// Wall time the diarizer took (BACKEND-SPEC 5.1 example); `None` when it never ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}

/// `none` (never attempted), `done`, `failed` or `skipped` (reason in `notes`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiarizationStatus {
    #[default]
    None,
    Done,
    Failed,
    Skipped,
}

impl MeetingJson {
    /// A fresh record at recording start (`ended_at = None`, speakers = ["me"], everything else empty/false).
    pub fn new(
        id: MeetingId,
        app: App,
        started_at: DateTime<Utc>,
        call_id: Option<CallId>,
        engine: EngineKind,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            id,
            title: None,
            title_source: TitleSource::None,
            app,
            started_at,
            ended_at: None,
            duration_ms: 0,
            call_id,
            speakers: SpeakerTable::new().records().to_vec(),
            participants: Vec::new(),
            roster: Vec::new(),
            streams: StreamsSeen::default(),
            frame_count: 0,
            recovered: false,
            truncated: false,
            engine,
            engine_mode: None,
            diarization: DiarizationInfo::default(),
            resumed_count: 0,
            notes: Vec::new(),
            health: HealthBlock::default(),
            audio: None,
            group_id: None,
            group_source: crate::groups::GroupSource::None,
            calendar: None,
        }
    }

    /// `<meeting_dir>/meeting.json`; unknown extra fields are tolerated, missing optional fields default.
    pub fn read(meeting_dir: &Utf8Path) -> Result<Self> {
        let path = meeting_dir.join(MEETING_JSON);
        let bytes = std::fs::read(&path).map_err(|e| io_err(&path, e))?;
        serde_json::from_slice(&bytes).map_err(|e| json_err(&path, e))
    }

    /// Atomic write of `<meeting_dir>/meeting.json`.
    pub fn write(&self, meeting_dir: &Utf8Path) -> Result<()> {
        atomic_write_json(&meeting_dir.join(MEETING_JSON), self)
    }

    /// `ipc::MeetingSummary` view (`unreadable = false`, `processing` supplied by the caller).
    pub fn to_summary(
        &self,
        processing: Option<crate::ipc::ProcessingStage>,
    ) -> crate::ipc::MeetingSummary {
        crate::ipc::MeetingSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            app: self.app,
            started_at: self.started_at,
            ended_at: self.ended_at,
            duration_ms: self.duration_ms,
            participants: self.participants.clone(),
            frame_count: self.frame_count,
            recovered: self.recovered,
            unreadable: false,
            processing,
            group_id: self.group_id.clone(),
        }
    }

    /// Applies a title from the observer (`ax_window`) unless the user has set one. Returns whether it changed.
    pub fn apply_observed_title(&mut self, title: &str) -> bool {
        let title = title.trim();
        if matches!(self.title_source, TitleSource::User | TitleSource::Calendar)
            || title.is_empty()
        {
            return false;
        }
        if self.title.as_deref() == Some(title) && self.title_source == TitleSource::AxWindow {
            return false;
        }
        self.title = Some(title.to_owned());
        self.title_source = TitleSource::AxWindow;
        true
    }

    /// Links the meeting to a calendar event. A confident match also gives the meeting the event's title, unless
    /// the user set one. A weak match is stored for reference only, and never replaces a confident one. Returns
    /// whether anything changed.
    pub fn apply_calendar(&mut self, link: CalendarLink) -> bool {
        use crate::calendar::Confidence;
        let had_confident = self
            .calendar
            .as_ref()
            .is_some_and(|c| c.confidence == Confidence::Confident);
        if link.confidence == Confidence::Weak && had_confident {
            return false;
        }
        let mut changed = self.calendar.as_ref() != Some(&link);
        let title = link.event_title.trim();
        if link.confidence == Confidence::Confident
            && self.title_source != TitleSource::User
            && !title.is_empty()
            && (self.title.as_deref() != Some(title) || self.title_source != TitleSource::Calendar)
        {
            self.title = Some(title.to_owned());
            self.title_source = TitleSource::Calendar;
            changed = true;
        }
        self.calendar = Some(link);
        changed
    }

    /// Adds AX roster names, cleaned by [`super::speakers::clean_participant_name`] and deduplicated
    /// case/space-insensitively (first spelling wins). Returns whether it changed.
    pub fn add_roster_names<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) -> bool {
        let mut changed = false;
        for name in names {
            // Section headers and window parts are dropped, status suffixes cut ("Name, Available, Accepted").
            let Some(name) = super::speakers::clean_participant_name(name) else {
                continue;
            };
            let name = super::speakers::clean_person_name(&name);
            if super::speakers::is_non_person_name(&name) {
                continue;
            };
            let name = name.as_str();
            let norm = super::speakers::normalise_name(name);
            if !self
                .roster
                .iter()
                .any(|r| super::speakers::normalise_name(r) == norm)
            {
                self.roster.push(name.to_owned());
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::SpeakerSource;

    const V1_EXAMPLE: &str = r#"{
  "schema_version": 1,
  "id": "2026-10-31T14-02-11Z-k7m2qz",
  "title": "Q4 planning sync",
  "title_source": "ax_window",
  "app": "teams",
  "started_at": "2026-10-31T14:02:11.412Z",
  "ended_at": "2026-10-31T14:47:03.009Z",
  "duration_ms": 2691597,
  "call_id": "call-0192f3a0-7c1e-7b6a-9f0e-1a2b3c4d5e6f",
  "speakers": [
    { "key": "me", "name": "Me", "source": "mic", "colour_index": 0, "cluster": null, "ax_name": null },
    { "key": "s1", "name": "Priya Natarajan","source": "ax", "colour_index": 1, "cluster": "speaker_00", "ax_name": "Priya Natarajan" },
    { "key": "s2", "name": null, "source": "diarization", "colour_index": 2, "cluster": "speaker_01", "ax_name": null },
    { "key": "s3", "name": "Tom Reilly", "source": "user", "colour_index": 3, "cluster": "speaker_02", "ax_name": "Tom R. (Guest)" }
  ],
  "participants": ["Priya Natarajan", "Tom Reilly", "Speaker 1", "Me"],
  "roster": ["Priya Natarajan", "Tom R. (Guest)", "Mihir Shilpi"],
  "streams": { "mic": true, "system": true, "snapshots": true, "names": true },
  "frame_count": 37,
  "recovered": false,
  "truncated": false,
  "engine": "orukeet",
  "engine_mode": "online_ws",
  "diarization": { "status": "done", "clusters": 3, "ran_at": "2026-10-31T14:48:40.100Z", "elapsed_ms": 61230 },
  "resumed_count": 0,
  "notes": ["tap restart #1 at 00:12:40 (no_audio_delivered), recovered in 1.1 s"],
  "a_future_field": {"nested": true}
}"#;

    #[test]
    fn reads_v1_with_unknown_fields() {
        let m: MeetingJson = serde_json::from_str(V1_EXAMPLE).expect("v1 parses");
        assert_eq!(m.id.as_str(), "2026-10-31T14-02-11Z-k7m2qz");
        assert_eq!(m.speakers.len(), 4);
        assert_eq!(m.speakers[3].source, SpeakerSource::User);
        assert_eq!(m.diarization.status, DiarizationStatus::Done);
        assert_eq!(m.diarization.elapsed_ms, Some(61_230));
        assert_eq!(m.title_source, TitleSource::AxWindow);
        // Round trip keeps every known field.
        let back: MeetingJson =
            serde_json::from_value(serde_json::to_value(&m).expect("ser")).expect("de");
        assert_eq!(back.speakers, m.speakers);
        assert_eq!(back.duration_ms, m.duration_ms);
    }

    #[test]
    fn minimal_file_defaults_missing_fields() {
        let m: MeetingJson = serde_json::from_str(
            r#"{"id":"2026-10-31T14-02-11Z-k7m2qz","app":"manual","started_at":"2026-10-31T14:02:11.412Z"}"#,
        )
        .expect("minimal parses");
        assert_eq!(m.schema_version, SCHEMA_VERSION);
        assert_eq!(m.engine, EngineKind::Orukeet);
        assert!(m.speakers.is_empty());
        assert_eq!(m.title_source, TitleSource::None);
    }

    #[test]
    fn write_read_and_observed_title_rules() {
        let d = tempfile::tempdir().expect("tempdir");
        let dir = camino::Utf8Path::from_path(d.path()).expect("utf8");
        let id = MeetingId::parse("2026-10-31T14-02-11Z-k7m2qz").expect("id");
        let mut m = MeetingJson::new(id, App::Teams, Utc::now(), None, EngineKind::Orukeet);
        assert_eq!(m.speakers.len(), 1);
        assert!(m.apply_observed_title("Q4 planning sync"));
        assert!(!m.apply_observed_title("Q4 planning sync"));
        m.title = Some("Mine".into());
        m.title_source = TitleSource::User;
        assert!(!m.apply_observed_title("Other"));
        assert!(m.add_roster_names(["Priya", " priya ", "Tom"]));
        assert_eq!(m.roster, vec!["Priya", "Tom"]);
        m.write(dir).expect("write");
        let back = MeetingJson::read(dir).expect("read");
        assert_eq!(back.title.as_deref(), Some("Mine"));
        assert!(!back.to_summary(None).unreadable);
    }

    fn link(title: &str, confidence: crate::calendar::Confidence) -> CalendarLink {
        CalendarLink {
            event_id: "E1".into(),
            series_id: Some("S1".into()),
            event_title: title.into(),
            start: Utc::now(),
            end: Utc::now(),
            organizer: None,
            expected_attendees: vec![crate::calendar::CalendarPerson {
                name: Some("Janet Jozwik".into()),
                ..Default::default()
            }],
            join_kind: Some("teams".into()),
            confidence,
            matched_by: Vec::new(),
        }
    }

    #[test]
    fn title_precedence_is_user_then_calendar_then_window() {
        use crate::calendar::Confidence::{Confident, Weak};
        let id = MeetingId::new(Utc::now());
        let mut m = MeetingJson::new(id, App::Teams, Utc::now(), None, EngineKind::Orukeet);
        assert!(m.apply_observed_title("RS Support Bot"));
        // A weak match is stored but leaves the title alone.
        assert!(m.apply_calendar(link("Lunch", Weak)));
        assert_eq!(
            (m.title.as_deref(), m.title_source),
            (Some("RS Support Bot"), TitleSource::AxWindow)
        );
        // A confident match titles the meeting, and the window can no longer change it.
        assert!(m.apply_calendar(link("AI Assisted PII removal", Confident)));
        assert_eq!(m.title.as_deref(), Some("AI Assisted PII removal"));
        assert_eq!(m.title_source, TitleSource::Calendar);
        assert!(!m.apply_observed_title("RS Support Bot"));
        assert!(
            !m.apply_calendar(link("Lunch", Weak)),
            "a weak match never replaces a confident one"
        );
        assert_eq!(
            m.calendar.as_ref().map(|c| c.event_title.as_str()),
            Some("AI Assisted PII removal")
        );
        // Expected attendees stay apart from the people seen in the call.
        assert!(m.participants.is_empty() && m.roster.is_empty());
        assert_eq!(
            m.calendar.as_ref().map(|c| c.expected_attendees.len()),
            Some(1)
        );
        // A user title wins over everything, also later calendar matches.
        m.title = Some("My name for it".into());
        m.title_source = TitleSource::User;
        m.apply_calendar(link("Renamed event", Confident));
        assert_eq!(
            (m.title.as_deref(), m.title_source),
            (Some("My name for it"), TitleSource::User)
        );
        assert_eq!(
            m.calendar.as_ref().map(|c| c.event_title.as_str()),
            Some("Renamed event")
        );
    }

    #[test]
    fn a_meeting_json_without_a_calendar_link_still_loads_and_omits_it() {
        let id = MeetingId::new(Utc::now());
        let m = MeetingJson::new(id, App::Teams, Utc::now(), None, EngineKind::Orukeet);
        let v = serde_json::to_value(&m).expect("json");
        assert!(v.get("calendar").is_none());
        let back: MeetingJson = serde_json::from_value(v).expect("load");
        assert!(back.calendar.is_none());
    }
}
