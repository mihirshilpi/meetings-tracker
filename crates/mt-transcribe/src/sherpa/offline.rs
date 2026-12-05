//! `SherpaOfflineWs`: fallback engine over `sherpa-onnx-ws`, one connection per utterance (BACKEND-SPEC 1.3.4).
//!
//! Per source, a task gates the audio, cuts it into utterances with [`UtteranceChunker`] and sends each utterance as
//! one offline request (`[i32 16000][i32 bytes][f32 LE samples]`, one JSON reply). At most
//! `OFFLINE_IN_FLIGHT_PER_SOURCE` requests run at once; results are emitted in utterance order. There are no real
//! partials: `Partial{text:""}` is emitted when an utterance opens so the UI shows its caret.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use futures::stream::{FuturesOrdered, StreamExt};
use mt_core::ids::SegmentId;
use mt_core::ipc::Source;
use mt_core::store::transcript::TranscriptLine;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::SherpaServer;
use super::online::{FinishTimeouts, StreamCmd, finish_cmd, push_cmd, sleep_until_opt};
use super::protocol::SherpaResult;
use super::ws;
use crate::accumulator::{build_words, placeholder_speaker, secs_to_ms};
use crate::constants::{
    OFFLINE_CUT_SILENCE_MS, OFFLINE_IN_FLIGHT_PER_SOURCE, OFFLINE_MAX_UTTERANCE_MS,
    OFFLINE_MIN_UTTERANCE_MS, OFFLINE_REPLY_TIMEOUT_MS, OFFLINE_SOFT_CUT_SILENCE_MS,
    OFFLINE_SOFT_UTTERANCE_MS, SEGMENT_MIN_DURATION_MS, SEGMENT_TAIL_PAD_MS, STREAM_CMD_CAPACITY,
    STREAM_EVENT_CAPACITY,
};
use crate::engine::{
    Engine, EngineCaps, EngineEvent, FinishOutcome, OpenedStream, SourceStream, StreamHandle,
};
use crate::gate::{Gate, samples_to_ms};
use crate::{Error, Result};

/// Trailing gated-out audio kept at the end of a silence-cut utterance.
const KEEP_TRAILING_SILENCE_MS: u64 = 300;

/// Fallback engine: one offline request per utterance.
pub struct SherpaOfflineWs {
    server: Arc<SherpaServer>,
    caps: EngineCaps,
    timeouts: FinishTimeouts,
}

impl SherpaOfflineWs {
    /// Engine over `server` (which should be `ServerKind::Offline`).
    pub fn new(server: Arc<SherpaServer>) -> Self {
        Self {
            server,
            caps: EngineCaps {
                streaming_partials: false,
                max_concurrent_streams: crate::constants::MAX_CONCURRENT_STREAMS,
                name: crate::constants::ENGINE_NAME_OFFLINE,
            },
            timeouts: FinishTimeouts::default(),
        }
    }

    /// Overrides the finish timers (tests; the app uses the 4.1 defaults).
    pub fn with_finish_timeouts(mut self, t: FinishTimeouts) -> Self {
        self.timeouts = t;
        self
    }
}

impl Engine for SherpaOfflineWs {
    fn caps(&self) -> EngineCaps {
        self.caps.clone()
    }
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.server.ensure_ready().await.map(|_| ()) })
    }
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, Result<OpenedStream>> {
        Box::pin(async move {
            self.server.ensure_ready().await?;
            tracing::info!(source = ?s.source, start_ms = s.source_start_ms, next_seq = s.next_seq, "offline stream opened");
            let (cmd_tx, cmd_rx) = mpsc::channel(STREAM_CMD_CAPACITY);
            let (ev_tx, ev_rx) = mpsc::channel(STREAM_EVENT_CAPACITY);
            let queued = Arc::new(AtomicU64::new(0));
            let emitted = Arc::new(AtomicU32::new(0));
            let cancel = CancellationToken::new();
            let task = OfflineTask {
                source: s.source,
                server: self.server.clone(),
                gate: Gate::new(),
                chunker: UtteranceChunker::new(),
                events: ev_tx,
                queued: queued.clone(),
                emitted: emitted.clone(),
                next_seq: s.next_seq,
                count: 0,
                engine_name: self.caps.name,
                dead: false,
                timeouts: self.timeouts,
            };
            tokio::spawn(task.run(cmd_rx, cancel.clone()));
            let handle = OfflineStream {
                source: s.source,
                tx: cmd_tx,
                queued_ms: 0,
                queued,
                emitted,
                cancel,
                timeouts: self.timeouts,
            };
            Ok((Box::new(handle) as Box<dyn StreamHandle>, ev_rx))
        })
    }
    fn shutdown<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async move { self.server.stop().await })
    }
}

