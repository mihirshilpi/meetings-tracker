//! Microphone sources (BACKEND-SPEC 1.2.9). `CpalMic` is the only `cfg(target_os = "macos")` in the libraries.
//!
//! Every source delivers 16 kHz mono i16 chunks of [`MIC_CHUNK_SAMPLES`] (100 ms) on a bounded channel. Real-time
//! producers (the cpal callback) never block: when the consumer lags, chunks are dropped and counted. The
//! [`FakeMic`] test double runs on its own thread and applies back-pressure instead.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use camino::Utf8PathBuf;
use tokio::sync::mpsc;

use crate::constants::MIC_CHUNK_SAMPLES;
use crate::{Error, Result};

/// Environment variable selecting a wav for [`default_mic`] (tests, demos on Linux).
pub const ENV_FAKE_MIC_WAV: &str = "MT_FAKE_MIC_WAV";

/// Environment variable scaling fake time (shared with the fake sidecars, BACKEND-SPEC 7.1).
pub const ENV_FAKE_TIME_SCALE: &str = "MT_FAKE_TIME_SCALE";

/// Sample rate every mic source delivers.
pub const MIC_SAMPLE_RATE: u32 = 16_000;

/// A microphone that can be started once.
pub trait MicSource: Send + 'static {
    /// Starts delivering 16 kHz mono i16 chunks of ~100 ms (1600 samples) to `tx`. Errors on the stream go to `err`.
    fn start(
        self: Box<Self>,
        tx: mpsc::Sender<Vec<i16>>,
        err: mpsc::Sender<MicError>,
    ) -> Result<MicHandle>;
}

/// Stops a running mic source; dropping the handle without `stop` also stops it.
pub struct MicHandle {
    stop: Option<Box<dyn FnOnce() + Send>>,
}

impl MicHandle {
    /// Handle that runs `stop` once.
    pub fn new(stop: impl FnOnce() + Send + 'static) -> Self {
        Self {
            stop: Some(Box::new(stop)),
        }
    }

    /// Stops the source (idempotent with drop).
    pub fn stop(mut self) {
        if let Some(f) = self.stop.take() {
            f()
        }
    }
}

impl Drop for MicHandle {
    fn drop(&mut self) {
        if let Some(f) = self.stop.take() {
            f()
        }
    }
}

impl std::fmt::Debug for MicHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicHandle")
            .field("running", &self.stop.is_some())
            .finish()
    }
}

/// Mic stream failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicError {
    /// The input device disappeared (unplugged headset); the source keeps trying to rebuild.
    DeviceGone,
    /// The stream configuration became invalid and was rebuilt.
    Invalidated,
    /// Microphone permission is missing.
    PermissionDenied,
    /// Anything else.
    Other(String),
}

/// `MT_FAKE_TIME_SCALE` (default 1.0; non-positive or unparsable values fall back to 1.0).
pub(crate) fn fake_time_scale() -> f64 {
    std::env::var(ENV_FAKE_TIME_SCALE)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1.0)
}

/// Splits an arbitrary sample stream into fixed chunks of [`MIC_CHUNK_SAMPLES`] (used by `CpalMic`).
#[derive(Debug, Default)]
#[cfg_attr(not(all(target_os = "macos", feature = "cpal-mic")), allow(dead_code))]
pub(crate) struct Chunker {
    pending: Vec<i16>,
}

#[cfg_attr(not(all(target_os = "macos", feature = "cpal-mic")), allow(dead_code))]
impl Chunker {
    /// Appends samples and returns every complete chunk.
    pub(crate) fn push(&mut self, samples: &[i16]) -> Vec<Vec<i16>> {
        self.pending.extend_from_slice(samples);
        let mut out = Vec::new();
        while self.pending.len() >= MIC_CHUNK_SAMPLES {
            let rest = self.pending.split_off(MIC_CHUNK_SAMPLES);
            out.push(std::mem::replace(&mut self.pending, rest));
        }
        out
    }
}

