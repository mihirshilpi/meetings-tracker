//! Reading and writing the kept audio format (AAC in `.m4a`).
//!
//! Decoding is pure Rust (symphonia) so playback clips and re-runs work without any system tool and are tested on
//! every platform. Encoding runs the encoder that ships with macOS (`afconvert`); where that is missing (Linux CI)
//! `ffmpeg` is used if it is installed.

use std::process::{Command, Stdio};

use camino::{Utf8Path, Utf8PathBuf};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::audio::{SAMPLE_RATE, WavWriter16k};
use crate::kept_audio::{AudioEncoder, BITRATE_BPS};
use crate::store::atomic::io_err;
use crate::{Error, Result};

/// The macOS encoder.
pub const AFCONVERT: &str = "/usr/bin/afconvert";

fn codec_err(path: &Utf8Path, what: impl std::fmt::Display) -> Error {
    io_err(path, std::io::Error::other(what.to_string()))
}

/// Streams the mono 16 kHz samples of `[from_ms, to_ms)` of an `.m4a` (or `.wav`) file to `sink`, in order.
/// `to_ms = None` reads to the end. Stereo is mixed down; another sample rate is resampled.
/// Returns the number of samples delivered.
pub fn decode_range(
    path: &Utf8Path,
    from_ms: u64,
    to_ms: Option<u64>,
    mut sink: impl FnMut(&[i16]) -> Result<()>,
) -> Result<u64> {
    if is_wav(path) {
        return decode_wav_range(path, from_ms, to_ms, sink);
    }
    let file = std::fs::File::open(path).map_err(|e| io_err(path, e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension() {
        hint.with_extension(ext);
    }
    let format_opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &format_opts, &MetadataOptions::default())
        .map_err(|e| codec_err(path, e))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| codec_err(path, "no audio track"))?;
    let track_id = track.id;
    let params = track.codec_params.clone();
    let src_rate = u64::from(params.sample_rate.unwrap_or(SAMPLE_RATE));
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| codec_err(path, e))?;

    // Positions below are in source frames. An AAC encoder puts "priming" frames in front of the audio (2112 from
    // afconvert, 1024 from ffmpeg) and says so in the file's edit list; players skip them, and so does this, or
    // every offset would be late by that much.
    let priming = priming_frames(path, src_rate);
    let from_frame = from_ms * src_rate / 1000 + priming;
    let to_frame = to_ms.map(|t| t * src_rate / 1000 + priming);
    if from_ms > 0 {
        let seek_ms = from_frame * 1000 / src_rate;
        let time = Time::new(seek_ms / 1000, (seek_ms % 1000) as f64 / 1000.0);
        // A failed seek (short file) falls through to reading from wherever the reader is.
        let _ = format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time,
                track_id: Some(track_id),
            },
        );
        decoder.reset();
    }

    let mut resampler = LinearResampler::new(src_rate as u32, SAMPLE_RATE);
    let mut mono: Vec<i16> = Vec::new();
    let mut out: Vec<i16> = Vec::new();
    let mut delivered = 0u64;
    let mut sample_buf: Option<SampleBuffer<i16>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(codec_err(path, e)),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let packet_start = packet.ts();
        if to_frame.is_some_and(|t| packet_start >= t) {
            break;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            // One bad packet is skipped, like a player would.
            Err(SymError::DecodeError(_)) => continue,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(codec_err(path, e)),
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        let buf = sample_buf
            .get_or_insert_with(|| SampleBuffer::<i16>::new(decoded.capacity() as u64, spec));
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();
        mono.clear();
        if channels == 1 {
            mono.extend_from_slice(samples);
        } else {
            mono.extend(
                samples.chunks_exact(channels).map(|c| {
                    (c.iter().map(|s| i32::from(*s)).sum::<i32>() / channels as i32) as i16
                }),
            );
        }
        // Trim to the requested window.
        let frames = mono.len() as u64;
        let skip = from_frame.saturating_sub(packet_start).min(frames);
        let end = to_frame
            .map(|t| t.saturating_sub(packet_start).min(frames))
            .unwrap_or(frames);
        if skip >= end {
            continue;
        }
        let window = &mono[skip as usize..end as usize];
        out.clear();
        resampler.push(window, &mut out);
        if !out.is_empty() {
            sink(&out)?;
            delivered += out.len() as u64;
        }
    }
    Ok(delivered)
}