/// Collects audio into utterances: cut after 600 ms of silence following speech, at the first 300 ms pause once
/// 6 s long, or at 15 s; min 0.2 s of speech.
pub struct UtteranceChunker {
    buf: Vec<i16>,
    start_ms: Option<u64>,
    silence_ms: u64,
}

/// A closed utterance ready for one request.
pub struct Utterance {
    /// Meeting offset of the first sample.
    pub start_ms: u64,
    /// 16 kHz mono PCM16.
    pub samples: Vec<i16>,
}

impl Utterance {
    /// Length in ms.
    pub fn duration_ms(&self) -> u64 {
        samples_to_ms(self.samples.len())
    }
}

impl UtteranceChunker {
    /// An idle chunker.
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            start_ms: None,
            silence_ms: 0,
        }
    }

    /// Whether an utterance is being collected.
    pub fn is_open(&self) -> bool {
        self.start_ms.is_some()
    }

    /// `speech` = this chunk is speech-like on its own ([`Gate::classify`]'s second value, no hangover).
    ///
    /// Silence before any speech is dropped; after speech it is kept (it may hold word tails) until
    /// `OFFLINE_CUT_SILENCE_MS` of it closes the utterance, which is then trimmed to 300 ms of trailing silence.
    /// An utterance already longer than `OFFLINE_SOFT_UTTERANCE_MS` closes at the first
    /// `OFFLINE_SOFT_CUT_SILENCE_MS` pause.
    pub fn push(&mut self, offset_ms: u64, samples: &[i16], speech: bool) -> Option<Utterance> {
        if samples.is_empty() {
            return None;
        }
        if self.start_ms.is_none() {
            if !speech {
                return None;
            }
            self.start_ms = Some(offset_ms);
        }
        self.buf.extend_from_slice(samples);
        if speech {
            self.silence_ms = 0;
        } else {
            self.silence_ms += samples_to_ms(samples.len());
        }
        if self.silence_ms >= OFFLINE_CUT_SILENCE_MS {
            return self.cut(true);
        }
        let len_ms = samples_to_ms(self.buf.len());
        if len_ms >= OFFLINE_SOFT_UTTERANCE_MS && self.silence_ms >= OFFLINE_SOFT_CUT_SILENCE_MS {
            return self.cut(true);
        }
        if len_ms >= OFFLINE_MAX_UTTERANCE_MS {
            return self.cut(false);
        }
        None
    }

    /// Closes the open utterance (end of stream).
    pub fn flush(&mut self) -> Option<Utterance> {
        self.start_ms?;
        self.cut(true)
    }

    fn cut(&mut self, trim_silence: bool) -> Option<Utterance> {
        let start_ms = self.start_ms.take()?;
        let mut samples = std::mem::take(&mut self.buf);
        let silence_ms = std::mem::take(&mut self.silence_ms);
        let total_ms = samples_to_ms(samples.len());
        let speech_ms = total_ms.saturating_sub(silence_ms);
        if speech_ms < OFFLINE_MIN_UTTERANCE_MS {
            tracing::trace!(speech_ms, "offline: utterance too short; dropped");
            return None;
        }
        if trim_silence && silence_ms > KEEP_TRAILING_SILENCE_MS {
            let drop_ms = silence_ms - KEEP_TRAILING_SILENCE_MS;
            let drop_samples = (drop_ms * 16) as usize;
            samples.truncate(samples.len().saturating_sub(drop_samples));
        }
        Some(Utterance { start_ms, samples })
    }
}

impl Default for UtteranceChunker {
    fn default() -> Self {
        Self::new()
    }
}

/// Push handle of one offline stream.
pub struct OfflineStream {
    source: mt_core::ipc::Source,
    tx: mpsc::Sender<StreamCmd>,
    queued_ms: u64,
    queued: Arc<AtomicU64>,
    emitted: Arc<AtomicU32>,
    cancel: CancellationToken,
    timeouts: FinishTimeouts,
}

