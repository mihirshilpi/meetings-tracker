//! Identifier newtypes (BACKEND-SPEC 1.1.2). All serialise as plain strings and have a `String` JSON schema.

use std::fmt;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::ipc::Source;

/// Folder name under meetings/. Format: "2026-10-31T14-02-11Z-k7m2qz". Validated on parse (no path separators, no "..").
#[derive(
    Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct MeetingId(String);

impl MeetingId {
    /// Onboarding test recording, never persisted.
    pub const TEST: &'static str = "test";

    /// Mints `"<started_at` as `%Y-%m-%dT%H-%M-%SZ>-<shortid()>".`
    pub fn new(started_at: DateTime<Utc>) -> Self {
        todo!()
    }

    pub fn parse(s: &str) -> Result<Self> {
        todo!()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Parsed from the prefix, for sorting when meeting.json is unreadable.
    pub fn started_at_hint(&self) -> Option<DateTime<Utc>> {
        todo!()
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

    pub fn source(&self) -> Source {
        if self.0.starts_with('m') {
            Source::Mic
        } else {
            Source::System
        }
    }

    pub fn seq(&self) -> u32 {
        self.0[2..].parse().unwrap_or(0)
    }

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
    pub fn new() -> Self {
        Self(format!("call-{}", uuid::Uuid::now_v7()))
    }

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

    pub fn me() -> Self {
        Self(Self::ME.to_owned())
    }

    pub fn numbered(n: u32) -> Self {
        Self(format!("s{n}"))
    }

    pub fn unresolved() -> Self {
        Self(Self::UNRESOLVED.to_owned())
    }

    pub fn is_me(&self) -> bool {
        self.0 == Self::ME
    }

    pub fn is_unresolved(&self) -> bool {
        self.0 == Self::UNRESOLVED
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SpeakerKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 6 lowercase Crockford base32 chars from the low 30 bits of a uuid v7.
pub fn shortid() -> String {
    todo!()
}