/// A RIFF/WAVE file, by its first bytes (the name is not trusted: a meeting's audio may still be the working WAV).
fn is_wav(path: &Utf8Path) -> bool {
    use std::io::Read as _;
    let mut head = [0u8; 12];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok_and(|()| &head[..4] == b"RIFF" && &head[8..] == b"WAVE")
}

fn decode_wav_range(
    path: &Utf8Path,
    from_ms: u64,
    to_ms: Option<u64>,
    mut sink: impl FnMut(&[i16]) -> Result<()>,
) -> Result<u64> {
    let mut reader = hound::WavReader::open(path).map_err(|e| codec_err(path, e))?;
    let spec = reader.spec();
    let rate = u64::from(spec.sample_rate.max(1));
    let channels = usize::from(spec.channels.max(1));
    let total = u64::from(reader.duration());
    let from = (from_ms * rate / 1000).min(total);
    let to = to_ms.map(|t| (t * rate / 1000).min(total)).unwrap_or(total);
    reader.seek(from as u32).map_err(|e| io_err(path, e))?;
    let mut resampler = LinearResampler::new(spec.sample_rate, SAMPLE_RATE);
    let mut delivered = 0u64;
    let mut frame: Vec<i32> = Vec::with_capacity(channels);
    let mut mono: Vec<i16> = Vec::with_capacity(16_384);
    let mut out: Vec<i16> = Vec::new();
    let mut remaining = to.saturating_sub(from);
    let mut samples = reader.samples::<i16>();
    while remaining > 0 {
        mono.clear();
        while mono.len() < 16_000 && remaining > 0 {
            frame.clear();
            for _ in 0..channels {
                match samples.next() {
                    Some(Ok(s)) => frame.push(i32::from(s)),
                    _ => break,
                }
            }
            if frame.len() < channels {
                remaining = 0;
                break;
            }
            mono.push((frame.iter().sum::<i32>() / channels as i32) as i16);
            remaining -= 1;
        }
        out.clear();
        resampler.push(&mono, &mut out);
        if !out.is_empty() {
            sink(&out)?;
            delivered += out.len() as u64;
        }
    }
    Ok(delivered)
}

/// Linear-interpolation resampler; a pass-through when the rates match (the normal case: files are 16 kHz).
struct LinearResampler {
    step: f64,
    pos: f64,
    last: Option<i16>,
    passthrough: bool,
}

impl LinearResampler {
    fn new(from: u32, to: u32) -> Self {
        Self {
            step: f64::from(from.max(1)) / f64::from(to.max(1)),
            pos: 0.0,
            last: None,
            passthrough: from == to,
        }
    }

    fn push(&mut self, input: &[i16], out: &mut Vec<i16>) {
        if self.passthrough {
            out.extend_from_slice(input);
            return;
        }
        if input.is_empty() {
            return;
        }
        // Index -1 is the last sample of the previous block.
        let at = |i: isize, last: Option<i16>| -> f64 {
            if i < 0 {
                f64::from(last.unwrap_or(input[0]))
            } else {
                f64::from(input[(i as usize).min(input.len() - 1)])
            }
        };
        let n = input.len() as f64;
        while self.pos < n {
            let i = self.pos.floor() as isize - 1;
            let frac = self.pos - self.pos.floor();
            let a = at(i, self.last);
            let b = at(i + 1, self.last);
            out.push((a + (b - a) * frac).round().clamp(-32_768.0, 32_767.0) as i16);
            self.pos += self.step;
        }
        self.pos -= n;
        self.last = input.last().copied();
    }
}

