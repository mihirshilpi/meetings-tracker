//! Transcribing a finished meeting again from its kept audio.
//!
//! The audio of each side is pushed through the same [`Engine`] a live recording uses, as fast as the engine takes
//! it. The new lines replace the old ones; labels a person or the meeting app gave (renames, names read from Teams)
//! are carried over by time, and everything else is left for speaker detection, which runs next.

use std::time::Duration;

use camino::Utf8Path;
use mt_core::ipc::{Source, SpeakerSource};
use mt_core::store::speakers::SpeakerTable;
use mt_core::store::transcript::TranscriptLine;
use mt_transcribe::engine::{Engine, EngineEvent, SourceStream};
use tokio_util::sync::CancellationToken;

use super::speakers::SpeakerResolver;

/// Samples per push: 100 ms, the size live capture delivers.
const CHUNK_SAMPLES: usize = 1_600;
/// Wait before retrying a push the engine refused because its queue is full.
const BACKPRESSURE_WAIT: Duration = Duration::from_millis(15);
/// Longest wait for one stream to hand back its last lines after the audio ends.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(600);

fn take_events(
    rx: &mut tokio::sync::mpsc::Receiver<EngineEvent>,
    lines: &mut Vec<TranscriptLine>,
) -> crate::Result<()> {
    while let Ok(ev) = rx.try_recv() {
        on_event(ev, lines)?;
    }
    Ok(())
}

fn on_event(ev: EngineEvent, lines: &mut Vec<TranscriptLine>) -> crate::Result<()> {
    match ev {
        EngineEvent::Segment(line) => lines.push(line),
        EngineEvent::StreamError {
            error, fatal: true, ..
        } => {
            return Err(crate::Error::Internal(format!(
                "transcription failed: {error}"
            )));
        }
        EngineEvent::Unavailable { reason } => {
            return Err(crate::Error::Internal(format!(
                "the speech model is not available: {reason}"
            )));
        }
        EngineEvent::Partial { .. }
        | EngineEvent::StreamError { .. }
        | EngineEvent::Drained { .. } => {}
    }
    Ok(())
}

/// Transcribes one 16 kHz mono WAV as `source`. `progress` gets 0..=1 as audio is consumed.
pub async fn transcribe_wav(
    engine: &dyn Engine,
    source: Source,
    wav: &Utf8Path,
    cancel: &CancellationToken,
    progress: &(dyn Fn(f32) + Send + Sync),
) -> crate::Result<Vec<TranscriptLine>> {
    let samples = mt_core::audio_codec::decode_samples(wav, 0, None)?;
    engine
        .ensure_ready()
        .await
        .map_err(|e| crate::Error::Internal(format!("the speech model did not start: {e}")))?;
    let (mut handle, mut rx) = engine
        .open(SourceStream {
            source,
            source_start_ms: 0,
            next_seq: 0,
        })
        .await
        .map_err(|e| {
            crate::Error::Internal(format!("could not open a transcription stream: {e}"))
        })?;
    let mut lines = Vec::new();
    let total = samples.len().max(1);
    for (i, chunk) in samples.chunks(CHUNK_SAMPLES).enumerate() {
        let offset_ms = (i * CHUNK_SAMPLES) as u64 * 1000 / u64::from(mt_core::audio::SAMPLE_RATE);
        loop {
            if cancel.is_cancelled() {
                handle.abort();
                return Err(crate::Error::Cancelled);
            }
            match handle.push(offset_ms, chunk) {
                Ok(()) => break,
                Err(mt_transcribe::Error::Backpressure { .. }) => {
                    take_events(&mut rx, &mut lines)?;
                    tokio::time::sleep(BACKPRESSURE_WAIT).await;
                }
                Err(e) => {
                    handle.abort();
                    return Err(crate::Error::Internal(format!("transcription failed: {e}")));
                }
            }
        }
        take_events(&mut rx, &mut lines)?;
        if i % 50 == 0 {
            progress((i * CHUNK_SAMPLES) as f32 / total as f32);
            // Let the engine's own tasks run between bursts.
            tokio::task::yield_now().await;
        }
    }
    let finish = tokio::spawn(handle.finish());
    let drain = async {
        while let Some(ev) = rx.recv().await {
            on_event(ev, &mut lines)?;
        }
        Ok::<(), crate::Error>(())
    };
    tokio::select! {
        r = tokio::time::timeout(DRAIN_TIMEOUT, drain) => {
            r.map_err(|_| crate::Error::Internal("transcription did not finish".into()))??;
        }
        () = cancel.cancelled() => {
            finish.abort();
            return Err(crate::Error::Cancelled);
        }
    }
    let _ = finish.await;
    progress(1.0);
    Ok(lines)
}

