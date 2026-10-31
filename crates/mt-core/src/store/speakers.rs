//! Speaker records, allocation, rename/merge and display naming (BACKEND-SPEC 1.1.8).

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::meeting_json::MeetingJson;
use super::transcript::TranscriptLine;
use crate::Result;
use crate::ids::SpeakerKey;
use crate::ipc::{self, SpeakerSource};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpeakerRecord {
    pub key: SpeakerKey,
    pub name: Option<String>,
    pub source: SpeakerSource,
    pub colour_index: u8,
    /// "speaker_03" from the diarizer.
    pub cluster: Option<String>,
    pub ax_name: Option<String>,
}

/// The speakers of one meeting (persisted inside meeting.json).
#[derive(Clone, Debug)]
pub struct SpeakerTable {
    records: Vec<SpeakerRecord>,
    next_n: u32,
}

impl SpeakerTable {
    /// Contains "me" (name "Me", source mic, colour 0).
    pub fn new() -> Self {
        todo!()
    }

    pub fn from_json(m: &MeetingJson) -> Self {
        todo!()
    }

    pub fn records(&self) -> &[SpeakerRecord] {
        &self.records
    }

    pub fn get(&self, key: &SpeakerKey) -> Option<&SpeakerRecord> {
        self.records.iter().find(|r| &r.key == key)
    }

    /// next colour = (count) % 8 skipping 0
    pub fn allocate(&mut self, source: SpeakerSource, name: Option<String>) -> SpeakerKey {
        todo!()
    }

    /// Normalised match (case/space-insensitive) else `allocate(Ax, Some(name))`.
    pub fn key_for_ax_name(&mut self, name: &str) -> SpeakerKey {
        todo!()
    }

    /// Existing record with this cluster, else `allocate(Diarization, None)`.
    pub fn key_for_cluster(&mut self, cluster: &str) -> SpeakerKey {
        todo!()
    }

    /// Rename: sets name+source=User. If another record has the same normalised name, merge into *that* record and
    /// return (surviving, removed).
    pub fn rename(
        &mut self,
        key: &SpeakerKey,
        name: &str,
    ) -> Result<(SpeakerKey, Option<SpeakerKey>)> {
        todo!()
    }

    /// name, or "Speaker N" where N = ordinal among unnamed non-me records (stable), or "Me".
    pub fn display_name(&self, key: &SpeakerKey) -> String {
        todo!()
    }

    /// Fills segment_count, speech_ms.
    pub fn to_ipc(&self, stats: &SpeakerStats) -> Vec<ipc::Speaker> {
        todo!()
    }

    /// Display names in speaking-time order, "Me" last; roster names not matched to a speaker appended.
    pub fn participants(&self, stats: &SpeakerStats, roster: &[String]) -> Vec<String> {
        todo!()
    }
}

impl Default for SpeakerTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-speaker (segments, speech_ms).
#[derive(Clone, Debug, Default)]
pub struct SpeakerStats(pub HashMap<SpeakerKey, (u32, u64)>);

impl SpeakerStats {
    pub fn from_lines(lines: &[TranscriptLine]) -> Self {
        todo!()
    }
}

/// Case- and whitespace-insensitive comparison key for names.
pub fn normalise_name(name: &str) -> String {
    todo!()
}