/// Frames (at `src_rate`) the file's edit list says to skip before the audio starts; 0 when it has none or cannot
/// be read. Reads `moov › trak › edts › elst` and the track's `mdhd` timescale of an MP4/M4A file.
fn priming_frames(path: &Utf8Path, src_rate: u64) -> u64 {
    fn read_moov(path: &Utf8Path) -> Option<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(path).ok()?;
        let len = f.metadata().ok()?.len();
        let mut pos = 0u64;
        while pos + 8 <= len {
            f.seek(SeekFrom::Start(pos)).ok()?;
            let mut head = [0u8; 16];
            f.read_exact(&mut head[..8]).ok()?;
            let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
            let mut header = 8u64;
            if size == 1 {
                f.read_exact(&mut head[8..16]).ok()?;
                size = u64::from_be_bytes(head[8..16].try_into().ok()?);
                header = 16;
            } else if size == 0 {
                size = len - pos;
            }
            if size < header || pos + size > len {
                return None;
            }
            if &head[4..8] == b"moov" {
                // The index of an hours-long file is a few hundred KB; anything huge is not worth trusting.
                if size - header > 64 * 1024 * 1024 {
                    return None;
                }
                let mut body = vec![0u8; (size - header) as usize];
                f.read_exact(&mut body).ok()?;
                return Some(body);
            }
            pos += size;
        }
        None
    }
    /// Body of the first box called `name` directly inside `data`.
    fn child<'a>(data: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
        let mut pos = 0usize;
        while pos + 8 <= data.len() {
            let size = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
            if size < 8 || pos + size > data.len() {
                return None;
            }
            if &data[pos + 4..pos + 8] == name {
                return Some(&data[pos + 8..pos + size]);
            }
            pos += size;
        }
        None
    }
    fn be32(d: &[u8], at: usize) -> Option<u64> {
        Some(u64::from(u32::from_be_bytes(
            d.get(at..at + 4)?.try_into().ok()?,
        )))
    }
    let find = || -> Option<u64> {
        let moov = read_moov(path)?;
        let trak = child(&moov, b"trak")?;
        let elst = child(child(trak, b"edts")?, b"elst")?;
        let mdhd = child(child(trak, b"mdia")?, b"mdhd")?;
        let timescale = if *mdhd.first()? == 1 {
            be32(mdhd, 20)?
        } else {
            be32(mdhd, 12)?
        };
        let version = *elst.first()?;
        let count = be32(elst, 4)? as usize;
        let entry = if version == 1 { 20 } else { 12 };
        for i in 0..count.min(8) {
            let at = 8 + i * entry;
            // An entry with media time -1 is an empty edit (a gap), not the start of the audio.
            let media_time = if version == 1 {
                i64::from_be_bytes(elst.get(at + 8..at + 16)?.try_into().ok()?)
            } else {
                i64::from(i32::from_be_bytes(
                    elst.get(at + 4..at + 8)?.try_into().ok()?,
                ))
            };
            if media_time >= 0 {
                if timescale == 0 {
                    return None;
                }
                return Some(media_time as u64 * src_rate / timescale);
            }
        }
        None
    };
    // Some versions of `afconvert` (macOS 27) write no edit list and give the encoder delay only in the iTunes
    // gapless tag: `iTunSMPB` holds " 00000000 <priming, hex> <padding, hex> <length, hex> ...", counted in frames
    // of the track's own rate.
    let gapless = || -> Option<u64> {
        let moov = read_moov(path)?;
        let at = moov.windows(8).position(|w| w == b"iTunSMPB")?;
        let rest = moov.get(at + 8..(at + 8 + 96).min(moov.len()))?;
        let text_at = rest.windows(10).position(|w| w == b" 00000000 ")?;
        let hex = rest.get(text_at + 10..text_at + 18)?;
        let priming = u64::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
        let timescale = child(&moov, b"trak")
            .and_then(|trak| child(child(trak, b"mdia")?, b"mdhd"))
            .and_then(|mdhd| {
                if *mdhd.first()? == 1 {
                    be32(mdhd, 20)
                } else {
                    be32(mdhd, 12)
                }
            })
            .filter(|t| *t > 0)
            .unwrap_or(src_rate);
        Some(priming * src_rate / timescale)
    };
    if is_wav(path) {
        return 0;
    }
    // More than a second of priming is not an encoder delay; leave such a file alone.
    find()
        .or_else(gapless)
        .filter(|f| *f <= src_rate)
        .unwrap_or(0)
}

/// Every sample of `[from_ms, to_ms)` as mono 16 kHz.
pub fn decode_samples(path: &Utf8Path, from_ms: u64, to_ms: Option<u64>) -> Result<Vec<i16>> {
    let mut all = Vec::new();
    decode_range(path, from_ms, to_ms, |s| {
        all.extend_from_slice(s);
        Ok(())
    })?;
    Ok(all)
}

/// Length in milliseconds, found by decoding the whole file (so a file that reports a length it cannot deliver does
/// not pass). `None` when the file cannot be read.
pub fn decoded_duration_ms(path: &Utf8Path) -> Option<u64> {
    let n = decode_range(path, 0, None, |_| Ok(())).ok()?;
    Some(n * 1000 / u64::from(SAMPLE_RATE))
}