impl OfflineStream {
    /// Milliseconds of audio pushed but not yet processed, as of the last push.
    pub fn queued_ms(&self) -> u64 {
        self.queued_ms
    }
}

impl StreamHandle for OfflineStream {
    fn push(&mut self, offset_ms: u64, samples: &[i16]) -> Result<()> {
        push_cmd(
            &self.tx,
            &self.queued,
            &mut self.queued_ms,
            self.source,
            offset_ms,
            samples,
        )
    }
    fn finish(self: Box<Self>) -> BoxFuture<'static, FinishOutcome> {
        let this = *self;
        Box::pin(finish_cmd(
            this.tx,
            this.emitted,
            this.cancel,
            this.timeouts,
            this.source,
        ))
    }
    fn abort(self: Box<Self>) {
        tracing::info!(source = ?self.source, "offline stream aborted");
        self.cancel.cancel();
    }
}

/// Result of one utterance request.
struct Reply {
    start_ms: u64,
    duration_ms: u64,
    result: Result<SherpaResult>,
}

struct OfflineTask {
    source: Source,
    server: Arc<SherpaServer>,
    gate: Gate,
    chunker: UtteranceChunker,
    events: mpsc::Sender<EngineEvent>,
    queued: Arc<AtomicU64>,
    emitted: Arc<AtomicU32>,
    next_seq: u32,
    count: u32,
    engine_name: &'static str,
    dead: bool,
    timeouts: FinishTimeouts,
}

