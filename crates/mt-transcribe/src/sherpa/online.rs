//! `SherpaOnlineWs`: streaming engine over `sherpa-onnx-online-ws` (BACKEND-SPEC 1.3.3, lifecycle 4.6).
//!
//! One WebSocket per audio source. A single task per stream owns the socket, the [`Gate`] and the
//! [`SegmentAccumulator`]; [`OnlineStream::push`] only enqueues (non-blocking, bounded). Lifecycle:
//!
//! ```text
//! Streaming   --push-------------------> gate -> f32 LE binary frame; accumulator.note_sent
//! Streaming   --text result------------> accumulator -> Partial / Segment events
//! Streaming   --socket closed/error----> flush open segment (truncated) ; StreamError{fatal:false} ;
//!                                        ensure_ready (lazy respawn) + reconnect once -> Streaming (ids keep counting)
//!                                        else Unavailable (budget spent) + StreamError{fatal:true} -> Dead
//! finish()    --send "Done"------------> Finishing (idle 10 s re-armed per message, hard 30 s)
//! Finishing   --"Done!"----------------> flush open segment ; Drained{truncated:false}
//! Finishing   --idle/hard/close--------> flush open segment truncated ; Drained{truncated:true}
//! abort()     -------------------------> close socket, no further events
//! ```

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{SinkExt, StreamExt};
use mt_core::ipc::Source;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use super::SherpaServer;
use super::protocol::{DONE, DONE_ACK, SherpaResult, encode_f32_le};
use super::ws::{self, WsStream};
use crate::accumulator::{AccOutput, SegmentAccumulator};
use crate::constants::{
    FINISH_HARD_TIMEOUT_MS, FINISH_IDLE_TIMEOUT_MS, STREAM_BACKPRESSURE_MS, STREAM_CMD_CAPACITY,
    STREAM_EVENT_CAPACITY, STREAM_MAX_RECONNECTS,
};
use crate::engine::{
    Engine, EngineCaps, EngineEvent, FinishOutcome, OpenedStream, SourceStream, StreamHandle,
};
use crate::gate::{Gate, samples_to_ms};
use crate::{Error, Result};

/// Finish timers of one stream (BACKEND-SPEC 4.1: 10 s idle, 30 s hard).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FinishTimeouts {
    /// After `Done`, no frame for this long ⇒ truncated.
    pub idle: Duration,
    /// Absolute cap on `finish()`.
    pub hard: Duration,
}

impl Default for FinishTimeouts {
    fn default() -> Self {
        Self {
            idle: Duration::from_millis(FINISH_IDLE_TIMEOUT_MS),
            hard: Duration::from_millis(FINISH_HARD_TIMEOUT_MS),
        }
    }
}

/// Streaming engine: one connection to the online server per audio source.
pub struct SherpaOnlineWs {
    server: Arc<SherpaServer>,
    caps: EngineCaps,
    timeouts: FinishTimeouts,
}