/// Decodes a kept file back to the 16 kHz mono WAV the processing code works on. Returns its length in ms.
pub fn decode_to_wav(src: &Utf8Path, wav: &Utf8Path) -> Result<u64> {
    let mut writer = WavWriter16k::create(wav)?;
    let n = decode_range(src, 0, None, |s| writer.write(s))?;
    writer.finalize()?;
    Ok(n * 1000 / u64::from(SAMPLE_RATE))
}

/// Mixes two mono buffers sample by sample (the shorter is padded with silence), saturating.
pub fn mix(a: &[i16], b: &[i16]) -> Vec<i16> {
    let n = a.len().max(b.len());
    (0..n)
        .map(|i| {
            let x = i32::from(a.get(i).copied().unwrap_or(0));
            let y = i32::from(b.get(i).copied().unwrap_or(0));
            (x + y).clamp(-32_768, 32_767) as i16
        })
        .collect()
}

/// Which program encodes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Tool {
    Afconvert(Utf8PathBuf),
    Ffmpeg(Utf8PathBuf),
}

/// The encoder found on this machine.
#[derive(Clone, Debug)]
pub struct SystemEncoder {
    tool: Tool,
}

fn find_on_path(name: &str) -> Option<Utf8PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .and_then(|p| Utf8PathBuf::from_path_buf(p).ok())
}

impl SystemEncoder {
    /// `afconvert` on macOS, else `ffmpeg` from `PATH`; `None` when neither exists (audio then stays as WAV).
    pub fn detect() -> Option<Self> {
        let afconvert = Utf8Path::new(AFCONVERT);
        if afconvert.is_file() {
            return Some(Self {
                tool: Tool::Afconvert(afconvert.to_owned()),
            });
        }
        find_on_path("ffmpeg").map(|p| Self {
            tool: Tool::Ffmpeg(p),
        })
    }

    /// Name of the program, for logs.
    pub fn name(&self) -> &str {
        match &self.tool {
            Tool::Afconvert(_) => "afconvert",
            Tool::Ffmpeg(_) => "ffmpeg",
        }
    }

    fn run(mut cmd: Command) -> std::io::Result<()> {
        let out = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()?;
        if out.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let tail: String = stderr
            .trim()
            .chars()
            .rev()
            .take(300)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        Err(std::io::Error::other(format!("{}: {tail}", out.status)))
    }
}

impl AudioEncoder for SystemEncoder {
    fn encode(&self, wav: &Utf8Path, dst: &Utf8Path) -> std::io::Result<()> {
        match &self.tool {
            Tool::Afconvert(bin) => {
                let with_bitrate = |bitrate: bool| {
                    let mut cmd = Command::new(bin);
                    cmd.args(["-f", "m4af", "-d", "aac@16000", "-c", "1"]);
                    if bitrate {
                        cmd.args(["-b", &BITRATE_BPS.to_string()]);
                    }
                    cmd.arg(wav).arg(dst);
                    Self::run(cmd)
                };
                // Some macOS versions refuse an exact bitrate for 16 kHz mono; the encoder's own default for that
                // format is close, so it is the fallback.
                with_bitrate(true).or_else(|first| {
                    let _ = std::fs::remove_file(dst);
                    with_bitrate(false).map_err(|_| first)
                })
            }
            Tool::Ffmpeg(bin) => {
                let mut cmd = Command::new(bin);
                cmd.args(["-nostdin", "-loglevel", "error", "-y", "-i"])
                    .arg(wav)
                    .args(["-vn", "-c:a", "aac", "-ar", "16000", "-ac", "1", "-b:a"])
                    .arg(BITRATE_BPS.to_string())
                    .args(["-f", "ipod"])
                    .arg(dst);
                Self::run(cmd)
            }
        }
    }

    fn duration_ms(&self, encoded: &Utf8Path) -> Option<u64> {
        decoded_duration_ms(encoded)
    }
}