fn overlap_ms(a: &TranscriptLine, b: &TranscriptLine) -> u64 {
    a.end_ms()
        .min(b.end_ms())
        .saturating_sub(a.offset_ms.max(b.offset_ms))
}

/// Whether an old line's label is one to keep: a person set it, or the meeting app named the speaker.
fn label_is_kept(old: &TranscriptLine, speakers: &SpeakerTable) -> bool {
    let by_record = speakers
        .get(&old.speaker_key)
        .is_some_and(|r| matches!(r.source, SpeakerSource::User | SpeakerSource::Ax));
    by_record || matches!(old.speaker_source, SpeakerSource::User | SpeakerSource::Ax)
}

/// Gives every new line a speaker. A new system line takes the label of the old line it overlaps most, when that
/// label is one a person or the meeting app gave and the overlap covers at least half of the new line. The rest get
/// fresh placeholder speakers, which speaker detection replaces.
pub fn carry_over_labels(
    old: &[TranscriptLine],
    new: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
) {
    let kept: Vec<&TranscriptLine> = old
        .iter()
        .filter(|l| l.source == Source::System && label_is_kept(l, speakers))
        .collect();
    let mut resolver = SpeakerResolver::new();
    for line in new.iter_mut() {
        if line.source == Source::System {
            let best = kept
                .iter()
                .map(|o| (overlap_ms(o, line), *o))
                .max_by_key(|(ms, _)| *ms);
            if let Some((ms, o)) = best
                && ms * 2 >= line.duration_ms.max(1)
            {
                line.speaker_key = o.speaker_key.clone();
                line.speaker_source = o.speaker_source;
            }
        }
        resolver.resolve(line, speakers);
    }
}

#[cfg(test)]
mod tests {
    use mt_core::{SegmentId, SpeakerKey};

    use super::*;

    fn line(source: Source, seq: u32, offset_ms: u64, duration_ms: u64) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(source, seq),
            offset_ms,
            duration_ms,
            source,
            speaker_key: if source == Source::Mic {
                SpeakerKey::me()
            } else {
                SpeakerKey::unresolved()
            },
            speaker: None,
            speaker_source: SpeakerSource::Diarization,
            text: "x".into(),
            words: Vec::new(),
            engine: "test".into(),
            truncated: false,
            asr_text: None,
        }
    }

    #[test]
    fn names_from_the_call_and_renames_survive_guesses_do_not() {
        let mut speakers = SpeakerTable::new();
        let priya = speakers.key_for_ax_name("Priya");
        let guessed = speakers.allocate(SpeakerSource::Diarization, None);
        let renamed = speakers.key_for_user_name("Dan").expect("user");
        let mut old = vec![
            line(Source::System, 0, 0, 4000),
            line(Source::System, 1, 5000, 4000),
            line(Source::System, 2, 10_000, 4000),
        ];
        old[0].speaker_key = priya.clone();
        old[0].speaker_source = SpeakerSource::Ax;
        old[1].speaker_key = guessed.clone();
        old[2].speaker_key = renamed.clone();
        old[2].speaker_source = SpeakerSource::User;

        // The new pass cut the audio differently.
        let mut new = vec![
            line(Source::System, 0, 200, 3000),
            line(Source::System, 1, 3500, 1400),
            line(Source::System, 2, 5200, 3000),
            line(Source::System, 3, 10_500, 2000),
            line(Source::Mic, 0, 9000, 800),
        ];
        carry_over_labels(&old, &mut new, &mut speakers);
        assert_eq!(new[0].speaker_key, priya);
        assert_eq!(new[0].speaker_source, SpeakerSource::Ax);
        assert_ne!(new[1].speaker_key, priya, "500 ms of 1400 is under half");
        assert_ne!(
            new[2].speaker_key, guessed,
            "a guessed label is not carried"
        );
        assert_eq!(new[2].speaker_source, SpeakerSource::Diarization);
        assert_eq!(new[3].speaker_key, renamed);
        assert_eq!(new[3].speaker.as_deref(), Some("Dan"));
        assert_eq!(new[4].speaker_key, SpeakerKey::me());
        assert!(new.iter().all(|l| !l.speaker_key.is_unresolved()));
    }
}
