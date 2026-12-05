//! Frame OCR sidecar client.
//!
//! `macos-frame-ocr` reads the text off snapshot images with Apple Vision, on the Mac. stdin takes one absolute
//! image path per line; each answer is one NDJSON line on stderr (`result` or `error`, echoing the path). EOF on
//! stdin is the normal stop. The helper needs no permission: it only opens the files it is given.

use std::time::Duration;

use camino::Utf8Path;
use mt_core::paths::{SIDECAR_FRAME_OCR, SidecarPaths};
use mt_core::store::ocr::{OCR_ENGINE_VISION, OcrDoc, OcrLine};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::audio_tap::parse_json_line;
use crate::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    SupervisorEvent,
};
use crate::{Error, Result};

/// The helper must report `ready` within this long (it loads no model until the first image).
pub const OCR_READY_TIMEOUT_MS: u64 = 15_000;
/// One image must be answered within this long. Vision takes well under a second for a 1920 px frame; the first
/// image after launch also pays for loading the recogniser.
pub const OCR_READ_TIMEOUT_MS: u64 = 30_000;
/// Grace between closing stdin and SIGTERM.
pub const OCR_STOP_GRACE_MS: u64 = 2_000;
/// Restart backoff: at once, then 1 s.
pub const OCR_BACKOFF: [Duration; 2] = [Duration::ZERO, Duration::from_secs(1)];

/// argv of `macos-frame-ocr`. The defaults (accurate recognition, automatic language) need no flags.
#[derive(Clone, Debug, Default)]
pub struct FrameOcrProtocol {
    /// `--fast`: the quicker, less exact recogniser.
    pub fast: bool,
    /// `--languages en-US,de-DE`; empty lets Vision detect the language.
    pub languages: Vec<String>,
}

/// One stderr NDJSON line of the OCR helper.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OcrEvent {
    /// Reading stdin.
    Ready,
    /// The text of one image.
    Result {
        /// Echo of the stdin line.
        path: String,
        /// Recognised lines, in the recogniser's order.
        #[serde(default)]
        lines: Vec<OcrLine>,
    },
    /// One image could not be read; the helper carries on.
    Error {
        /// Echo of the stdin line.
        #[serde(default)]
        path: Option<String>,
        /// unreadable | ocr_failed
        code: String,
        /// Human-readable.
        #[serde(default)]
        message: Option<String>,
    },
    /// Forward compatibility.
    #[serde(other)]
    Unknown,
}

impl SidecarProtocol for FrameOcrProtocol {
    const NAME: &'static str = SIDECAR_FRAME_OCR;
    type Event = OcrEvent;

    fn argv(&self) -> Vec<std::ffi::OsString> {
        let mut v: Vec<std::ffi::OsString> = Vec::new();
        if self.fast {
            v.push("--fast".into());
        }
        if !self.languages.is_empty() {
            v.push("--languages".into());
            v.push(self.languages.join(",").into());
        }
        v
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Piped
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Null
    }
    fn parse_stderr(&mut self, line: &str) -> Option<OcrEvent> {
        parse_json_line(line, Self::NAME)
    }
    fn readiness(&self, ev: &OcrEvent) -> Readiness {
        match ev {
            OcrEvent::Ready => Readiness::Ready,
            _ => Readiness::Neutral,
        }
    }
    fn ready_timeout(&self) -> Duration {
        Duration::from_millis(OCR_READY_TIMEOUT_MS)
    }
    fn restart(&self) -> RestartPolicy {
        RestartPolicy {
            max_restarts: 2,
            window: Duration::from_secs(60),
            backoff: &OCR_BACKOFF,
            restart_on_fatal_ready: false,
        }
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::CloseStdin {
            grace: Duration::from_millis(OCR_STOP_GRACE_MS),
        }
    }
}

/// A running OCR helper. Images are read one at a time, in the order asked.
pub struct FrameOcrClient {
    supervisor: Supervisor<FrameOcrProtocol>,
    rx: mpsc::Receiver<SupervisorEvent<OcrEvent>>,
    read_timeout: Duration,
}

impl FrameOcrClient {
    /// True when the helper binary is installed (it is not on Linux, or in a build made before it existed).
    pub fn available(paths: &SidecarPaths) -> bool {
        paths.resolve(SIDECAR_FRAME_OCR).is_ok()
    }