/// Encodes mono 16 kHz samples to an `.m4a` at `dst` through a temporary WAV beside it.
pub fn encode_samples(encoder: &dyn AudioEncoder, samples: &[i16], dst: &Utf8Path) -> Result<()> {
    let wav = dst.with_extension("clip.wav");
    let mut w = WavWriter16k::create(&wav)?;
    w.write(samples)?;
    w.finalize()?;
    let result = encoder.encode(&wav, dst).map_err(|e| io_err(dst, e));
    let _ = std::fs::remove_file(&wav);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f64, hz: f64) -> Vec<i16> {
        let n = (seconds * f64::from(SAMPLE_RATE)) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / f64::from(SAMPLE_RATE);
                ((t * hz * std::f64::consts::TAU).sin() * 12_000.0) as i16
            })
            .collect()
    }

    fn tmp() -> (tempfile::TempDir, Utf8PathBuf) {
        let d = tempfile::tempdir().expect("tmp");
        let p = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        (d, p)
    }

    #[test]
    fn wav_ranges_decode_exactly() {
        let (_d, dir) = tmp();
        let wav = dir.join("a.wav");
        let src = tone(3.0, 440.0);
        let mut w = WavWriter16k::create(&wav).expect("wav");
        w.write(&src).expect("w");
        w.finalize().expect("f");
        assert_eq!(decode_samples(&wav, 0, None).expect("all"), src);
        let mid = decode_samples(&wav, 1000, Some(2500)).expect("mid");
        assert_eq!(mid, src[16_000..40_000]);
        assert_eq!(
            decode_samples(&wav, 2900, Some(9000)).expect("tail").len(),
            1600
        );
        assert_eq!(decoded_duration_ms(&wav), Some(3000));
    }

    #[test]
    fn resampler_halves_and_keeps_length() {
        let mut r = LinearResampler::new(32_000, 16_000);
        let mut out = Vec::new();
        r.push(&vec![100i16; 3200], &mut out);
        r.push(&vec![100i16; 3200], &mut out);
        assert_eq!(out.len(), 3200);
        assert!(out.iter().all(|s| *s == 100));
    }

    #[test]
    fn mix_pads_and_saturates() {
        assert_eq!(mix(&[1, 2, 30_000], &[10, 20_000]), [11, 20_002, 30_000]);
        assert_eq!(mix(&[30_000], &[30_000]), [32_767]);
    }

    /// Real encoder round trip; runs wherever `afconvert` or `ffmpeg` exists and is skipped elsewhere.
    #[test]
    fn encode_then_decode_keeps_length_and_position() {
        let Some(enc) = SystemEncoder::detect() else {
            eprintln!("no encoder on this machine; skipped");
            return;
        };
        let (_d, dir) = tmp();
        // 2 s of silence, 1 s of tone, 2 s of silence: the tone must come back at 2 s.
        let mut src = vec![0i16; 32_000];
        src.extend(tone(1.0, 440.0));
        src.extend(vec![0i16; 32_000]);
        let m4a = dir.join("a.m4a");
        encode_samples(&enc, &src, &m4a).expect("encode");
        let bytes = std::fs::metadata(&m4a).expect("meta").len();
        assert!(bytes < 40_000, "5 s at 24 kbps is about 15 KB, got {bytes}");

        let ms = enc.duration_ms(&m4a).expect("duration");
        assert!(
            ms.abs_diff(5000) <= crate::kept_audio::DURATION_TOLERANCE_MS,
            "{ms} ms"
        );

        let back = decode_samples(&m4a, 0, None).expect("decode");
        let loud =
            |s: &[i16]| s.iter().map(|v| i64::from(*v).abs()).sum::<i64>() / s.len().max(1) as i64;
        // First loud 10 ms block marks where the tone starts.
        let onset = back
            .chunks(160)
            .position(|c| loud(c) > 2000)
            .expect("tone found")
            * 10;
        assert!(
            (1970..=2030).contains(&onset),
            "tone starts at {onset} ms, expected 2000"
        );

        // A seek lands on the same audio as a full decode.
        let clip = decode_samples(&m4a, 2200, Some(2700)).expect("clip");
        assert!(clip.len().abs_diff(8000) <= 16, "{} samples", clip.len());
        assert!(loud(&clip) > 2000, "the clip is inside the tone");
        let quiet = decode_samples(&m4a, 500, Some(1500)).expect("quiet");
        assert!(loud(&quiet) < 200, "the clip is before the tone");

        let wav = dir.join("back.wav");
        let wav_ms = decode_to_wav(&m4a, &wav).expect("to wav");
        assert_eq!(crate::audio::wav_duration_ms(&wav), Some(wav_ms));
    }
}
