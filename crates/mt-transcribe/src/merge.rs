//! Cluster merge, AX reconciliation and rename suggestions (BACKEND-SPEC 1.3.7). Pure functions.

use mt_core::ids::SpeakerKey;
use mt_core::ipc::{self, Source};
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::speakers::SpeakerTable;
use mt_core::store::transcript::TranscriptLine;

use crate::diarize::Cluster;

#[derive(Clone, Debug)]
pub struct MergeOptions {
    /// System
    pub diarized_source: Source,
    /// MAX_SPEAKER_COUNT = 8
    pub cap: Option<u32>,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            diarized_source: Source::System,
            cap: Some(crate::constants::MAX_SPEAKER_COUNT),
        }
    }
}

#[derive(Clone, Debug)]
pub struct MergeResult {
    pub lines: Vec<TranscriptLine>,
    pub relabels: Vec<ipc::Relabel>,
    pub clusters_used: u32,
}

/// For each line with source == diarized_source: pick the cluster with the largest overlap of [offset, offset+duration],
/// else the one nearest the midpoint; map cluster -> SpeakerKey via `speakers.key_for_cluster` unless the line already
/// has speaker_source == ax|user (AX names and user renames win over clusters). Mic lines are forced to `me`. Lines with
/// speaker_source == diarization from an earlier run are re-evaluated (rerun_diarization).
pub fn merge_clusters(
    lines: &[TranscriptLine],
    clusters: &[Cluster],
    speakers: &mut SpeakerTable,
    opts: &MergeOptions,
) -> MergeResult {
    todo!()
}

/// Keep top-`cap` by total duration; relabel the rest to the longest.
pub fn cap_speaker_clusters(clusters: Vec<Cluster>, cap: u32) -> Vec<Cluster> {
    todo!()
}

/// If a cluster's segments were mostly (>= 60% of speech ms) labelled with one AX name during the call, the cluster's
/// record is merged into that name's record (source stays ax). Returns the merges applied as (removed, kept).
pub fn reconcile_ax_names(
    lines: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
) -> Vec<(SpeakerKey, SpeakerKey)> {
    todo!()
}

/// Suggestions for the rename popover (UI-SPEC 2.5): unassigned AX roster names from this meeting first ("this_call"),
/// then recent names by frequency ("recent"); at most `SPEAKER_SUGGESTIONS_MAX`.
pub fn suggestions(
    meeting: &MeetingJson,
    speakers: &SpeakerTable,
    recent: &[(String, u32)],
) -> Vec<ipc::Suggestion> {
    todo!()
}

pub const AX_RECONCILE_SHARE: f64 = 0.60;
