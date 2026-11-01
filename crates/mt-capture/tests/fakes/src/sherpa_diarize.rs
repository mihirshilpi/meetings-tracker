//! Fake `sherpa-onnx-diarize` (BACKEND-SPEC 7.1): prints `start -- end speaker_NN` lines from `--script` (or derives
//! alternating speakers from the wav length), `progress NN%` on stderr; `--exit-code`, `--hang`.
//!
//! Output order follows the real binary (research/sherpa-onnx.md 2): a config dump and `Started` on stdout,
//! `progress NN.NN%` lines on stderr (ten steps, 200 ms each, scaled), then the segment lines on stdout and the
//! timing summary on stderr. `--script=<file>` prints the file's segment lines verbatim (other lines are skipped).
//! Without a script, 5 s turns alternate between `speaker_00` and `speaker_01` over the wav's duration. A non-zero
//! `--exit-code` prints no segments; `--hang` stays alive after `Started` until killed. The real argv (6.2) is
//! accepted; the last positional argument is the wav.

#[path = "common.rs"]
mod common;

use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context;

/// Flags that take a separate value when written as `--flag value`.
const VALUE_FLAGS: &[&str] = &["script", "exit-code"];

/// Length of a derived speaker turn.
const TURN_S: f64 = 5.0;

fn is_segment_line(line: &str) -> bool {
    let parts: Vec<&str> = line.split_whitespace().collect();
    parts.len() >= 4
        && parts[0].parse::<f64>().is_ok()
        && parts[1] == "--"
        && parts[2].parse::<f64>().is_ok()
        && parts[3].starts_with("speaker_")
}

fn derived_segments(wav: &str) -> anyhow::Result<Vec<String>> {
    let reader = hound::WavReader::open(wav).with_context(|| format!("open {wav}"))?;
    let spec = reader.spec();
    let frames = reader.duration();
    let seconds = f64::from(frames) / f64::from(spec.sample_rate.max(1));
    let mut out = Vec::new();
    let mut t = 0.0;
    let mut speaker = 0;
    while t < seconds {
        let end = (t + TURN_S - 0.5).min(seconds);
        if end - t >= 0.2 {
            out.push(format!("{t:.3} -- {end:.3} speaker_{speaker:02}"));
        }
        t += TURN_S;
        speaker = 1 - speaker;
    }
    Ok(out)
}

fn main() -> anyhow::Result<ExitCode> {
    let args = common::LenientArgs::from_env(VALUE_FLAGS);
    common::install_signal_handlers(false)?;
    let exit_code: i32 = args.parsed("exit-code")?.unwrap_or(0);
    let wav = args.positional.last().cloned();
    println!(
        "OfflineSpeakerDiarizationConfig(segmentation=OfflineSpeakerSegmentationModelConfig(pyannote=OfflineSpeakerSegmentationPyannoteModelConfig(model=\"{}\")), embedding=SpeakerEmbeddingExtractorConfig(model=\"{}\"), clustering=FastClusteringConfig(num_clusters={}, threshold={}), min_duration_on={}, min_duration_off={})",
        args.value("segmentation.pyannote-model").unwrap_or(""),
        args.value("embedding.model").unwrap_or(""),
        args.value("clustering.num-clusters").unwrap_or("-1"),
        args.value("clustering.cluster-threshold").unwrap_or("0.5"),
        args.value("min-duration-on").unwrap_or("0.3"),
        args.value("min-duration-off").unwrap_or("0.5"),
    );
    println!("Started");
    if args.flag("hang") {
        while common::sleep_interruptible(Duration::from_millis(100)) {}
        return Ok(ExitCode::SUCCESS);
    }
    for i in 1..=10 {
        if !common::sleep_interruptible(common::scaled(200)) {
            return Ok(ExitCode::SUCCESS);
        }
        common::err_line(&format!("progress {:.2}%", f64::from(i) * 10.0));
    }
    if exit_code != 0 {
        common::err_line("fake diarization failure");
        return Ok(ExitCode::from(
            u8::try_from(exit_code.clamp(1, 255)).unwrap_or(1),
        ));
    }
    let segments = match (args.value("script"), &wav) {
        (Some(script), _) => std::fs::read_to_string(script)
            .with_context(|| format!("read {script}"))?
            .lines()
            .map(str::trim)
            .filter(|l| is_segment_line(l))
            .map(str::to_owned)
            .collect(),
        (None, Some(wav)) => derived_segments(wav)?,
        (None, None) => {
            common::err_line("Usage: sherpa-onnx-offline-speaker-diarization [options] <wav>");
            return Ok(ExitCode::from(1));
        }
    };
    for s in &segments {
        if !common::out_line(s) {
            break;
        }
    }
    common::err_line("Duration : 0.000 s");
    common::err_line("Elapsed seconds: 0.100 s");
    common::err_line("Real time factor (RTF): 0.001");
    Ok(ExitCode::SUCCESS)
}
