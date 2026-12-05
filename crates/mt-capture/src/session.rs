//! `CaptureSession`: wires tap + mic + frames + observer for one meeting (BACKEND-SPEC 1.2.11).
//!
//! One pump task per stream turns client output into [`CaptureEvent`]s on a bounded channel:
//! - **system** (`AudioTapClient`): `Pcm`, `StreamUp/Down(System)`, Problem `audio_tap` (or `screen_revoked` when the
//!   tap reports `permission_denied`) when the watchdog gives up (3.6);
//! - **mic** (`MicSource`): `Pcm`, `StreamUp/Down(Mic)`, Problem `mic_revoked` on `PermissionDenied`;
//! - **snapshots** (`ScreenFramesClient`): `FrameKept`, `StreamUp/Down(Snapshots)`, Problem `screen_revoked` on
//!   `permission_denied`, Problem `frames_sidecar` on `GaveUp` while the meeting runs;
//! - **observer** and **mic listener** (app-lifetime, shared): initial snapshot, then forwarded events; the
//!   observer's `windows.sharing` drives the frames helper's `presenting` mode.
//!
//! With echo cancellation on (`CaptureConfig::echo_cancellation`, docs/ECHO-CANCELLATION.md) the mic pump does not
//! emit `Pcm` itself: mic chunks and a copy of the system chunks go to the **echo stage** task, which removes the
//! speakers' audio from the microphone and emits the cleaned chunk, about 150 ms later, with its original offset.
//! Levels, activity and stats see the cleaned microphone.
//!
//! A 1 s ticker drives the tap watchdog and the [`ActivityMonitor`] (`Activity` on change). PCM offsets are on the
//! meeting clock (`t0`): `max(t0.elapsed() - chunk duration, end of the previous chunk)`, so a source stays contiguous
//! under delivery jitter and jumps forward over real gaps (tap restarts).
//!
//! The session does not write wav files: the controller owns the writers and consumes `CaptureEvent::Pcm`
//! (Revision R2: `CaptureStats.*_wav_bytes` count the PCM bytes delivered per source, which is what the writers wrote;
//! `CaptureConfig::keep_mic_wav` is therefore not used here).

use std::sync::Arc;
use std::time::{Duration, Instant};

use camino::Utf8PathBuf;
use chrono::{DateTime, Utc};
use mt_core::ids::MeetingId;
use mt_core::ipc::{ProblemCode, Source};
use mt_core::paths::{SIDECAR_SCREEN_KEYFRAMES, SidecarPaths};
use mt_core::store::meeting_json::StreamsSeen;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::Result;
use crate::activity::{Activity, ActivityMonitor};
use crate::audio_tap::{AudioTapClient, AudioTapOutput};
use crate::constants::{
    CAPTURE_EVENT_CHANNEL_CAPACITY, ECHO_ROUTE_POLL_MS, ECHO_STAGE_CHANNEL_CAPACITY,
    ECHO_STAGE_TICK_MS, MIC_CHANNEL_CAPACITY, TAP_SAMPLE_RATE,
};
use crate::echo::{EchoCancellation, EchoCanceller};
use crate::levels::LevelsMeter;
use crate::mic::{MicError, MicHandle, MicSource, default_mic};
use crate::mic_listener::{ExternalMicState, MicListenerShared};
use crate::observer::{ObservedWindows, ObserverEvent, ObserverShared};
use crate::output_route::{self, OutputRoute};
use crate::permissions::TapInUse;
use crate::screen_frames::{FramesEvent, PresentingMode, ScreenFramesClient, ScreenFramesProtocol};
use crate::supervisor::SupervisorEvent;

/// Everything one meeting's capture needs.
pub struct CaptureConfig {
    /// `meetings/<id>`.
    pub meeting_dir: Utf8PathBuf,
    /// The meeting.
    pub meeting_id: MeetingId,
    /// Wall-clock start (frames are stamped from it by the helper).
    pub started_at: DateTime<Utc>,
    /// Monotonic start; PCM offsets are relative to it.
    pub t0: Instant,
    /// Where the sidecars live.
    pub sidecars: SidecarPaths,
    /// Keyframes helper argv; `None` disables snapshots.
    pub snapshots: Option<ScreenFramesProtocol>,
    /// read_speaker_names && accessibility granted
    pub names: bool,
    /// Microphone; `None` disables the mic stream.
    pub mic: Option<Box<dyn MicSource>>,
    /// screen permission granted
    pub system_audio: bool,
    /// Not used by the session (the controller owns the wav writers).
    pub keep_mic_wav: bool,
    /// Our bundle id (excluded from screen capture).
    pub own_bundle_id: String,
    /// Remove the speakers' audio from the microphone stream before it is emitted.
    pub echo_cancellation: EchoCancellation,
}

