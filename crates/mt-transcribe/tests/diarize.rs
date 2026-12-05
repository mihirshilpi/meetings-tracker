//! `Diarizer` against shell-script stand-ins for `sherpa-onnx-diarize` (BACKEND-SPEC 7.2 `diarize` row): parse of
//! `diarize-10min.txt`, timeout path, non-zero exit ⇒ empty clusters, progress <= 2 Hz, cancellation, wav checks.

use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use mt_core::paths::{
    CAMPPLUS_REL, DIARIZATION_DIR, ModelPaths, PYANNOTE_REL, SIDECAR_SHERPA_DIARIZE, SidecarPaths,
};
use mt_transcribe::diarize::{DiarizeConfig, Diarizer};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn fixture(name: &str) -> Utf8PathBuf {
    Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

struct Env {
    _dir: tempfile::TempDir,
    root: Utf8PathBuf,
    cfg: DiarizeConfig,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
        let models = ModelPaths {
            root: root.join("models"),
        };
        for rel in [PYANNOTE_REL, CAMPPLUS_REL] {
            let p = models.root.join(DIARIZATION_DIR).join(rel);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(&p, b"model").expect("model");
        }
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        let cfg = DiarizeConfig::new(
            models,
            SidecarPaths {
                dir: bin,
                host_suffix: "",
            },
        );
        Self {
            _dir: dir,
            root,
            cfg,
        }
    }

    /// Installs a `sherpa-onnx-diarize` shell script with the given body (argv available as "$@").
    fn script(&self, body: &str) {
        let path = self.cfg.sidecars.dir.join(SIDECAR_SHERPA_DIARIZE);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
    }

    fn wav(&self, secs: u32) -> Utf8PathBuf {
        let p = self.root.join("audio/system.wav");
        write_wav(&p, 16_000, secs);
        p
    }
}

fn write_wav(p: &Utf8Path, rate: u32, secs: u32) {
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(p, spec).expect("wav");
    for i in 0..rate * secs {
        w.write_sample(((i % 64) as i16 - 32) * 100)
            .expect("sample");
    }
    w.finalize().expect("finalize");
}

#[test]
fn parses_the_10_minute_fixture() {
    let text = std::fs::read_to_string(fixture("diarize-10min.txt")).expect("fixture");
    let clusters = Diarizer::parse_stdout(&text);
    let expected = text.lines().filter(|l| l.contains(" -- ")).count();
    assert_eq!(clusters.len(), expected);
    assert!(clusters.len() > 50);
    assert_eq!(clusters[0].start_ms, 31);
    for w in clusters.windows(2) {
        assert!(w[0].start_ms <= w[1].start_ms, "time order");
    }
    assert!(
        clusters
            .iter()
            .all(|c| c.end_ms > c.start_ms && c.end_ms <= 600_000)
    );
    let mut speakers: Vec<&str> = clusters.iter().map(|c| c.speaker.as_str()).collect();
    speakers.sort_unstable();
    speakers.dedup();
    assert_eq!(speakers, vec!["speaker_00", "speaker_01", "speaker_02"]);
}

#[tokio::test]
async fn run_parses_stdout_reports_progress_and_passes_argv() {
    let env = Env::new();
    let argv_log = env.root.join("argv.txt");
    env.script(&format!(
        "echo \"$@\" > '{argv}'\necho 'Started'\n\
         for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do echo \"progress $((i*5))%\" >&2; sleep 0.05; done\n\
         cat '{fx}'\nexit 0",
        argv = argv_log,
        fx = fixture("diarize-10min.txt")
    ));
    let d = Diarizer::new(env.cfg.clone());
    assert!(d.available());
    let wav = env.wav(30);
    let (tx, mut rx) = mpsc::channel(64);
    let began = std::time::Instant::now();
    let out = d
        .run(&wav, tx, CancellationToken::new())
        .await
        .expect("run");
    let took = began.elapsed();
    assert_eq!(out.exit_code, 0);
    assert!(!out.timed_out);
    assert_eq!(out.clusters.len(), 72);
    let progress: Vec<f32> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    // 20 progress lines (about 1 s, longer where `sleep` is slow) must be throttled to <= 2 Hz, plus the first
    // and the final 1.0.
    let allowed = (took.as_secs_f64() * 2.0).ceil() as usize + 2;
    assert!(
        !progress.is_empty() && progress.len() <= allowed && progress.len() < 20,
        "{progress:?} in {took:?}"
    );
    assert_eq!(progress.last().copied(), Some(1.0));
    let argv = std::fs::read_to_string(&argv_log).expect("argv");
    assert!(argv.contains("--segmentation.pyannote-model="));
    assert!(argv.contains("--embedding.model="));
    assert!(argv.contains("--clustering.num-clusters=-1"));
    assert!(argv.contains("--clustering.cluster-threshold=0.55"));
    assert!(argv.contains("--min-duration-on=0.2"));
    assert!(argv.contains("--min-duration-off=0.5"));
    assert!(argv.trim_end().ends_with(wav.as_str()));
}

