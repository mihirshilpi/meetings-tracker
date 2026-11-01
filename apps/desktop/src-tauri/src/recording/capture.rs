//! Capture seam: the controller starts a [`CaptureHandle`] through a [`CaptureFactory`] so the FSM can be tested
//! with scripted capture events, while the app uses the real [`CaptureSession`] (BACKEND-SPEC 1.2.11).

use std::sync::Arc;

use futures::future::BoxFuture;
use mt_capture::levels::LevelsMeter;
use mt_capture::mic_listener::MicListenerShared;
use mt_capture::observer::ObserverShared;
use mt_capture::screen_frames::PresentingMode;
use mt_capture::session::{CaptureConfig, CaptureEvent, CaptureSession, CaptureStats, StreamKind};
use tokio::sync::mpsc;

/// A running capture (tap, mic, frames) of one meeting.
pub trait CaptureHandle: Send + 'static {
    /// The live levels meter (sampled at 20 Hz by the pipeline).
    fn levels(&self) -> Arc<parking_lot::Mutex<LevelsMeter>>;
    /// Switches the keyframes helper between the call window and the whole display.
    fn set_presenting(&mut self, mode: PresentingMode) -> BoxFuture<'_, mt_capture::Result<()>>;
    /// Respawns one stream after a permission re-grant, a wake from sleep, or the end of a low-disk pause.
    fn resume_stream(&mut self, kind: StreamKind) -> BoxFuture<'_, mt_capture::Result<()>>;
    /// Stops the snapshots helper on purpose (low disk, BACKEND-SPEC 3.6); audio continues.
    fn pause_snapshots(&mut self) -> BoxFuture<'_, mt_capture::Result<()>>;
    /// Stops every stream; the event channel closes once the pumps drain.
    fn stop(self: Box<Self>) -> BoxFuture<'static, mt_capture::Result<CaptureStats>>;
}

/// Started captures and their event channel.
pub type StartedCapture = (Box<dyn CaptureHandle>, mpsc::Receiver<CaptureEvent>);

/// Starts captures (the real [`CaptureSession`] in the app, scripted fakes in tests).
pub trait CaptureFactory: Send + Sync + 'static {
    /// Starts every stream configured in `cfg`.
    fn start(&self, cfg: CaptureConfig) -> BoxFuture<'static, mt_capture::Result<StartedCapture>>;
}

impl CaptureHandle for CaptureSession {
    fn levels(&self) -> Arc<parking_lot::Mutex<LevelsMeter>> {
        CaptureSession::levels(self)
    }

    fn set_presenting(&mut self, mode: PresentingMode) -> BoxFuture<'_, mt_capture::Result<()>> {
        Box::pin(self.presenting_command(mode))
    }

    fn resume_stream(&mut self, kind: StreamKind) -> BoxFuture<'_, mt_capture::Result<()>> {
        Box::pin(CaptureSession::resume_stream(self, kind))
    }

    fn pause_snapshots(&mut self) -> BoxFuture<'_, mt_capture::Result<()>> {
        Box::pin(CaptureSession::pause_snapshots(self))
    }

    fn stop(self: Box<Self>) -> BoxFuture<'static, mt_capture::Result<CaptureStats>> {
        Box::pin(CaptureSession::stop(*self))
    }
}

/// The production factory: [`CaptureSession::start`] with the app-lifetime mic listener and observer.
#[derive(Clone, Default)]
pub struct SessionCaptureFactory {
    mic_listener: Option<Arc<MicListenerShared>>,
    observer: Option<ObserverShared>,
}

impl SessionCaptureFactory {
    /// A factory sharing the detection service's helpers (either may be absent when its sidecar is missing).
    pub fn new(
        mic_listener: Option<Arc<MicListenerShared>>,
        observer: Option<ObserverShared>,
    ) -> Self {
        Self {
            mic_listener,
            observer,
        }
    }
}

impl CaptureFactory for SessionCaptureFactory {
    fn start(&self, cfg: CaptureConfig) -> BoxFuture<'static, mt_capture::Result<StartedCapture>> {
        let mic_listener = self.mic_listener.clone();
        let observer = self.observer.clone();
        Box::pin(async move {
            let (session, rx) = CaptureSession::start(cfg, mic_listener, observer).await?;
            Ok((Box::new(session) as Box<dyn CaptureHandle>, rx))
        })
    }
}

/// The running capture shared by the controller (stop / resume) and the pipeline (presenting mode).
pub type SharedCapture = Arc<tokio::sync::Mutex<Option<Box<dyn CaptureHandle>>>>;