/// What the session reports to the recording controller.
#[derive(Debug)]
// Shape fixed by BACKEND-SPEC 2.3 / 1.2.11; events are short-lived, boxing would change the agreed API.
#[allow(clippy::large_enum_variant)]
pub enum CaptureEvent {
    /// Consumed by mt-transcribe (via the Tauri crate), the wav writers and LevelsMeter.
    Pcm {
        /// Which stream.
        source: Source,
        /// Meeting offset of the first sample.
        offset_ms: u64,
        /// 16 kHz mono.
        samples: Vec<i16>,
    },
    /// Tauri crate converts via `mt_core::store::frames`.
    FrameKept {
        /// The helper's `frame` event.
        entry_raw: FramesEvent,
    },
    /// A stream delivers (again).
    StreamUp(StreamKind),
    /// A stream stopped delivering.
    StreamDown {
        /// Which stream.
        kind: StreamKind,
        /// Machine-readable reason.
        reason: String,
        /// true: off for the rest of the meeting (until `resume_stream`).
        permanent: bool,
    },
    /// roster / active speaker / windows forwarded
    Observer(ObserverEvent),
    /// From ActivityMonitor at 1 Hz on change.
    Activity(Activity),
    /// Mic ownership changed (and once at start).
    ExternalMic(ExternalMicState),
    /// A mid-recording fault (BACKEND-SPEC 3.6).
    Problem(ProblemCode),
    /// A fault went away (stream resumed).
    ProblemCleared(ProblemCode),
}

/// The four capture streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    /// Microphone.
    Mic,
    /// System audio (tap).
    System,
    /// Screen keyframes.
    Snapshots,
    /// AX speaker names.
    Names,
}

/// Totals returned by [`CaptureSession::stop`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureStats {
    /// Which streams delivered at least once.
    pub streams_seen: StreamsSeen,
    /// PCM bytes delivered for the system source.
    pub system_wav_bytes: u64,
    /// PCM bytes delivered for the mic source.
    pub mic_wav_bytes: u64,
    /// Frames kept.
    pub frames: u32,
}

/// State shared by the pumps.
struct Shared {
    t0: Instant,
    events: mpsc::Sender<CaptureEvent>,
    levels: Arc<parking_lot::Mutex<LevelsMeter>>,
    activity: parking_lot::Mutex<ActivityMonitor>,
    stats: parking_lot::Mutex<CaptureStats>,
    names: bool,
    /// Pumps stop forwarding (and stop raising problems) once the session is stopping.
    stopping: CancellationToken,
}

impl Shared {
    /// Sends unless the consumer is gone; never fails the pump.
    async fn emit(&self, ev: CaptureEvent) {
        if self.events.send(ev).await.is_err() {
            tracing::trace!("capture event dropped: receiver gone");
        }
    }

    fn mark_seen(&self, kind: StreamKind) {
        let mut s = self.stats.lock();
        match kind {
            StreamKind::Mic => s.streams_seen.mic = true,
            StreamKind::System => s.streams_seen.system = true,
            StreamKind::Snapshots => s.streams_seen.snapshots = true,
            StreamKind::Names => s.streams_seen.names = true,
        }
    }

    /// One chunk from a source: stamped on the meeting clock, then delivered, for the microphone by way of the
    /// echo stage when there is one.
    async fn pcm(
        &self,
        source: Source,
        clock: &mut SourceClock,
        samples: Vec<i16>,
        echo: Option<&mpsc::Sender<EchoInput>>,
    ) {
        if samples.is_empty() {
            return;
        }
        let start = clock.start(self.t0.elapsed(), samples.len());
        let Some(echo) = echo else {
            return self.deliver(source, start, samples).await;
        };
        match source {
            Source::System => {
                // The reference is best effort: a stalled stage must never hold up the system stream.
                let reference = EchoInput::Reference {
                    start,
                    samples: samples.clone(),
                };
                if echo.try_send(reference).is_err() {
                    tracing::debug!("echo stage busy: reference chunk skipped");
                }
                self.deliver(source, start, samples).await;
            }
            Source::Mic => {
                if let Err(mpsc::error::SendError(input)) =
                    echo.send(EchoInput::Mic { start, samples }).await
                    && let EchoInput::Mic { start, samples } = input
                {
                    self.deliver(source, start, samples).await;
                }
            }
        }
    }

    /// Meters, activity, stats and the `Pcm` event for one chunk starting at meeting-clock sample `start`.
    async fn deliver(&self, source: Source, start: u64, samples: Vec<i16>) {
        let offset_ms = start * 1000 / u64::from(TAP_SAMPLE_RATE);
        self.levels.lock().push(source, &samples);
        self.activity.lock().record_chunk(source, &samples);
        {
            let mut s = self.stats.lock();
            let bytes = 2 * samples.len() as u64;
            match source {
                Source::Mic => s.mic_wav_bytes += bytes,
                Source::System => s.system_wav_bytes += bytes,
            }
        }
        self.emit(CaptureEvent::Pcm {
            source,
            offset_ms,
            samples,
        })
        .await;
    }
}

/// Per-source meeting clock (see the module docs).
#[derive(Debug, Default)]
struct SourceClock {
    /// End of the previous chunk, in samples since t0.
    next_sample: u64,
}