impl OfflineTask {
    async fn run(mut self, mut cmds: mpsc::Receiver<StreamCmd>, cancel: CancellationToken) {
        let mut in_flight: FuturesOrdered<BoxFuture<'static, Reply>> = FuturesOrdered::new();
        let mut finishing: Option<(oneshot::Sender<FinishOutcome>, Instant, Instant)> = None;
        loop {
            let idle_at = finishing.as_ref().map(|f| f.1);
            let hard_at = finishing.as_ref().map(|f| f.2);
            let accept = finishing.is_none() && in_flight.len() < OFFLINE_IN_FLIGHT_PER_SOURCE;
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                () = sleep_until_opt(hard_at) => {
                    if let Some((reply, _, _)) = finishing.take() {
                        tracing::warn!(source = ?self.source, pending = in_flight.len(), "offline finish hard timeout");
                        self.end(reply, true).await;
                    }
                    return;
                }
                () = sleep_until_opt(idle_at) => {
                    if let Some((reply, _, _)) = finishing.take() {
                        tracing::warn!(source = ?self.source, pending = in_flight.len(), "offline finish idle timeout");
                        self.end(reply, true).await;
                    }
                    return;
                }
                Some(reply) = in_flight.next(), if !in_flight.is_empty() => {
                    self.on_reply(reply).await;
                    if let Some(f) = finishing.as_mut() {
                        f.1 = Instant::now() + self.timeouts.idle;
                    }
                    if in_flight.is_empty()
                        && let Some((reply, _, _)) = finishing.take()
                    {
                        self.end(reply, false).await;
                        return;
                    }
                }
                cmd = cmds.recv(), if accept => match cmd {
                    Some(StreamCmd::Audio(offset, samples)) => {
                        self.queued.fetch_sub(samples_to_ms(samples.len()), Ordering::AcqRel);
                        if self.dead {
                            continue;
                        }
                        let (_, speech) = self.gate.classify(offset, &samples);
                        let was_open = self.chunker.is_open();
                        let utt = self.chunker.push(offset, &samples, speech);
                        if !was_open && self.chunker.is_open() {
                            self.emit(EngineEvent::Partial { source: self.source, text: String::new() }).await;
                        }
                        if let Some(u) = utt {
                            in_flight.push_back(self.request(u));
                        }
                    }
                    Some(StreamCmd::Finish(reply)) => {
                        if !self.dead
                            && let Some(u) = self.chunker.flush()
                        {
                            in_flight.push_back(self.request(u));
                        }
                        if in_flight.is_empty() {
                            self.end(reply, false).await;
                            return;
                        }
                        let now = Instant::now();
                        finishing = Some((reply, now + self.timeouts.idle, now + self.timeouts.hard));
                    }
                    None => return,
                },
            }
        }
    }

    /// One utterance request; on failure respawns the server lazily (within its budget) and retries once.
    fn request(&self, u: Utterance) -> BoxFuture<'static, Reply> {
        let server = self.server.clone();
        let source = self.source;
        Box::pin(async move {
            let start_ms = u.start_ms;
            let duration_ms = u.duration_ms();
            let timeout = Duration::from_millis(OFFLINE_REPLY_TIMEOUT_MS);
            let result = match server.ws_url() {
                Some(url) => ws::offline_request(&url, &u.samples, timeout).await,
                None => Err(Error::ServerNotReady(
                    "offline server is not running".into(),
                )),
            };
            let result = match result {
                Ok(r) => Ok(r),
                Err(e) => {
                    tracing::warn!(?source, start_ms, error = %e, "offline request failed; recovering the server");
                    let samples = &u.samples;
                    server
                        .with_recovery(|url| async move {
                            ws::offline_request(&url, samples, timeout).await
                        })
                        .await
                }
            };
            Reply {
                start_ms,
                duration_ms,
                result,
            }
        })
    }

    async fn on_reply(&mut self, reply: Reply) {
        match reply.result {
            Ok(r) => {
                if let Some(line) = self.make_line(reply.start_ms, reply.duration_ms, &r) {
                    self.emit(EngineEvent::Segment(line)).await;
                } else {
                    self.emit(EngineEvent::Partial {
                        source: self.source,
                        text: String::new(),
                    })
                    .await;
                }
            }
            Err(e) => {
                tracing::error!(source = ?self.source, start_ms = reply.start_ms, error = %e, "offline utterance lost");
                let unavailable = self.server.is_unavailable();
                if unavailable && !self.dead {
                    self.dead = true;
                    self.emit(EngineEvent::Unavailable {
                        reason: e.to_string(),
                    })
                    .await;
                }
                self.emit(EngineEvent::StreamError {
                    source: self.source,
                    error: e.to_string(),
                    fatal: unavailable,
                })
                .await;
            }
        }
    }

    fn make_line(
        &mut self,
        start_ms: u64,
        utt_ms: u64,
        r: &SherpaResult,
    ) -> Option<TranscriptLine> {
        let text = r.text.trim();
        if text.is_empty() {
            return None;
        }
        let duration_ms = match r.timestamps.iter().copied().reduce(f64::max) {
            Some(last) => {
                (secs_to_ms(last) + SEGMENT_TAIL_PAD_MS).min(utt_ms.max(SEGMENT_MIN_DURATION_MS))
            }
            None => utt_ms,
        }
        .max(SEGMENT_MIN_DURATION_MS);
        let words = build_words(&r.tokens, &r.timestamps, |ts| start_ms + secs_to_ms(ts));
        let (speaker_key, speaker_source) = placeholder_speaker(self.source);
        let line = TranscriptLine {
            id: SegmentId::new(self.source, self.next_seq),
            offset_ms: start_ms,
            duration_ms,
            source: self.source,
            speaker_key,
            speaker: None,
            speaker_source,
            text: text.to_owned(),
            words,
            engine: self.engine_name.to_owned(),
            truncated: false,
            asr_text: None,
        };
        self.next_seq = self.next_seq.saturating_add(1);
        self.count = self.count.saturating_add(1);
        self.emitted.store(self.count, Ordering::Release);
        Some(line)
    }

    async fn emit(&self, ev: EngineEvent) {
        let _ = self.events.send(ev).await;
    }

    async fn end(&mut self, reply: oneshot::Sender<FinishOutcome>, truncated: bool) {
        self.emit(EngineEvent::Drained {
            source: self.source,
            truncated,
        })
        .await;
        tracing::info!(source = ?self.source, truncated, segments = self.count, "offline stream finished");
        let _ = reply.send(FinishOutcome {
            truncated,
            segments_emitted: self.count,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHUNK: usize = 1_600; // 100 ms

    fn tone(amp: i16) -> Vec<i16> {
        (0..CHUNK)
            .map(|i| if i % 2 == 0 { amp } else { -amp })
            .collect()
    }

    /// Speech-like envelope: (speech_ms, pause_ms) pairs, 100 ms chunks, through a real `Gate`.
    ///
    /// Each utterance comes with the meeting time at which it was cut (when its request can go out).
    fn run_timed(pattern: &[(u64, u64)]) -> Vec<(u64, Utterance)> {
        let mut gate = Gate::new();
        let mut c = UtteranceChunker::new();
        let mut out = Vec::new();
        let mut t = 0u64;
        for &(speech, pause) in pattern {
            for _ in 0..speech / 100 {
                let s = tone(3_000);
                let (_, sp) = gate.classify(t, &s);
                out.extend(c.push(t, &s, sp).map(|u| (t + 100, u)));
                t += 100;
            }
            for _ in 0..pause / 100 {
                let s = tone(0);
                let (_, sp) = gate.classify(t, &s);
                out.extend(c.push(t, &s, sp).map(|u| (t + 100, u)));
                t += 100;
            }
        }
        out.extend(c.flush().map(|u| (t, u)));
        out
    }

    fn run(pattern: &[(u64, u64)]) -> Vec<Utterance> {
        run_timed(pattern).into_iter().map(|(_, u)| u).collect()
    }

    #[test]
    fn cuts_after_600_ms_of_silence() {
        // 2 s speech, 2 s pause, 1.5 s speech, 0.5 s pause (too short to cut), 1 s speech, end.
        let u = run_timed(&[(2_000, 2_000), (1_500, 500), (1_000, 0)]);
        assert_eq!(u.len(), 2);
        assert_eq!(u[0].1.start_ms, 0);
        // The request goes out 600 ms after the speaker stopped (it was 1.5 s with the hangover counted as speech).
        assert_eq!(u[0].0, 2_600);
        // 2 s speech + 300 ms kept of the 600 ms silent tail.
        assert_eq!(u[0].1.duration_ms(), 2_300);
        assert_eq!(u[1].1.start_ms, 4_000);
        assert_eq!(u[1].1.duration_ms(), 3_000);
    }

    #[test]
    fn cuts_at_15_s_of_continuous_speech() {
        let u = run(&[(32_000, 0)]);
        assert_eq!(u.len(), 3);
        assert_eq!(u[0].duration_ms(), 15_000);
        assert_eq!(u[1].start_ms, 15_000);
        assert_eq!(u[2].duration_ms(), 2_000);
    }

    #[test]
    fn a_long_monologue_is_cut_at_breath_pauses() {
        // 40 s of talking with a 300 ms breath every 4 s: no pause reaches 600 ms.
        let pattern: Vec<(u64, u64)> = (0..10).map(|_| (3_700, 300)).collect();
        let u = run_timed(&pattern);
        // Cut at the first breath after 6 s, so text arrives every 8 s here, never in 15 s blocks.
        assert_eq!(u.len(), 5);
        for (i, (cut_at, utt)) in u.iter().enumerate() {
            assert_eq!(utt.start_ms, i as u64 * 8_000);
            assert_eq!(utt.duration_ms(), 8_000);
            assert_eq!(*cut_at, (i as u64 + 1) * 8_000);
        }
        // A short utterance is not cut at a breath.
        let u = run(&[(2_000, 300), (2_000, 300), (1_000, 0)]);
        assert_eq!(u.len(), 1);
    }

    #[test]
    fn drops_bursts_under_200_ms_and_leading_silence() {
        // A 300 ms "yes" is kept…
        let u = run(&[(0, 3_000), (300, 3_000)]);
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].start_ms, 3_000);
        // …a single 100 ms click is not…
        assert!(run(&[(100, 3_000)]).is_empty());
        // …and silence never opens an utterance, not even inside the gate's hangover.
        let mut c = UtteranceChunker::new();
        assert!(c.push(0, &tone(0), false).is_none());
        assert!(!c.is_open());
    }

    #[test]
    fn speech_like_30_s_envelope() {
        // Speech-like envelope: phrases of 1.2–4 s separated by 0.3–1.8 s pauses (deterministic).
        let mut pattern = Vec::new();
        let mut total = 0;
        let mut i = 0u64;
        while total < 30_000 {
            let speech = 1_200 + (i * 700) % 2_900;
            let pause = 300 + (i * 500) % 1_600;
            pattern.push((speech / 100 * 100, pause / 100 * 100));
            total += speech + pause;
            i += 1;
        }
        let u = run(&pattern);
        assert!(!u.is_empty());
        for w in u.windows(2) {
            assert!(
                w[1].start_ms >= w[0].start_ms + w[0].duration_ms(),
                "no overlap"
            );
        }
        for x in &u {
            assert!(x.duration_ms() <= OFFLINE_MAX_UTTERANCE_MS);
            assert!(x.duration_ms() >= OFFLINE_MIN_UTTERANCE_MS);
        }
    }
}