#[tokio::test]
async fn nonzero_exit_gives_empty_clusters_not_an_error() {
    let env = Env::new();
    env.script("echo '0.0 -- 1.0 speaker_00'\necho 'Failed to load model' >&2\nexit 3");
    let out = Diarizer::new(env.cfg.clone())
        .run(&env.wav(25), mpsc::channel(4).0, CancellationToken::new())
        .await
        .expect("not an error");
    assert_eq!(out.exit_code, 3);
    assert!(out.clusters.is_empty());
    assert!(out.stderr_tail.contains("Failed to load model"));
}

#[tokio::test]
async fn hang_hits_the_timeout() {
    let env = Env::new();
    env.script("echo 'progress 1%' >&2\nexec sleep 1000");
    let started = std::time::Instant::now();
    let out = Diarizer::new(env.cfg.clone())
        .with_timeout(Duration::from_millis(800))
        .run(&env.wav(25), mpsc::channel(4).0, CancellationToken::new())
        .await
        .expect("timeout is an outcome");
    assert!(out.timed_out);
    assert!(out.clusters.is_empty());
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "stopped promptly"
    );
}

#[tokio::test]
async fn cancellation_stops_the_run() {
    let env = Env::new();
    env.script("exec sleep 1000");
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        c2.cancel();
    });
    let e = Diarizer::new(env.cfg.clone())
        .run(&env.wav(25), mpsc::channel(4).0, cancel)
        .await
        .expect_err("cancelled");
    assert!(matches!(e, mt_transcribe::Error::Cancelled));
}

#[tokio::test]
async fn short_or_wrong_wavs() {
    let env = Env::new();
    env.script("exit 0");
    let d = Diarizer::new(env.cfg.clone());
    // Shorter than the 20 s minimum: skipped, empty clusters.
    let out = d
        .run(&env.wav(5), mpsc::channel(4).0, CancellationToken::new())
        .await
        .expect("skip");
    assert!(out.clusters.is_empty() && out.exit_code == 0);
    // Wrong sample rate.
    let p = env.root.join("audio/44k.wav");
    write_wav(&p, 44_100, 1);
    let e = d
        .run(&p, mpsc::channel(4).0, CancellationToken::new())
        .await
        .expect_err("wrong format");
    assert!(matches!(e, mt_transcribe::Error::Diarize(_)));
    // Missing file.
    assert!(
        d.run(
            &env.root.join("nope.wav"),
            mpsc::channel(4).0,
            CancellationToken::new()
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn unfinalised_wav_header_is_repaired_first() {
    let env = Env::new();
    env.script(&format!("cat '{}'", fixture("diarize-10min.txt")));
    let wav = env.wav(25);
    // Simulate a crash: RIFF and data sizes left at 0.
    let mut bytes = std::fs::read(&wav).expect("read");
    bytes[4..8].copy_from_slice(&0u32.to_le_bytes());
    bytes[40..44].copy_from_slice(&0u32.to_le_bytes());
    std::fs::write(&wav, &bytes).expect("write");
    let out = Diarizer::new(env.cfg.clone())
        .run(&wav, mpsc::channel(4).0, CancellationToken::new())
        .await
        .expect("run");
    assert_eq!(out.clusters.len(), 72);
    assert_eq!(
        hound::WavReader::open(&wav).expect("valid").duration(),
        25 * 16_000
    );
}

#[tokio::test]
async fn missing_binary_is_an_error() {
    let env = Env::new();
    let d = Diarizer::new(env.cfg.clone());
    assert!(!d.available());
    let e = d
        .run(&env.wav(25), mpsc::channel(4).0, CancellationToken::new())
        .await
        .expect_err("no binary");
    assert!(matches!(e, mt_transcribe::Error::Diarize(_)), "{e}");
}