impl SherpaOnlineWs {
    /// Engine over `server` (which should be `ServerKind::Online`).
    pub fn new(server: Arc<SherpaServer>) -> Self {
        Self {
            server,
            caps: EngineCaps {
                streaming_partials: true,
                max_concurrent_streams: crate::constants::MAX_CONCURRENT_STREAMS,
                name: crate::constants::ENGINE_NAME_ONLINE,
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

impl Engine for SherpaOnlineWs {
    fn caps(&self) -> EngineCaps {
        self.caps.clone()
    }
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.server.ensure_ready().await.map(|_| ()) })
    }
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, Result<OpenedStream>> {
        Box::pin(async move {
            self.server.ensure_ready().await?;
            let url = self.server.ws_url().ok_or_else(|| {
                Error::ServerNotReady("server stopped while opening a stream".into())
            })?;
            let socket = ws::connect(&url).await?;
            tracing::info!(source = ?s.source, %url, start_ms = s.source_start_ms, next_seq = s.next_seq, "online stream opened");

            let (cmd_tx, cmd_rx) = mpsc::channel(STREAM_CMD_CAPACITY);
            let (ev_tx, ev_rx) = mpsc::channel(STREAM_EVENT_CAPACITY);
            let queued = Arc::new(AtomicU64::new(0));
            let emitted = Arc::new(AtomicU32::new(0));
            let cancel = CancellationToken::new();
            let task = StreamTask {
                source: s.source,
                server: self.server.clone(),
                socket: Some(socket),
                acc: SegmentAccumulator::new(
                    s.source,
                    s.source_start_ms,
                    s.next_seq,
                    self.caps.name,
                ),
                gate: Gate::new(),
                events: ev_tx,
                queued: queued.clone(),
                emitted: emitted.clone(),
                reconnects: 0,
                last_end_ms: s.source_start_ms,
                pending_rebase: false,
                timeouts: self.timeouts,
            };
            tokio::spawn(task.run(cmd_rx, cancel.clone()));
            let handle = OnlineStream {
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

/// Commands from the handle to the stream task.
pub(crate) enum StreamCmd {
    Audio(u64, Vec<i16>),
    Finish(oneshot::Sender<FinishOutcome>),
}

/// One recognizer stream: writer task (push -> f32 LE binary), reader task (text -> `SegmentAccumulator`).
pub struct OnlineStream {
    source: mt_core::ipc::Source,
    tx: mpsc::Sender<StreamCmd>,
    /// Snapshot of the queue depth at the last push (diagnostics).
    queued_ms: u64,
    queued: Arc<AtomicU64>,
    emitted: Arc<AtomicU32>,
    cancel: CancellationToken,
    timeouts: FinishTimeouts,
}

impl OnlineStream {
    /// Milliseconds of audio pushed but not yet handed to the socket, as of the last push.
    pub fn queued_ms(&self) -> u64 {
        self.queued_ms
    }
}

impl StreamHandle for OnlineStream {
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
        tracing::info!(source = ?self.source, "online stream aborted");
        self.cancel.cancel();
    }
}

/// Shared `push` of both engines: bounded, non-blocking, with the 10 s backpressure rule.
pub(crate) fn push_cmd(
    tx: &mpsc::Sender<StreamCmd>,
    queued: &AtomicU64,
    snapshot: &mut u64,
    source: Source,
    offset_ms: u64,
    samples: &[i16],
) -> Result<()> {
    if samples.is_empty() {
        return Ok(());
    }
    let ms = samples_to_ms(samples.len());
    let now = queued.load(Ordering::Acquire);
    *snapshot = now;
    if now > STREAM_BACKPRESSURE_MS {
        return Err(Error::Backpressure { queued_ms: now });
    }
    queued.fetch_add(ms, Ordering::AcqRel);
    match tx.try_send(StreamCmd::Audio(offset_ms, samples.to_vec())) {
        Ok(()) => Ok(()),
        Err(mpsc::error::TrySendError::Full(_)) => {
            queued.fetch_sub(ms, Ordering::AcqRel);
            Err(Error::Backpressure { queued_ms: now })
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            queued.fetch_sub(ms, Ordering::AcqRel);
            Err(Error::WebSocket(format!("{source:?} stream is closed")))
        }
    }
}

/// Shared `finish` of both engines: hand `Finish` to the task and wait (bounded) for its outcome.
pub(crate) async fn finish_cmd(
    tx: mpsc::Sender<StreamCmd>,
    emitted: Arc<AtomicU32>,
    cancel: CancellationToken,
    timeouts: FinishTimeouts,
    source: Source,
) -> FinishOutcome {
    let dead = || FinishOutcome {
        truncated: true,
        segments_emitted: emitted.load(Ordering::Acquire),
    };
    let (reply_tx, reply_rx) = oneshot::channel();
    // The queue may hold up to 10 s of audio; the task drains it before acting on Finish.
    let budget =
        timeouts.hard + Duration::from_millis(STREAM_BACKPRESSURE_MS) + Duration::from_secs(2);
    let fut = async {
        if tx.send(StreamCmd::Finish(reply_tx)).await.is_err() {
            return dead();
        }
        reply_rx.await.unwrap_or_else(|_| dead())
    };
    match tokio::time::timeout(budget, fut).await {
        Ok(o) => o,
        Err(_) => {
            tracing::error!(?source, "stream task did not finish in time; aborting it");
            cancel.cancel();
            dead()
        }
    }
}

/// What ended the socket read.
enum Incoming {
    Result(SherpaResult),
    DoneAck,
    Closed(String),
    Other,
}

struct StreamTask {
    source: Source,
    server: Arc<SherpaServer>,
    socket: Option<WsStream>,
    acc: SegmentAccumulator,
    gate: Gate,
    events: mpsc::Sender<EngineEvent>,
    queued: Arc<AtomicU64>,
    emitted: Arc<AtomicU32>,
    reconnects: u32,
    /// Meeting offset just after the last pushed chunk (rebase point after a reconnect).
    last_end_ms: u64,
    /// The next sent chunk starts a fresh server stream (after a reconnect).
    pending_rebase: bool,
    timeouts: FinishTimeouts,
}

impl StreamTask {
    async fn run(mut self, mut cmds: mpsc::Receiver<StreamCmd>, cancel: CancellationToken) {
        let mut finishing: Option<(oneshot::Sender<FinishOutcome>, Instant, Instant)> = None;
        loop {
            let idle_at = finishing.as_ref().map(|f| f.1);
            let hard_at = finishing.as_ref().map(|f| f.2);
            let Some(socket) = self.socket.as_mut() else {
                // Dead stream: answer a Finish, refuse the rest.
                match cmds.recv().await {
                    Some(StreamCmd::Finish(reply)) => {
                        let _ = reply.send(self.outcome(true));
                        return;
                    }
                    Some(StreamCmd::Audio(_, s)) => {
                        self.queued
                            .fetch_sub(samples_to_ms(s.len()), Ordering::AcqRel);
                        continue;
                    }
                    None => return,
                }
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    if let Some(mut s) = self.socket.take() {
                        let _ = s.close(None).await;
                    }
                    return;
                }
                () = sleep_until_opt(hard_at) => {
                    tracing::warn!(source = ?self.source, "finish hard timeout; truncating");
                    if let Some((reply, _, _)) = finishing.take() {
                        self.end(reply, true).await;
                    }
                    return;
                }
                () = sleep_until_opt(idle_at) => {
                    tracing::warn!(source = ?self.source, "no result for the finish idle timeout; truncating");
                    if let Some((reply, _, _)) = finishing.take() {
                        self.end(reply, true).await;
                    }
                    return;
                }
                msg = socket.next() => {
                    let incoming = match msg {
                        Some(Ok(Message::Text(t))) => {
                            if t.as_str().trim() == DONE_ACK {
                                Incoming::DoneAck
                            } else {
                                match SherpaResult::parse(t.as_str(), self.current_segment()) {
                                    Some(r) => Incoming::Result(r),
                                    None => Incoming::Other,
                                }
                            }
                        }
                        Some(Ok(Message::Close(f))) => Incoming::Closed(format!("closed by server: {f:?}")),
                        Some(Ok(_)) => Incoming::Other,
                        Some(Err(e)) => Incoming::Closed(e.to_string()),
                        None => Incoming::Closed("connection ended".into()),
                    };
                    if let Some(f) = finishing.as_mut() {
                        f.1 = Instant::now() + self.timeouts.idle;
                    }
                    match incoming {
                        Incoming::Result(r) => self.on_result(r).await,
                        Incoming::Other => {}
                        Incoming::DoneAck => {
                            if let Some((reply, _, _)) = finishing.take() {
                                self.end(reply, false).await;
                                return;
                            }
                            tracing::debug!(source = ?self.source, "unexpected Done! before finish; ignoring");
                        }
                        Incoming::Closed(why) => {
                            if let Some((reply, _, _)) = finishing.take() {
                                tracing::warn!(source = ?self.source, %why, "socket closed before Done!; truncating");
                                self.end(reply, true).await;
                                return;
                            }
                            self.on_socket_lost(why).await;
                        }
                    }
                }
                cmd = cmds.recv(), if finishing.is_none() => match cmd {
                    Some(StreamCmd::Audio(offset, samples)) => self.on_audio(offset, samples).await,
                    Some(StreamCmd::Finish(reply)) => {
                        if let Some(s) = self.socket.as_mut()
                            && let Err(e) = s.send(Message::text(DONE)).await
                        {
                            tracing::warn!(source = ?self.source, error = %e, "could not send Done; truncating");
                            self.end(reply, true).await;
                            return;
                        }
                        let now = Instant::now();
                        finishing = Some((reply, now + self.timeouts.idle, now + self.timeouts.hard));
                    }
                    None => {
                        // Handle dropped without finish/abort: close quietly.
                        if let Some(mut s) = self.socket.take() {
                            let _ = s.close(None).await;
                        }
                        return;
                    }
                },
            }
        }
    }

    fn current_segment(&self) -> u32 {
        // Non-JSON text frames attach to the open segment (parakeetWsResult.js).
        self.acc.current_segment()
    }

    async fn on_audio(&mut self, offset: u64, samples: Vec<i16>) {
        let ms = samples_to_ms(samples.len());
        self.queued.fetch_sub(ms, Ordering::AcqRel);
        self.last_end_ms = offset.saturating_add(ms);
        if !self.gate.should_send(offset, &samples) {
            return;
        }
        if self.pending_rebase {
            self.acc.rebase(offset);
            self.pending_rebase = false;
        }
        let frame = encode_f32_le(&samples);
        let Some(socket) = self.socket.as_mut() else {
            return;
        };
        match socket.send(Message::Binary(frame)).await {
            Ok(()) => self.acc.note_sent(offset, samples.len()),
            Err(e) => self.on_socket_lost(e.to_string()).await,
        }
    }

    async fn on_result(&mut self, r: SherpaResult) {
        let outs = self.acc.push(r);
        self.forward(outs).await;
    }

    async fn forward(&mut self, outs: Vec<AccOutput>) {
        for o in outs {
            let ev = match o {
                AccOutput::Partial(text) => EngineEvent::Partial {
                    source: self.source,
                    text,
                },
                AccOutput::Final(line) => {
                    self.emitted.store(self.acc.emitted(), Ordering::Release);
                    EngineEvent::Segment(line)
                }
            };
            self.emit(ev).await;
        }
    }

    async fn emit(&self, ev: EngineEvent) {
        // A dropped receiver is not an error: the pipeline may already be gone.
        let _ = self.events.send(ev).await;
    }

    /// Socket failure while streaming: one reconnect per stream, then dead.
    async fn on_socket_lost(&mut self, why: String) {
        if let Some(mut s) = self.socket.take() {
            let _ = s.close(None).await;
        }
        if let Some(line) = self.acc.flush_truncated() {
            self.emitted.store(self.acc.emitted(), Ordering::Release);
            self.emit(EngineEvent::Segment(line)).await;
        }
        self.emit(EngineEvent::Partial {
            source: self.source,
            text: String::new(),
        })
        .await;
        if self.reconnects >= STREAM_MAX_RECONNECTS {
            tracing::error!(source = ?self.source, %why, "stream lost again; giving up for this meeting");
            self.emit(EngineEvent::StreamError {
                source: self.source,
                error: why,
                fatal: true,
            })
            .await;
            return;
        }
        self.reconnects += 1;
        tracing::warn!(source = ?self.source, %why, "stream lost; reconnecting once");
        self.emit(EngineEvent::StreamError {
            source: self.source,
            error: why,
            fatal: false,
        })
        .await;
        match self.reconnect().await {
            Ok(socket) => {
                tracing::info!(source = ?self.source, next_seq = self.acc.next_seq(), "stream reconnected");
                self.socket = Some(socket);
                self.gate.reset();
                self.acc.rebase(self.last_end_ms);
                self.pending_rebase = true;
            }
            Err(e) => {
                tracing::error!(source = ?self.source, error = %e, "reconnect failed; stream is dead");
                if self.server.is_unavailable() {
                    self.emit(EngineEvent::Unavailable {
                        reason: e.to_string(),
                    })
                    .await;
                }
                self.emit(EngineEvent::StreamError {
                    source: self.source,
                    error: e.to_string(),
                    fatal: true,
                })
                .await;
            }
        }
    }

    async fn reconnect(&self) -> Result<WsStream> {
        self.server
            .with_recovery(|url| async move { ws::connect(&url).await })
            .await
    }

    fn outcome(&self, truncated: bool) -> FinishOutcome {
        FinishOutcome {
            truncated,
            segments_emitted: self.acc.emitted(),
        }
    }

    /// Flush, `Drained`, reply, close.
    async fn end(&mut self, reply: oneshot::Sender<FinishOutcome>, truncated: bool) {
        if let Some(line) = self.acc.flush(truncated) {
            self.emit(EngineEvent::Segment(line)).await;
        }
        self.emitted.store(self.acc.emitted(), Ordering::Release);
        self.emit(EngineEvent::Drained {
            source: self.source,
            truncated,
        })
        .await;
        tracing::info!(source = ?self.source, truncated, segments = self.acc.emitted(), "online stream finished");
        let _ = reply.send(self.outcome(truncated));
        if let Some(mut s) = self.socket.take() {
            let _ = s.close(None).await;
        }
    }
}

/// Sleeps until `at`, or forever when `None`.
pub(crate) async fn sleep_until_opt(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn push_backpressure_and_closed_channel() {
        let (tx, mut rx) = mpsc::channel(STREAM_CMD_CAPACITY);
        let queued = AtomicU64::new(0);
        let mut snap = 0;
        let chunk = vec![0i16; 1_600]; // 100 ms
        for i in 0..=100 {
            push_cmd(&tx, &queued, &mut snap, Source::Mic, i * 100, &chunk).expect("under 10 s");
        }
        assert_eq!(queued.load(Ordering::Acquire), 10_100);
        let e =
            push_cmd(&tx, &queued, &mut snap, Source::Mic, 0, &chunk).expect_err("backpressure");
        assert!(matches!(e, Error::Backpressure { queued_ms: 10_100 }));
        assert!(push_cmd(&tx, &queued, &mut snap, Source::Mic, 0, &[]).is_ok());
        while rx.try_recv().is_ok() {}
        drop(rx);
        queued.store(0, Ordering::Release);
        let e = push_cmd(&tx, &queued, &mut snap, Source::Mic, 0, &chunk).expect_err("closed");
        assert!(matches!(e, Error::WebSocket(_)));
        assert_eq!(queued.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn finish_on_dead_task_is_truncated() {
        let (tx, rx) = mpsc::channel(4);
        drop(rx);
        let o = finish_cmd(
            tx,
            Arc::new(AtomicU32::new(3)),
            CancellationToken::new(),
            FinishTimeouts::default(),
            Source::System,
        )
        .await;
        assert_eq!(
            o,
            FinishOutcome {
                truncated: true,
                segments_emitted: 3
            }
        );
    }
}