/// Averages interleaved frames to mono.
pub(crate) fn downmix<T: Copy>(
    interleaved: &[T],
    channels: usize,
    to_f32: impl Fn(T) -> f32,
) -> Vec<f32> {
    let channels = channels.max(1);
    interleaved
        .chunks(channels)
        .map(|frame| frame.iter().map(|s| to_f32(*s)).sum::<f32>() / frame.len() as f32)
        .collect()
}

/// f32 in -1..1 to i16 with clamping.
pub(crate) fn f32_to_i16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16
}

// ---------------------------------------------------------------------------------------------------------------
// FakeMic
// ---------------------------------------------------------------------------------------------------------------

/// All targets; plays a 16 kHz wav in 100 ms chunks (looping) or silence.
#[derive(Clone, Debug)]
pub struct FakeMic {
    /// 16 kHz wav (any channel count, 16-bit int or 32-bit float); `None` plays silence.
    pub wav: Option<Utf8PathBuf>,
    /// Pace chunks at 100 ms × `MT_FAKE_TIME_SCALE`; otherwise deliver as fast as the consumer reads.
    pub realtime: bool,
}

impl FakeMic {
    /// Loads the wav as 16 kHz mono i16.
    fn load(path: &Utf8PathBuf) -> Result<Vec<i16>> {
        let reader = hound::WavReader::open(path)
            .map_err(|e| Error::Mic(MicError::Other(format!("open {path}: {e}"))))?;
        let spec = reader.spec();
        if spec.sample_rate != MIC_SAMPLE_RATE {
            return Err(Error::Mic(MicError::Other(format!(
                "{path}: sample rate {} (FakeMic needs {MIC_SAMPLE_RATE})",
                spec.sample_rate
            ))));
        }
        let channels = usize::from(spec.channels.max(1));
        let read_err = |e: hound::Error| Error::Mic(MicError::Other(format!("read {path}: {e}")));
        let mono: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
            (hound::SampleFormat::Int, 16) => {
                let s: Vec<i16> = reader
                    .into_samples::<i16>()
                    .collect::<std::result::Result<_, _>>()
                    .map_err(read_err)?;
                downmix(&s, channels, |v| f32::from(v) / i16::MAX as f32)
            }
            (hound::SampleFormat::Float, 32) => {
                let s: Vec<f32> = reader
                    .into_samples::<f32>()
                    .collect::<std::result::Result<_, _>>()
                    .map_err(read_err)?;
                downmix(&s, channels, |v| v)
            }
            (fmt, bits) => {
                return Err(Error::Mic(MicError::Other(format!(
                    "{path}: unsupported sample format {fmt:?}/{bits} bit"
                ))));
            }
        };
        Ok(mono.into_iter().map(f32_to_i16).collect())
    }
}