    /// Spawns the helper (within a Tokio runtime) and waits until it reads stdin.
    pub async fn start(paths: SidecarPaths, p: FrameOcrProtocol) -> Result<Self> {
        let (supervisor, rx) = Supervisor::spawn(paths, p);
        let client = Self {
            supervisor,
            rx,
            read_timeout: Duration::from_millis(OCR_READ_TIMEOUT_MS),
        };
        client.supervisor.wait_ready().await?;
        Ok(client)
    }

    /// Overrides [`OCR_READ_TIMEOUT_MS`] (tests).
    pub fn with_read_timeout(mut self, d: Duration) -> Self {
        self.read_timeout = d;
        self
    }

    /// Reads the text off one image. `Ok(None)` when the helper could not read this image (it stays usable);
    /// `Err` when the helper is gone or did not answer in time.
    pub async fn read(&mut self, image: &Utf8Path) -> Result<Option<OcrDoc>> {
        // Answers to an image that timed out earlier may still be queued; they are skipped by path below.
        self.supervisor.write_stdin(image.as_str()).await?;
        let deadline = tokio::time::Instant::now() + self.read_timeout;
        loop {
            let ev = match tokio::time::timeout_at(deadline, self.rx.recv()).await {
                Ok(Some(ev)) => ev,
                Ok(None) => {
                    return Err(Error::NotRunning {
                        name: SIDECAR_FRAME_OCR,
                    });
                }
                Err(_) => {
                    return Err(Error::NotReady {
                        name: SIDECAR_FRAME_OCR,
                        reason: format!("no answer for {image} after {:?}", self.read_timeout),
                    });
                }
            };
            match ev {
                SupervisorEvent::Event(OcrEvent::Result { path, lines })
                    if path == image.as_str() =>
                {
                    return Ok(Some(OcrDoc::from_lines(OCR_ENGINE_VISION, lines)));
                }
                SupervisorEvent::Event(OcrEvent::Error {
                    path,
                    code,
                    message,
                }) if path.as_deref() == Some(image.as_str()) => {
                    tracing::warn!(%image, code, ?message, "frame ocr: image not read");
                    return Ok(None);
                }
                // The helper died with our request in flight: the restarted one never saw it.
                SupervisorEvent::Exited { .. } => {
                    return Err(Error::NotRunning {
                        name: SIDECAR_FRAME_OCR,
                    });
                }
                SupervisorEvent::GaveUp { .. } => {
                    return Err(Error::NotRunning {
                        name: SIDECAR_FRAME_OCR,
                    });
                }
                _ => {}
            }
        }
    }

    /// Closes stdin; the helper exits. SIGTERM after 2 s, SIGKILL after 4 s.
    pub async fn stop(self) -> Result<()> {
        let summary = self.supervisor.stop().await?;
        tracing::debug!(?summary, "frame ocr stopped");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_defaults_to_nothing() {
        assert!(FrameOcrProtocol::default().argv().is_empty());
        let p = FrameOcrProtocol {
            fast: true,
            languages: vec!["en-US".into(), "de-DE".into()],
        };
        let argv: Vec<String> = p
            .argv()
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(argv, ["--fast", "--languages", "en-US,de-DE"]);
    }

    #[test]
    fn parses_every_event() {
        let mut p = FrameOcrProtocol::default();
        let ready = p.parse_stderr(r#"{"type":"ready"}"#).expect("ready");
        assert_eq!(p.readiness(&ready), Readiness::Ready);
        let result = p
            .parse_stderr(r#"{"type":"result","path":"/f/frame-000000000.jpg","width":1920,"height":1080,"lines":[{"text":"Q4 roadmap","confidence":0.98,"x":0.1,"y":0.2,"w":0.5,"h":0.04}]}"#)
            .expect("result");
        match result {
            OcrEvent::Result { path, lines } => {
                assert_eq!(path, "/f/frame-000000000.jpg");
                assert_eq!(lines.len(), 1);
                assert_eq!(lines[0].text, "Q4 roadmap");
                assert!((lines[0].y - 0.2).abs() < 1e-6);
            }
            other => panic!("{other:?}"),
        }
        let err = p
            .parse_stderr(r#"{"type":"error","path":"/x.jpg","code":"unreadable","message":"no"}"#)
            .expect("error");
        assert_eq!(p.readiness(&err), Readiness::Neutral);
        assert!(matches!(
            p.parse_stderr(r#"{"type":"selftest","ok":true}"#),
            Some(OcrEvent::Unknown)
        ));
        assert!(p.parse_stderr("plain text").is_none());
    }
}
