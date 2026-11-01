//! Identifier newtypes (BACKEND-SPEC 1.1.2). All serialise as plain strings and have a `String` JSON schema.

use std::fmt;

use chrono::{DateTime, NaiveDateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::Result;
use crate::ipc::Source;

/// Folder name under meetings/. Format: "2026-10-31T14-02-11Z-k7m2qz". Validated on parse (no path separators, no "..").
///
/// Deserialisation runs the same validation as [`MeetingId::parse`], so an id that arrives over IPC or MCP can never
/// escape the meetings directory when joined onto it.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct MeetingId(String);

/// `strftime` pattern of the timestamp prefix of a minted [`MeetingId`].
const MEETING_ID_TIME_FORMAT: &str = "%Y-%m-%dT%H-%M-%SZ";
/// Length of the timestamp prefix (`2026-10-31T14-02-11Z`).
const MEETING_ID_TIME_LEN: usize = 20;
/// Upper bound on any meeting id (a minted one is 27 bytes); keeps folder names sane on every filesystem.
pub const MEETING_ID_MAX_LEN: usize = 64;

impl MeetingId {
    /// Onboarding test recording, never persisted.
    pub const TEST: &'static str = "test";

    /// Mints `"<started_at` as `%Y-%m-%dT%H-%M-%SZ>-<shortid()>".`
    pub fn new(started_at: DateTime<Utc>) -> Self {
        Self(format!(
            "{}-{}",
            started_at.format(MEETING_ID_TIME_FORMAT),
            shortid()
        ))
    }

    /// Validates `s` as a folder-safe id: 1..=64 bytes of `[A-Za-z0-9._-]`, not starting with `.` and without `..`.
    /// Minted ids always pass; so does [`MeetingId::TEST`]. Anything else is `Error::InvalidId`.
    pub fn parse(s: &str) -> Result<Self> {
        let valid = !s.is_empty()
            && s.len() <= MEETING_ID_MAX_LEN
            && !s.starts_with('.')
            && !s.contains("..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if valid {
            Ok(Self(s.to_owned()))
        } else {
            Err(crate::Error::InvalidId(s.to_owned()))
        }
    }

    /// The folder name.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Parsed from the prefix, for sorting when meeting.json is unreadable.
    pub fn started_at_hint(&self) -> Option<DateTime<Utc>> {
        let prefix = self.0.get(..MEETING_ID_TIME_LEN)?;
        NaiveDateTime::parse_from_str(prefix, MEETING_ID_TIME_FORMAT)
            .ok()
            .map(|naive| naive.and_utc())
    }

    /// True for the onboarding test id, which is never written to disk or the index.
    pub fn is_test(&self) -> bool {
        self.0 == Self::TEST
    }
}

impl<'de> Deserialize<'de> for MeetingId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

impl std::str::FromStr for MeetingId {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl fmt::Display for MeetingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// "m-000017" (mic) or "s-000123" (system). Sequence is per source, zero-padded 6, monotonic within a meeting
/// (continues across resume).
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct SegmentId(String);

impl SegmentId {
    /// `m-<seq>` for the mic, `s-<seq>` for system audio; `seq` zero-padded to 6 digits.
    pub fn new(source: Source, seq: u32) -> Self {
        let prefix = match source {
            Source::Mic => 'm',
            Source::System => 's',
        };
        Self(format!("{prefix}-{seq:06}"))
    }

    /// Accepts exactly `[ms]-<6 digits>`; anything else is `Error::InvalidId`.
    pub fn parse(s: &str) -> Result<Self> {
        let valid = s.len() == 8
            && (s.starts_with("m-") || s.starts_with("s-"))
            && s[2..].bytes().all(|b| b.is_ascii_digit());
        if valid {
            Ok(Self(s.to_owned()))
        } else {
            Err(crate::Error::InvalidId(s.to_owned()))
        }
    }

    /// The source encoded in the prefix.
    pub fn source(&self) -> Source {
        if self.0.starts_with('m') {
            Source::Mic
        } else {
            Source::System
        }
    }

    /// The per-source sequence number (0 if the id was built unchecked and is malformed).
    pub fn seq(&self) -> u32 {
        self.0[2..].parse().unwrap_or(0)
    }

    /// The id as written in `transcript.jsonl`.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SegmentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Detection episode id: `"call-<uuidv7>".` Lives from Candidate to the end of the Teams mic-ownership episode.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct CallId(String);

impl CallId {
    /// A new episode id from a fresh UUIDv7.
    pub fn new() -> Self {
        Self(format!("call-{}", uuid::Uuid::now_v7()))
    }

    /// The id as sent over IPC.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for CallId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for CallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Speaker key: "me" (mic source), or `"s<N>"` allocated sequentially per meeting (N starts at 1). The *source* of a
/// name lives in the Speaker record, not in the key. Keys are never reused within a meeting; merges rewrite segments
/// to the surviving key and delete the other record.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct SpeakerKey(String);

impl SpeakerKey {
    pub const ME: &'static str = "me";
    /// Sentinel for system segments whose speaker is not yet known (BACKEND-SPEC 1.3.1). Must never reach disk.
    pub const UNRESOLVED: &'static str = "s?";

    /// The key of the local microphone speaker.
    pub fn me() -> Self {
        Self(Self::ME.to_owned())
    }

    /// `s<N>`; `N` starts at 1 and is never reused within a meeting.
    pub fn numbered(n: u32) -> Self {
        Self(format!("s{n}"))
    }

    /// The sentinel for a system segment whose speaker is not known yet.
    pub fn unresolved() -> Self {
        Self(Self::UNRESOLVED.to_owned())
    }

    /// True for the local microphone speaker.
    pub fn is_me(&self) -> bool {
        self.0 == Self::ME
    }

    /// True for the not-yet-resolved sentinel.
    pub fn is_unresolved(&self) -> bool {
        self.0 == Self::UNRESOLVED
    }

    /// The key as stored in `transcript.jsonl` and `meeting.json`.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SpeakerKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Crockford base32 alphabet, lowercase (no i, l, o, u).
const CROCKFORD: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// 6 lowercase Crockford base32 chars from the low 30 bits of a uuid v7.
pub fn shortid() -> String {
    shortid_from_bits(uuid::Uuid::now_v7().as_u128())
}

/// Encodes the low 30 bits of `bits` as 6 Crockford base32 chars, most significant first.
fn shortid_from_bits(bits: u128) -> String {
    let low30 = (bits & 0x3FFF_FFFF) as u32;
    (0..6)
        .rev()
        .map(|i| CROCKFORD[((low30 >> (i * 5)) & 0x1F) as usize] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, s)
            .single()
            .expect("valid date")
    }

    #[test]
    fn new_formats_prefix_and_shortid() {
        let id = MeetingId::new(at(2026, 10, 31, 14, 2, 11));
        let s = id.as_str();
        assert_eq!(s.len(), 27);
        assert!(s.starts_with("2026-10-31T14-02-11Z-"), "{s}");
        assert!(s[21..].bytes().all(|b| CROCKFORD.contains(&b)));
    }

    #[test]
    fn parse_format_round_trip() {
        let id = MeetingId::new(at(2026, 1, 2, 3, 4, 5));
        let parsed = MeetingId::parse(id.as_str()).expect("minted id parses");
        assert_eq!(parsed, id);
        assert_eq!(parsed.to_string(), id.as_str());
        let json = serde_json::to_string(&id).expect("serialise");
        let back: MeetingId = serde_json::from_str(&json).expect("deserialise");
        assert_eq!(back, id);
        assert_eq!(id.started_at_hint(), Some(at(2026, 1, 2, 3, 4, 5)));
    }

    #[test]
    fn parse_rejects_unsafe_ids() {
        let long = "a".repeat(MEETING_ID_MAX_LEN + 1);
        for bad in [
            "",
            "..",
            "a/../b",
            "a/b",
            "a\\b",
            ".hidden",
            "x..y",
            "a b",
            "é",
            long.as_str(),
        ] {
            assert!(MeetingId::parse(bad).is_err(), "{bad:?} must be rejected");
            let json = serde_json::to_string(bad).expect("serialise str");
            assert!(
                serde_json::from_str::<MeetingId>(&json).is_err(),
                "{bad:?} must not deserialise"
            );
        }
        assert!(
            MeetingId::parse(MeetingId::TEST)
                .expect("test id")
                .is_test()
        );
        assert_eq!(
            MeetingId::parse("test").expect("test").started_at_hint(),
            None
        );
    }

    #[test]
    fn ids_order_by_time() {
        let a = MeetingId::new(at(2026, 10, 31, 9, 0, 0));
        let b = MeetingId::new(at(2026, 10, 31, 14, 0, 0));
        let c = MeetingId::new(at(2026, 11, 1, 8, 0, 0));
        let mut v = vec![c.clone(), a.clone(), b.clone()];
        v.sort();
        assert_eq!(v, vec![a, b, c]);
    }

    #[test]
    fn shortid_encodes_low_30_bits() {
        assert_eq!(shortid_from_bits(0), "000000");
        assert_eq!(shortid_from_bits(0x3FFF_FFFF), "zzzzzz");
        assert_eq!(shortid_from_bits(u128::MAX << 30), "000000");
        assert_eq!(shortid_from_bits(33), "000011");
        let s = shortid();
        assert_eq!(s.len(), 6);
    }

    #[test]
    fn segment_id_round_trip() {
        let id = SegmentId::new(Source::System, 123);
        assert_eq!(id.as_str(), "s-000123");
        assert_eq!(id.source(), Source::System);
        assert_eq!(id.seq(), 123);
        assert_eq!(
            SegmentId::parse("m-000017").expect("valid").source(),
            Source::Mic
        );
        assert!(SegmentId::parse("x-000001").is_err());
        assert!(SegmentId::parse("m-00001").is_err());
    }

    #[test]
    fn speaker_keys() {
        assert!(SpeakerKey::me().is_me());
        assert_eq!(SpeakerKey::numbered(3).as_str(), "s3");
        assert!(SpeakerKey::unresolved().is_unresolved());
        assert!(CallId::new().as_str().starts_with("call-"));
    }
}