impl MicSource for FakeMic {
    fn start(
        self: Box<Self>,
        tx: mpsc::Sender<Vec<i16>>,
        err: mpsc::Sender<MicError>,
    ) -> Result<MicHandle> {
        let samples = match &self.wav {
            Some(path) => Self::load(path)?,
            None => Vec::new(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let period = Duration::from_secs_f64(0.1 * fake_time_scale());
        let realtime = self.realtime;
        let source = self
            .wav
            .as_ref()
            .map(|p| p.to_string())
            .unwrap_or_else(|| "silence".into());
        let spawned = std::thread::Builder::new()
            .name("mt-fake-mic".into())
            .spawn(move || {
                tracing::info!(%source, realtime, "fake mic started");
                let mut pos = 0usize;
                let mut next = std::time::Instant::now();
                let mut sent: u64 = 0;
                while !stop_thread.load(Ordering::Acquire) {
                    let chunk: Vec<i16> = if samples.is_empty() {
                        vec![0; MIC_CHUNK_SAMPLES]
                    } else {
                        (0..MIC_CHUNK_SAMPLES)
                            .map(|i| samples[(pos + i) % samples.len()])
                            .collect()
                    };
                    if !samples.is_empty() {
                        pos = (pos + MIC_CHUNK_SAMPLES) % samples.len();
                    }
                    if tx.blocking_send(chunk).is_err() {
                        break;
                    }
                    sent += 1;
                    if realtime {
                        next += period;
                        let now = std::time::Instant::now();
                        if next > now {
                            std::thread::sleep(next - now);
                        } else if now - next > Duration::from_secs(1) {
                            // Far behind (the machine stalled): start a new schedule instead of a long burst.
                            next = now;
                        }
                        // Otherwise a sleep overshot (coarse timers at a small time scale): keep the schedule and
                        // catch up, so the fake delivers as much audio as the scaled clock says.
                    }
                }
                tracing::info!(chunks = sent, "fake mic stopped");
                drop(err);
            });
        if let Err(e) = spawned {
            return Err(Error::Mic(MicError::Other(format!(
                "spawn fake mic thread: {e}"
            ))));
        }
        Ok(MicHandle::new(move || stop.store(true, Ordering::Release)))
    }
}

/// Whether `MT_FAKE_MIC_WAV` selects a wav file as the microphone (the smoke test and CI). A fake mic reads a
/// file and needs no Microphone grant.
pub fn fake_mic_configured() -> bool {
    std::env::var_os(ENV_FAKE_MIC_WAV).is_some_and(|v| !v.is_empty())
}

/// `CpalMic` on macOS (feature `cpal-mic`), `FakeMic{None}` elsewhere; `MT_FAKE_MIC_WAV` env selects a file.
pub fn default_mic() -> Box<dyn MicSource> {
    if let Some(path) = std::env::var_os(ENV_FAKE_MIC_WAV).filter(|v| !v.is_empty()) {
        let wav = Utf8PathBuf::from(path.to_string_lossy().into_owned());
        tracing::info!(%wav, "using FakeMic from {ENV_FAKE_MIC_WAV}");
        return Box::new(FakeMic {
            wav: Some(wav),
            realtime: true,
        });
    }
    #[cfg(all(target_os = "macos", feature = "cpal-mic"))]
    {
        Box::new(CpalMic)
    }
    #[cfg(not(all(target_os = "macos", feature = "cpal-mic")))]
    {
        Box::new(FakeMic {
            wav: None,
            realtime: true,
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------
// CpalMic (macOS)
// ---------------------------------------------------------------------------------------------------------------

/// Default input device at its default config; downmix; rubato SincFixedIn to 16 kHz; rebuilt on
/// DeviceNotAvailable/StreamInvalidated and on default-input change (polled every 2 s; UNVERIFIED that cpal exposes
/// a change listener).
#[cfg(all(target_os = "macos", feature = "cpal-mic"))]
#[derive(Debug, Clone, Copy, Default)]
pub struct CpalMic;

#[cfg(all(target_os = "macos", feature = "cpal-mic"))]
impl MicSource for CpalMic {
    fn start(
        self: Box<Self>,
        tx: mpsc::Sender<Vec<i16>>,
        err: mpsc::Sender<MicError>,
    ) -> Result<MicHandle> {
        cpal_impl::start(tx, err)
    }
}

#[cfg(all(target_os = "macos", feature = "cpal-mic"))]
mod cpal_impl {
    //! The cpal stream lives on its own thread (cpal streams are not `Send` on every host); the thread rebuilds
    //! it on device loss, invalidation and default-device change.

    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use rubato::{
        Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
    };
    use tokio::sync::mpsc;

    use super::{Chunker, MIC_SAMPLE_RATE, MicError, MicHandle, downmix, f32_to_i16};
    use crate::constants::MIC_DEVICE_POLL_MS;
    use crate::{Error, Result};

    /// Input frames per resampler call (≈ 10 ms at 48 kHz).
    const RESAMPLER_CHUNK: usize = 480;

    enum Rebuild {
        DeviceGone,
        Invalidated,
    }

    /// Downmixed f32 → 16 kHz i16 chunks, owned by the realtime callback.
    struct Pipeline {
        resampler: Option<SincFixedIn<f32>>,
        input: Vec<f32>,
        chunker: Chunker,
        tx: mpsc::Sender<Vec<i16>>,
        dropped: Arc<AtomicU64>,
    }

    impl Pipeline {
        fn new(rate: u32, tx: mpsc::Sender<Vec<i16>>, dropped: Arc<AtomicU64>) -> Result<Self> {
            let resampler = if rate == MIC_SAMPLE_RATE {
                None
            } else {
                let params = SincInterpolationParameters {
                    sinc_len: 128,
                    f_cutoff: 0.95,
                    oversampling_factor: 128,
                    interpolation: SincInterpolationType::Linear,
                    window: WindowFunction::BlackmanHarris2,
                };
                let ratio = f64::from(MIC_SAMPLE_RATE) / f64::from(rate);
                Some(
                    SincFixedIn::<f32>::new(ratio, 1.0, params, RESAMPLER_CHUNK, 1)
                        .map_err(|e| Error::Mic(MicError::Other(format!("resampler: {e}"))))?,
                )
            };
            Ok(Self {
                resampler,
                input: Vec::with_capacity(RESAMPLER_CHUNK * 4),
                chunker: Chunker::default(),
                tx,
                dropped,
            })
        }

        fn push(&mut self, mono: Vec<f32>) {
            let resampled: Vec<i16> = match self.resampler.as_mut() {
                None => mono.into_iter().map(f32_to_i16).collect(),
                Some(r) => {
                    self.input.extend_from_slice(&mono);
                    let mut out = Vec::new();
                    loop {
                        let need = r.input_frames_next();
                        if self.input.len() < need {
                            break;
                        }
                        let rest = self.input.split_off(need);
                        let block = std::mem::replace(&mut self.input, rest);
                        match r.process(&[block], None) {
                            Ok(mut channels) => {
                                if let Some(ch) = channels.pop() {
                                    out.extend(ch.into_iter().map(f32_to_i16));
                                }
                            }
                            Err(e) => tracing::warn!(error = %e, "resampler failed; block dropped"),
                        }
                    }
                    out
                }
            };
            for chunk in self.chunker.push(&resampled) {
                if self.tx.try_send(chunk).is_err() {
                    let n = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
                    if n % 50 == 1 {
                        tracing::warn!(dropped = n, "mic consumer lagging; chunks dropped");
                    }
                }
            }
        }
    }

    fn map_build_error(e: &cpal::Error) -> MicError {
        match e.kind() {
            cpal::ErrorKind::PermissionDenied => MicError::PermissionDenied,
            cpal::ErrorKind::DeviceNotAvailable => MicError::DeviceGone,
            cpal::ErrorKind::StreamInvalidated => MicError::Invalidated,
            _ => MicError::Other(e.to_string()),
        }
    }

    fn build_typed<T>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        mut pipeline: Pipeline,
        rebuild: std::sync::mpsc::Sender<Rebuild>,
    ) -> std::result::Result<cpal::Stream, cpal::Error>
    where
        T: cpal::SizedSample + Send + 'static,
        f32: cpal::FromSample<T>,
    {
        let channels = usize::from(config.channels);
        device.build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _info| {
                pipeline.push(downmix(
                    data,
                    channels,
                    <f32 as cpal::FromSample<T>>::from_sample_,
                ));
            },
            move |e: cpal::Error| {
                let msg = match e.kind() {
                    cpal::ErrorKind::DeviceNotAvailable => Some(Rebuild::DeviceGone),
                    cpal::ErrorKind::StreamInvalidated => Some(Rebuild::Invalidated),
                    _ => None,
                };
                match msg {
                    Some(m) => {
                        let _ = rebuild.send(m);
                    }
                    None => tracing::warn!(error = %e, "mic stream error"),
                }
            },
            None,
        )
    }

    fn build(
        tx: &mpsc::Sender<Vec<i16>>,
        dropped: &Arc<AtomicU64>,
        rebuild: &std::sync::mpsc::Sender<Rebuild>,
    ) -> std::result::Result<(cpal::Stream, Option<String>), MicError> {
        let host = cpal::default_host();
        let device = host.default_input_device().ok_or(MicError::DeviceGone)?;
        let id = device.id().ok().map(|i| i.to_string());
        let supported = device
            .default_input_config()
            .map_err(|e| map_build_error(&e))?;
        let rate = supported.sample_rate();
        let format = supported.sample_format();
        let config = supported.config();
        tracing::info!(device = ?id, rate, channels = config.channels, ?format, "mic stream building");
        let pipeline = Pipeline::new(rate, tx.clone(), dropped.clone())
            .map_err(|e| MicError::Other(e.to_string()))?;
        let rb = rebuild.clone();
        let stream = match format {
            cpal::SampleFormat::F32 => build_typed::<f32>(&device, config, pipeline, rb),
            cpal::SampleFormat::I16 => build_typed::<i16>(&device, config, pipeline, rb),
            cpal::SampleFormat::U16 => build_typed::<u16>(&device, config, pipeline, rb),
            cpal::SampleFormat::I32 => build_typed::<i32>(&device, config, pipeline, rb),
            other => {
                return Err(MicError::Other(format!(
                    "unsupported sample format {other:?}"
                )));
            }
        }
        .map_err(|e| map_build_error(&e))?;
        stream.play().map_err(|e| map_build_error(&e))?;
        Ok((stream, id))
    }

    fn default_input_id() -> Option<String> {
        cpal::default_host()
            .default_input_device()
            .and_then(|d| d.id().ok())
            .map(|i| i.to_string())
    }

    pub(super) fn start(
        tx: mpsc::Sender<Vec<i16>>,
        err: mpsc::Sender<MicError>,
    ) -> Result<MicHandle> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<std::result::Result<(), MicError>>();
        std::thread::Builder::new()
            .name("mt-cpal-mic".into())
            .spawn(move || {
                let dropped = Arc::new(AtomicU64::new(0));
                let (rb_tx, rb_rx) = std::sync::mpsc::channel::<Rebuild>();
                let mut ready_tx = Some(ready_tx);
                let poll = Duration::from_millis(MIC_DEVICE_POLL_MS);
                let mut retry_at: Option<Instant> = None;
                let mut current: Option<(cpal::Stream, Option<String>)> = None;
                let mut last_poll = Instant::now();
                while !stop_thread.load(Ordering::Acquire) {
                    if current.is_none() && retry_at.is_none_or(|t| Instant::now() >= t) {
                        match build(&tx, &dropped, &rb_tx) {
                            Ok(s) => {
                                current = Some(s);
                                retry_at = None;
                                if let Some(r) = ready_tx.take() {
                                    let _ = r.send(Ok(()));
                                }
                            }
                            Err(e) => {
                                if let Some(r) = ready_tx.take() {
                                    // The first build failing is reported to the caller of start().
                                    let _ = r.send(Err(e));
                                    return;
                                }
                                tracing::warn!(error = ?e, "mic rebuild failed; retrying");
                                if e == MicError::PermissionDenied {
                                    let _ = err.blocking_send(e);
                                    return;
                                }
                                retry_at = Some(Instant::now() + poll);
                            }
                        }
                    }
                    match rb_rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(reason) => {
                            current = None;
                            let e = match reason {
                                Rebuild::DeviceGone => MicError::DeviceGone,
                                Rebuild::Invalidated => MicError::Invalidated,
                            };
                            tracing::warn!(error = ?e, "mic stream lost; rebuilding");
                            let _ = err.try_send(e);
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {}
                    }
                    if last_poll.elapsed() >= poll {
                        last_poll = Instant::now();
                        if let Some((_, id)) = &current {
                            let now_id = default_input_id();
                            if now_id.is_some() && &now_id != id {
                                tracing::info!(from = ?id, to = ?now_id, "default input changed; rebuilding");
                                current = None;
                            }
                        }
                    }
                }
                drop(current);
                tracing::info!(dropped = dropped.load(Ordering::Relaxed), "cpal mic stopped");
            })
            .map_err(|e| Error::Mic(MicError::Other(format!("spawn mic thread: {e}"))))?;
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(MicHandle::new(move || stop.store(true, Ordering::Release))),
            Ok(Err(e)) => Err(Error::Mic(e)),
            Err(_) => {
                stop.store(true, Ordering::Release);
                Err(Error::Mic(MicError::Other(
                    "mic stream did not start within 10 s".into(),
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_wav(path: &std::path::Path, samples: &[i16], channels: u16, rate: u32) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).expect("create");
        for s in samples {
            w.write_sample(*s).expect("write");
        }
        w.finalize().expect("finalize");
    }

    #[test]
    fn chunker_emits_fixed_chunks() {
        let mut c = Chunker::default();
        assert!(c.push(&[1; 1000]).is_empty());
        let out = c.push(&[2; 2500]);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|c| c.len() == MIC_CHUNK_SAMPLES));
        assert_eq!(out[0][999], 1);
        assert_eq!(out[0][1000], 2);
        assert_eq!(c.pending.len(), 300);
    }

    #[test]
    fn downmix_and_convert() {
        let mono = downmix(&[1.0f32, 0.0, -1.0, -1.0], 2, |v| v);
        assert_eq!(mono, vec![0.5, -1.0]);
        assert_eq!(f32_to_i16(2.0), i16::MAX);
        assert_eq!(f32_to_i16(-2.0), -i16::MAX);
        assert_eq!(f32_to_i16(0.0), 0);
    }

    #[tokio::test]
    async fn fake_mic_loops_wav_in_chunks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("t.wav");
        let samples: Vec<i16> = (0..2000).map(|i| i as i16).collect();
        write_wav(&path, &samples, 1, 16_000);
        let mic = Box::new(FakeMic {
            wav: Some(Utf8PathBuf::from_path_buf(path).expect("utf8")),
            realtime: false,
        });
        let (tx, mut rx) = mpsc::channel(4);
        let (etx, _erx) = mpsc::channel(4);
        let handle = mic.start(tx, etx).expect("start");
        let a = rx.recv().await.expect("chunk");
        let b = rx.recv().await.expect("chunk");
        assert_eq!(a.len(), MIC_CHUNK_SAMPLES);
        assert_eq!(a[0], 0);
        assert_eq!(b[0], 1600);
        // Wraps around at the end of the file.
        assert_eq!(b[400], 0);
        handle.stop();
        // The thread ends; the channel closes after draining.
        let mut n = 0;
        while rx.recv().await.is_some() {
            n += 1;
            assert!(n < 10);
        }
    }

    #[tokio::test]
    async fn fake_mic_silence_and_rejects_wrong_rate() {
        let (tx, mut rx) = mpsc::channel(2);
        let (etx, _erx) = mpsc::channel(2);
        let h = Box::new(FakeMic {
            wav: None,
            realtime: true,
        })
        .start(tx, etx)
        .expect("start");
        let c = rx.recv().await.expect("chunk");
        assert!(c.iter().all(|s| *s == 0) && c.len() == MIC_CHUNK_SAMPLES);
        drop(h);

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("44k.wav");
        write_wav(&path, &[0; 100], 1, 44_100);
        let (tx, _rx) = mpsc::channel(2);
        let (etx, _erx) = mpsc::channel(2);
        let r = Box::new(FakeMic {
            wav: Some(Utf8PathBuf::from_path_buf(path).expect("utf8")),
            realtime: false,
        })
        .start(tx, etx);
        assert!(matches!(r, Err(Error::Mic(MicError::Other(_)))));
    }

    #[test]
    fn fake_mic_downmixes_stereo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.wav");
        write_wav(&path, &[1000, 3000, -2000, 0], 2, 16_000);
        let s = FakeMic::load(&Utf8PathBuf::from_path_buf(path).expect("utf8")).expect("load");
        assert_eq!(s.len(), 2);
        assert!((i32::from(s[0]) - 2000).abs() <= 1, "{s:?}");
        assert!((i32::from(s[1]) + 1000).abs() <= 1, "{s:?}");
    }
}