impl SourceClock {
    /// Position of the chunk's first sample, in samples since t0.
    fn start(&mut self, elapsed: Duration, len: usize) -> u64 {
        let rate = u64::from(TAP_SAMPLE_RATE);
        let wall_end = (elapsed.as_micros() as u64).saturating_mul(rate) / 1_000_000;
        let start = wall_end.saturating_sub(len as u64).max(self.next_sample);
        self.next_sample = start + len as u64;
        start
    }
}

/// What the pumps hand to the echo stage.
enum EchoInput {
    /// System audio: what the speakers play.
    Reference { start: u64, samples: Vec<i16> },
    /// A microphone chunk to clean and emit.
    Mic { start: u64, samples: Vec<i16> },
}

/// A per-meeting capture session.
pub struct CaptureSession {
    levels: Arc<parking_lot::Mutex<LevelsMeter>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    shared: Arc<Shared>,
    sidecars: SidecarPaths,
    snapshots: Option<ScreenFramesProtocol>,
    tap: Arc<parking_lot::Mutex<Option<AudioTapClient>>>,
    tap_in_use: Option<TapInUse>,
    frames: Arc<tokio::sync::Mutex<Option<ScreenFramesClient>>>,
    mic: Option<MicHandle>,
    /// Input of the echo stage; `None` when cancellation is off. Dropped on stop so the stage drains and ends
    /// once the pumps are done.
    echo: Option<mpsc::Sender<EchoInput>>,
    /// Ends the ticker and the observer / mic-listener forwarders.
    background: CancellationToken,
    meeting_id: MeetingId,
}

impl CaptureSession {
    /// Starts every configured stream. Individual stream failures are reported as `StreamDown` + `Problem` events,
    /// never as an error; `Err` only when the frames directory cannot be created.
    pub async fn start(
        cfg: CaptureConfig,
        shared_mic_listener: Option<Arc<MicListenerShared>>,
        shared_observer: Option<ObserverShared>,
    ) -> Result<(Self, mpsc::Receiver<CaptureEvent>)> {
        let (tx, rx) = mpsc::channel(CAPTURE_EVENT_CHANNEL_CAPACITY);
        let levels = Arc::new(parking_lot::Mutex::new(LevelsMeter::new()));
        let shared = Arc::new(Shared {
            t0: cfg.t0,
            events: tx,
            levels: levels.clone(),
            activity: parking_lot::Mutex::new(ActivityMonitor::new()),
            stats: parking_lot::Mutex::new(CaptureStats::default()),
            names: cfg.names,
            stopping: CancellationToken::new(),
        });
        tracing::info!(
            meeting_id = %cfg.meeting_id,
            dir = %cfg.meeting_dir,
            system_audio = cfg.system_audio,
            mic = cfg.mic.is_some(),
            snapshots = cfg.snapshots.is_some(),
            names = cfg.names,
            started_at = %cfg.started_at,
            "capture session starting"
        );
        let mut session = Self {
            levels,
            tasks: Vec::new(),
            shared,
            sidecars: cfg.sidecars,
            snapshots: cfg.snapshots,
            tap: Arc::new(parking_lot::Mutex::new(None)),
            tap_in_use: None,
            frames: Arc::new(tokio::sync::Mutex::new(None)),
            mic: None,
            echo: None,
            background: CancellationToken::new(),
            meeting_id: cfg.meeting_id,
        };

        // Without a microphone there is nothing to clean. System audio may still come up later (permission
        // re-grant), so the stage does not depend on it: until then it passes the microphone straight through.
        if cfg.mic.is_some() && cfg.echo_cancellation != EchoCancellation::Off {
            session.spawn_echo_stage(cfg.echo_cancellation);
        }

        if cfg.system_audio {
            session.start_tap().await;
        }
        if let Some(mic) = cfg.mic {
            session.start_mic(mic).await;
        }
        if session.snapshots.is_some() {
            session.start_frames().await?;
        }
        if let Some(listener) = shared_mic_listener {
            session.spawn_mic_listener_forwarder(listener);
        }
        if let Some(observer) = shared_observer {
            session.spawn_observer_forwarder(observer);
        }
        session.spawn_ticker();
        Ok((session, rx))
    }

    /// The 20 Hz levels meter (sampled by the caller).
    pub fn levels(&self) -> Arc<parking_lot::Mutex<LevelsMeter>> {
        self.levels.clone()
    }

    /// Writes the presenting mode to the frames helper.
    pub async fn set_presenting(&self, mode: PresentingMode) -> Result<()> {
        self.presenting_command(mode).await
    }

    /// Like [`CaptureSession::set_presenting`], but the returned future owns what it needs (`Send + 'static`), so a
    /// caller holding the session behind `&mut`/a trait object can spawn or box it without the session being `Sync`.
    pub fn presenting_command(
        &self,
        mode: PresentingMode,
    ) -> impl std::future::Future<Output = Result<()>> + Send + 'static {
        let frames = self.frames.clone();
        async move {
            match frames.lock().await.as_ref() {
                Some(f) => f.set_presenting(mode).await,
                None => Err(crate::Error::NotRunning {
                    name: SIDECAR_SCREEN_KEYFRAMES,
                }),
            }
        }
    }

    /// Stops the keyframes helper on purpose (low disk, BACKEND-SPEC 3.6) without raising a problem. Audio keeps
    /// running; [`CaptureSession::resume_stream`]`(Snapshots)` starts the helper again. A no-op when snapshots are
    /// off or already paused.
    pub async fn pause_snapshots(&mut self) -> Result<()> {
        let old = self.frames.lock().await.take();
        match old {
            Some(client) => {
                tracing::info!(meeting_id = %self.meeting_id, "snapshots paused");
                client.stop().await
            }
            None => Ok(()),
        }
    }

    /// Whether the keyframes helper is currently running (false while paused or when snapshots are off).
    pub async fn snapshots_running(&self) -> bool {
        self.frames.lock().await.is_some()
    }

    /// After a permission re-grant: respawn tap / frames without touching the meeting.
    ///
    /// `Mic` starts [`default_mic`] when no mic is running (the original source was consumed); `Names` is a no-op
    /// because the observer is app-lifetime.
    pub async fn resume_stream(&mut self, kind: StreamKind) -> Result<()> {
        tracing::info!(meeting_id = %self.meeting_id, ?kind, "resume stream");
        match kind {
            StreamKind::System => {
                let old = self.tap.lock().take();
                if let Some(old) = old {
                    old.stop().await?;
                }
                self.start_tap().await;
                Ok(())
            }
            StreamKind::Snapshots => {
                let old = self.frames.lock().await.take();
                if let Some(old) = old {
                    old.stop().await?;
                }
                self.start_frames().await
            }
            StreamKind::Mic => {
                if let Some(old) = self.mic.take() {
                    old.stop();
                }
                self.start_mic(default_mic()).await;
                Ok(())
            }
            StreamKind::Names => Ok(()),
        }
    }

    /// Stops tap, mic, frames; observer/mic-listener are app-lifetime and shared.
    pub async fn stop(mut self) -> Result<CaptureStats> {
        let started = Instant::now();
        self.shared.stopping.cancel();
        self.background.cancel();
        self.echo = None;
        if let Some(mic) = self.mic.take() {
            mic.stop();
        }
        let tap = self.tap.lock().take();
        let frames = self.frames.lock().await.take();
        let tap_stop = async {
            match tap {
                Some(t) => t.stop().await,
                None => Ok(()),
            }
        };
        let frames_stop = async {
            match frames {
                Some(f) => f.stop().await,
                None => Ok(()),
            }
        };
        let (tap_res, frames_res) = tokio::join!(tap_stop, frames_stop);
        if let Err(e) = &tap_res {
            tracing::warn!(error = %e, "tap stop");
        }
        if let Err(e) = &frames_res {
            tracing::warn!(error = %e, "frames stop");
        }
        self.tap_in_use = None;
        // Pumps end when their sources close; anything still running after the drain window is aborted.
        let drain = tokio::time::sleep(Duration::from_secs(2));
        tokio::pin!(drain);
        for task in &mut self.tasks {
            tokio::select! {
                _ = &mut drain => break,
                _ = &mut *task => {}
            }
        }
        for task in &self.tasks {
            task.abort();
        }
        let stats = self.shared.stats.lock().clone();
        tracing::info!(
            meeting_id = %self.meeting_id,
            elapsed_ms = started.elapsed().as_millis() as u64,
            ?stats,
            "capture session stopped"
        );
        Ok(stats)
    }

    // -----------------------------------------------------------------------------------------------------------
    // streams
    // -----------------------------------------------------------------------------------------------------------

    async fn start_tap(&mut self) {
        if self.tap_in_use.is_none() {
            self.tap_in_use = Some(TapInUse::acquire().await);
        }
        let (client, rx) = AudioTapClient::start(self.sidecars.clone());
        *self.tap.lock() = Some(client);
        let shared = self.shared.clone();
        self.tasks
            .push(tokio::spawn(tap_pump(shared, rx, self.echo.clone())));
    }

    fn spawn_echo_stage(&mut self, mode: EchoCancellation) {
        let (tx, rx) = mpsc::channel(ECHO_STAGE_CHANNEL_CAPACITY);
        self.echo = Some(tx);
        let shared = self.shared.clone();
        self.tasks.push(tokio::spawn(echo_stage(
            shared,
            rx,
            mode,
            output_route::current,
        )));
    }

    async fn start_mic(&mut self, mic: Box<dyn MicSource>) {
        let (tx, rx) = mpsc::channel(MIC_CHANNEL_CAPACITY);
        let (etx, erx) = mpsc::channel(16);
        match mic.start(tx, etx) {
            Ok(handle) => {
                self.mic = Some(handle);
                let shared = self.shared.clone();
                self.tasks
                    .push(tokio::spawn(mic_pump(shared, rx, erx, self.echo.clone())));
            }
            Err(e) => {
                tracing::warn!(error = %e, "mic failed to start");
                let (reason, problem) = match &e {
                    crate::Error::Mic(MicError::PermissionDenied) => {
                        ("permission_denied", Some(ProblemCode::MicRevoked))
                    }
                    _ => ("start_failed", None),
                };
                self.shared
                    .emit(CaptureEvent::StreamDown {
                        kind: StreamKind::Mic,
                        reason: reason.into(),
                        permanent: true,
                    })
                    .await;
                if let Some(p) = problem {
                    self.shared.emit(CaptureEvent::Problem(p)).await;
                }
            }
        }
    }

    async fn start_frames(&mut self) -> Result<()> {
        let Some(proto) = self.snapshots.clone() else {
            return Ok(());
        };
        tokio::fs::create_dir_all(proto.output_dir.as_std_path()).await?;
        let (client, rx) = ScreenFramesClient::start(self.sidecars.clone(), proto);
        *self.frames.lock().await = Some(client);
        let shared = self.shared.clone();
        self.tasks.push(tokio::spawn(frames_pump(shared, rx)));
        Ok(())
    }

    fn spawn_mic_listener_forwarder(&mut self, listener: Arc<MicListenerShared>) {
        let shared = self.shared.clone();
        let cancel = self.background.clone();
        let mut rx = listener.subscribe();
        self.tasks.push(tokio::spawn(async move {
            shared
                .emit(CaptureEvent::ExternalMic(listener.current()))
                .await;
            loop {
                let next = tokio::select! {
                    _ = cancel.cancelled() => break,
                    r = rx.recv() => r,
                };
                match next {
                    Ok(state) => shared.emit(CaptureEvent::ExternalMic(state)).await,
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(skipped = n, "mic listener events lagged; resyncing");
                        shared
                            .emit(CaptureEvent::ExternalMic(listener.current()))
                            .await;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
    }

    fn spawn_observer_forwarder(&mut self, observer: ObserverShared) {
        let shared = self.shared.clone();
        let cancel = self.background.clone();
        let frames = self.frames.clone();
        let mut rx = observer.subscribe();
        self.tasks.push(tokio::spawn(async move {
            let mut fwd = ObserverForwarder {
                shared,
                frames,
                presenting: None,
                names_up: false,
                adapter_problem: false,
            };
            // Initial snapshot so a session started mid-call knows the title, roster and AX state.
            let snap = observer.latest();
            if let Some(hello) = snap.hello.clone() {
                fwd.forward(hello).await;
            }
            if let Some(available) = snap.ax_available {
                fwd.forward(ObserverEvent::AxStatus {
                    available,
                    reason: None,
                    web_area_pid: None,
                })
                .await;
            }
            if let Some(w) = snap.windows.clone() {
                fwd.forward(ObserverEvent::Windows(w)).await;
            }
            if !snap.roster.is_empty() {
                let count = snap.roster.len() as u32;
                fwd.forward(ObserverEvent::Roster {
                    source: "snapshot".into(),
                    participants: snap.roster.clone(),
                    count,
                    truncated: false,
                })
                .await;
            }
            loop {
                let next = tokio::select! {
                    _ = cancel.cancelled() => break,
                    r = rx.recv() => r,
                };
                match next {
                    Ok(ev) => fwd.forward(ev).await,
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(skipped = n, "observer events lagged; resyncing windows");
                        if let Some(w) = observer.latest().windows {
                            fwd.forward(ObserverEvent::Windows(w)).await;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
    }

    fn spawn_ticker(&mut self) {
        let shared = self.shared.clone();
        let cancel = self.background.clone();
        let tap = self.tap.clone();
        self.tasks.push(tokio::spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_secs(1));
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = iv.tick() => {}
                }
                let now = Instant::now();
                if let Some(t) = tap.lock().as_mut() {
                    t.tick(now);
                }
                let change = shared.activity.lock().tick(now);
                if let Some(a) = change {
                    shared.emit(CaptureEvent::Activity(a)).await;
                }
            }
        }));
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        // Dropping without stop(): children die through kill_on_drop when the clients drop; end our tasks too.
        self.background.cancel();
        self.shared.stopping.cancel();
        for t in &self.tasks {
            t.abort();
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// pumps
// ---------------------------------------------------------------------------------------------------------------

/// Keyframes error codes that mean "no snapshot was taken" (as opposed to a permission problem, which has its own
/// banner, or `start_failed`/`unsupported_os`, which end the helper and are reported when the supervisor gives up).
fn frames_error_is_capture_failure(code: &str) -> bool {
    matches!(code, "capture_failed" | "write_failed")
}

fn tap_problem(reason: &str) -> ProblemCode {
    if reason == "permission_denied" {
        ProblemCode::ScreenRevoked
    } else {
        ProblemCode::AudioTap
    }
}

/// Owns the [`EchoCanceller`]: takes system audio as reference, cleans microphone chunks and delivers them.
/// Ends, after releasing what it still holds, when every sender is gone (the pumps ended and the session stopped).
async fn echo_stage(
    shared: Arc<Shared>,
    mut rx: mpsc::Receiver<EchoInput>,
    mode: EchoCancellation,
    probe: fn() -> OutputRoute,
) {
    let mut route = probe();
    let mut aec = EchoCanceller::new(mode.enabled_for(route));
    tracing::info!(?mode, ?route, enabled = aec.enabled(), "echo cancellation");
    let mut tick = tokio::time::interval(Duration::from_millis(ECHO_STAGE_TICK_MS));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut route_checked = Instant::now();
    let mut ready = Vec::new();
    loop {
        let input = tokio::select! {
            input = rx.recv() => match input {
                Some(input) => Some(input),
                None => break,
            },
            // Releases chunks whose reference never came, and follows the output device.
            _ = tick.tick() => None,
        };
        let now_ms = shared.t0.elapsed().as_millis() as u64;
        match input {
            Some(EchoInput::Reference { start, samples }) => {
                aec.push_reference(now_ms, start, &samples);
            }
            Some(EchoInput::Mic { start, samples }) => aec.push_mic(now_ms, start, samples),
            None => {
                if mode == EchoCancellation::Auto
                    && route_checked.elapsed() >= Duration::from_millis(ECHO_ROUTE_POLL_MS)
                {
                    route_checked = Instant::now();
                    let now = probe();
                    if now != route {
                        route = now;
                        aec.set_enabled(mode.enabled_for(route));
                        tracing::info!(?route, enabled = aec.enabled(), "output device changed");
                    }
                }
            }
        }
        aec.drain(now_ms, &mut ready);
        for chunk in ready.drain(..) {
            shared
                .deliver(Source::Mic, chunk.start, chunk.samples)
                .await;
        }
    }
    aec.flush(&mut ready);
    for chunk in ready.drain(..) {
        shared
            .deliver(Source::Mic, chunk.start, chunk.samples)
            .await;
    }
    tracing::info!(stats = ?aec.stats(), "echo stage ended");
}

async fn tap_pump(
    shared: Arc<Shared>,
    mut rx: mpsc::Receiver<AudioTapOutput>,
    echo: Option<mpsc::Sender<EchoInput>>,
) {
    let mut clock = SourceClock::default();
    let mut permanent_down = false;
    while let Some(out) = rx.recv().await {
        match out {
            AudioTapOutput::Pcm(samples) => {
                shared
                    .pcm(Source::System, &mut clock, samples, echo.as_ref())
                    .await
            }
            AudioTapOutput::Started | AudioTapOutput::Recovered => {
                shared.mark_seen(StreamKind::System);
                shared
                    .emit(CaptureEvent::StreamUp(StreamKind::System))
                    .await;
            }
            AudioTapOutput::Interrupted { reason, recovering } => {
                if permanent_down {
                    continue;
                }
                permanent_down = !recovering;
                shared
                    .emit(CaptureEvent::StreamDown {
                        kind: StreamKind::System,
                        reason: reason.clone(),
                        permanent: !recovering,
                    })
                    .await;
                if !recovering && !shared.stopping.is_cancelled() {
                    shared
                        .emit(CaptureEvent::Problem(tap_problem(&reason)))
                        .await;
                }
            }
            AudioTapOutput::Fatal(reason) => {
                if permanent_down {
                    continue;
                }
                permanent_down = true;
                shared
                    .emit(CaptureEvent::StreamDown {
                        kind: StreamKind::System,
                        reason: reason.clone(),
                        permanent: true,
                    })
                    .await;
                if !shared.stopping.is_cancelled() {
                    shared
                        .emit(CaptureEvent::Problem(tap_problem(&reason)))
                        .await;
                }
            }
        }
    }
    tracing::debug!("tap pump ended");
}

async fn mic_pump(
    shared: Arc<Shared>,
    mut rx: mpsc::Receiver<Vec<i16>>,
    mut errs: mpsc::Receiver<MicError>,
    echo: Option<mpsc::Sender<EchoInput>>,
) {
    let mut clock = SourceClock::default();
    let mut up = false;
    let mut errs_open = true;
    loop {
        tokio::select! {
            chunk = rx.recv() => {
                let Some(samples) = chunk else { break };
                if !up {
                    up = true;
                    shared.mark_seen(StreamKind::Mic);
                    shared.emit(CaptureEvent::StreamUp(StreamKind::Mic)).await;
                }
                shared.pcm(Source::Mic, &mut clock, samples, echo.as_ref()).await;
            }
            err = errs.recv(), if errs_open => {
                let Some(err) = err else {
                    errs_open = false;
                    continue;
                };
                tracing::warn!(error = ?err, "mic error");
                let (reason, permanent) = match &err {
                    MicError::PermissionDenied => ("permission_denied".to_owned(), true),
                    MicError::DeviceGone => ("device_gone".to_owned(), false),
                    MicError::Invalidated => ("invalidated".to_owned(), false),
                    MicError::Other(m) => (m.clone(), false),
                };
                up = false;
                shared.emit(CaptureEvent::StreamDown { kind: StreamKind::Mic, reason, permanent }).await;
                if permanent && !shared.stopping.is_cancelled() {
                    shared.emit(CaptureEvent::Problem(ProblemCode::MicRevoked)).await;
                }
            }
        }
    }
    tracing::debug!("mic pump ended");
}

async fn frames_pump(shared: Arc<Shared>, mut rx: mpsc::Receiver<SupervisorEvent<FramesEvent>>) {
    let mut revoked = false;
    let mut gave_up = false;
    // `frames_sidecar` raised because captures fail while the helper itself is alive.
    let mut capture_failing = false;
    while let Some(ev) = rx.recv().await {
        match ev {
            SupervisorEvent::Ready { .. } => {
                shared.mark_seen(StreamKind::Snapshots);
                shared
                    .emit(CaptureEvent::StreamUp(StreamKind::Snapshots))
                    .await;
                if revoked {
                    revoked = false;
                    shared
                        .emit(CaptureEvent::ProblemCleared(ProblemCode::ScreenRevoked))
                        .await;
                }
            }
            SupervisorEvent::Event(frame @ FramesEvent::Frame { .. }) => {
                shared.stats.lock().frames += 1;
                if capture_failing {
                    capture_failing = false;
                    shared
                        .emit(CaptureEvent::ProblemCleared(ProblemCode::FramesSidecar))
                        .await;
                }
                shared
                    .emit(CaptureEvent::FrameKept { entry_raw: frame })
                    .await;
            }
            SupervisorEvent::Event(FramesEvent::Error { code, message }) => {
                tracing::warn!(code, message = ?message, "keyframes error");
                if code == "permission_denied" && !revoked {
                    revoked = true;
                    shared
                        .emit(CaptureEvent::StreamDown {
                            kind: StreamKind::Snapshots,
                            reason: code,
                            permanent: true,
                        })
                        .await;
                    if !shared.stopping.is_cancelled() {
                        shared
                            .emit(CaptureEvent::Problem(ProblemCode::ScreenRevoked))
                            .await;
                    }
                } else if frames_error_is_capture_failure(&code)
                    && !capture_failing
                    && !revoked
                    && !shared.stopping.is_cancelled()
                {
                    // The helper reports a failing capture once and keeps trying; until a frame arrives the
                    // meeting is getting no snapshots, which used to be visible only in the log.
                    capture_failing = true;
                    shared
                        .emit(CaptureEvent::Problem(ProblemCode::FramesSidecar))
                        .await;
                }
            }
            SupervisorEvent::GaveUp { reason } => {
                if gave_up {
                    continue;
                }
                gave_up = true;
                shared
                    .emit(CaptureEvent::StreamDown {
                        kind: StreamKind::Snapshots,
                        reason,
                        permanent: true,
                    })
                    .await;
                // "only if the meeting is still running" (1.2.5).
                if !shared.stopping.is_cancelled() && !revoked {
                    shared
                        .emit(CaptureEvent::Problem(ProblemCode::FramesSidecar))
                        .await;
                }
            }
            SupervisorEvent::Restarting {
                attempt,
                reason,
                delay,
            } => {
                tracing::info!(attempt, ?reason, ?delay, "keyframes restarting");
            }
            _ => {}
        }
    }
    tracing::debug!("frames pump ended");
}

/// Observer → session events, presenting policy and the names stream.
struct ObserverForwarder {
    shared: Arc<Shared>,
    frames: Arc<tokio::sync::Mutex<Option<ScreenFramesClient>>>,
    presenting: Option<PresentingMode>,
    names_up: bool,
    /// `ax_adapter` is raised.
    adapter_problem: bool,
}

/// Reasons the helper gives for "Accessibility is granted, but no names came out of Teams' window".
/// `ax_not_trusted` / `disabled` are the user's choice and have their own UI (the Accessibility nudge).
fn names_reason_is_adapter_failure(reason: &str) -> bool {
    matches!(reason, "empty_tree" | "no_webarea" | "timeout")
}

impl ObserverForwarder {
    /// `sharing == local` or toolbar → On; `none` → Off; `unknown` leaves the mode alone.
    fn presenting_for(w: &ObservedWindows) -> Option<PresentingMode> {
        if w.is_presenting() {
            Some(PresentingMode::On)
        } else if w.sharing == "none" {
            Some(PresentingMode::Off)
        } else {
            None
        }
    }

    async fn names(&mut self, up: bool, reason: &str) {
        if !self.shared.names {
            return;
        }
        // Teams' tree is readable but nothing in it looked like a participant (or it could not be read at all):
        // without this the meeting silently ends up with "Speaker 1, 2, ..." and nobody knows why.
        // Raised by a failing walk, cleared only when names actually arrive.
        let adapter_failed = if up {
            false
        } else {
            self.adapter_problem || names_reason_is_adapter_failure(reason)
        };
        if adapter_failed != self.adapter_problem && !self.shared.stopping.is_cancelled() {
            self.adapter_problem = adapter_failed;
            let ev = if adapter_failed {
                CaptureEvent::Problem(ProblemCode::AxAdapter)
            } else {
                CaptureEvent::ProblemCleared(ProblemCode::AxAdapter)
            };
            self.shared.emit(ev).await;
        }
        if up == self.names_up {
            return;
        }
        self.names_up = up;
        if up {
            self.shared.mark_seen(StreamKind::Names);
            self.shared
                .emit(CaptureEvent::StreamUp(StreamKind::Names))
                .await;
        } else {
            self.shared
                .emit(CaptureEvent::StreamDown {
                    kind: StreamKind::Names,
                    reason: reason.to_owned(),
                    permanent: false,
                })
                .await;
        }
    }

    async fn forward(&mut self, ev: ObserverEvent) {
        match &ev {
            ObserverEvent::Windows(w) => {
                if let Some(mode) = Self::presenting_for(w)
                    && self.presenting != Some(mode)
                    && let Some(f) = self.frames.lock().await.as_ref()
                {
                    match f.set_presenting(mode).await {
                        Ok(()) => self.presenting = Some(mode),
                        Err(e) => tracing::debug!(error = %e, ?mode, "presenting not applied"),
                    }
                }
            }
            ObserverEvent::Hello { ax_trusted, .. } => {
                let up = *ax_trusted;
                self.names(up, "ax_not_trusted").await;
            }
            ObserverEvent::AxStatus {
                available, reason, ..
            } => {
                let reason = reason.clone().unwrap_or_else(|| "unavailable".into());
                self.names(*available, &reason).await;
            }
            ObserverEvent::Roster { participants, .. } if !participants.is_empty() => {
                self.names(true, "").await;
            }
            ObserverEvent::Error { code, .. }
                if code == crate::observer::AX_NOT_TRUSTED
                    || code == crate::observer::OBSERVER_UNAVAILABLE =>
            {
                let code = code.clone();
                self.names(false, &code).await;
            }
            _ => {}
        }
        let forward = match &ev {
            ObserverEvent::Roster { .. } | ObserverEvent::ActiveSpeaker { .. } => self.shared.names,
            ObserverEvent::Heartbeat { .. }
            | ObserverEvent::CallControls(_)
            | ObserverEvent::AppWindows(_)
            | ObserverEvent::Unknown => false,
            _ => true,
        };
        if forward {
            self.shared.emit(CaptureEvent::Observer(ev)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_clock_is_contiguous_under_jitter_and_jumps_over_gaps() {
        let mut c = SourceClock::default();
        // First 100 ms chunk arrives at 100 ms → sample 0.
        assert_eq!(c.start(Duration::from_millis(100), 1600), 0);
        // Arrives early (jitter): stays contiguous.
        assert_eq!(c.start(Duration::from_millis(150), 1600), 1_600);
        // Arrives late but within the stream: contiguous only if wall time is not ahead.
        assert_eq!(c.start(Duration::from_millis(300), 1600), 3_200);
        // A 5 s gap (tap restart) jumps forward.
        assert_eq!(c.start(Duration::from_millis(5_400), 1600), 84_800);
        assert_eq!(c.start(Duration::from_millis(5_400), 1600), 86_400);
    }

    #[test]
    fn presenting_policy() {
        let w = |sharing: &str| -> ObservedWindows {
            serde_json::from_value(serde_json::json!({"owner_pid": 1, "sharing": sharing}))
                .expect("windows")
        };
        assert_eq!(
            ObserverForwarder::presenting_for(&w("local")),
            Some(PresentingMode::On)
        );
        assert_eq!(
            ObserverForwarder::presenting_for(&w("none")),
            Some(PresentingMode::Off)
        );
        assert_eq!(ObserverForwarder::presenting_for(&w("unknown")), None);
    }

    #[test]
    fn only_unreadable_teams_trees_raise_the_adapter_problem() {
        // What the installed app logged in every Teams meeting up to 2026-11-17: `reason=empty_tree`.
        for reason in ["empty_tree", "no_webarea", "timeout"] {
            assert!(names_reason_is_adapter_failure(reason), "{reason}");
        }
        for reason in [
            "ax_not_trusted",
            "disabled",
            "unavailable",
            "observer_unavailable",
            "",
        ] {
            assert!(!names_reason_is_adapter_failure(reason), "{reason}");
        }
    }

    #[test]
    fn failing_captures_are_a_visible_problem() {
        assert!(frames_error_is_capture_failure("capture_failed"));
        assert!(frames_error_is_capture_failure("write_failed"));
        assert!(!frames_error_is_capture_failure("permission_denied"));
        assert!(!frames_error_is_capture_failure("start_failed"));
    }

    #[test]
    fn tap_problem_codes() {
        assert_eq!(tap_problem("permission_denied"), ProblemCode::ScreenRevoked);
        assert_eq!(tap_problem("no_audio_delivered"), ProblemCode::AudioTap);
    }
}
