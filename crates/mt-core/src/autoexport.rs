//! Automatic export of a finished meeting to a folder the user chose (an Obsidian vault, a synced folder), and the
//! "meeting ended" hook: a shell command and/or an HTTP POST that tells other tools a meeting is ready.
//!
//! The export of a meeting is remembered in `.export.json` in its folder, so exporting again after an edit, a
//! rename or a re-run overwrites the same files (or moves them when the name changed) instead of adding copies.
//! Nothing here can fail a meeting: callers log the error and carry on.

use std::io::Write as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Local, TimeZone, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::export::sanitise_file_stem;
use crate::ids::MeetingId;
use crate::ipc::App;
use crate::store::LoadedMeeting;
use crate::store::atomic::{atomic_write, io_err, read_json_opt};
use crate::store::frames::FrameEntry;
use crate::store::layout::{EXPORT_STATE_JSON, FRAMES_DIR, TRANSCRIPT_MD};
use crate::store::marks::Mark;
use crate::store::meeting_json::MeetingJson;
use crate::store::speakers::SpeakerRecord;
use crate::store::transcript::TranscriptLine;
use crate::{Error, Result};

/// What gets written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    #[default]
    Markdown,
    Json,
    Both,
}

impl ExportFormat {
    fn markdown(self) -> bool {
        matches!(self, Self::Markdown | Self::Both)
    }
    fn json(self) -> bool {
        matches!(self, Self::Json | Self::Both)
    }
}

/// Default file name template.
pub const DEFAULT_TEMPLATE: &str = "{date} {title}";

/// Where and how to export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportConfig {
    pub dir: Utf8PathBuf,
    pub format: ExportFormat,
    /// File name template without extension; `/` makes subfolders. See [`render_template`].
    pub template: String,
    /// Copy snapshot images next to the Markdown file.
    pub frames: bool,
}

/// `.export.json`: where this meeting was last exported, and whether its hook has fired.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames_dir: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported_at: Option<DateTime<Utc>>,
    /// Set the first time the meeting-ended hook ran for this meeting; it never fires twice on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_fired_at: Option<DateTime<Utc>>,
}

impl ExportState {
    /// Reads the state; missing or unreadable is the default.
    pub fn load(meeting_dir: &Utf8Path) -> Self {
        read_json_opt(&meeting_dir.join(EXPORT_STATE_JSON))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// Writes the state.
    pub fn save(&self, meeting_dir: &Utf8Path) -> Result<()> {
        crate::store::atomic::atomic_write_json(&meeting_dir.join(EXPORT_STATE_JSON), self)
    }
}

/// Expands a file name template to a relative path (no extension).
///
/// Tokens: `{date}` (`2026-12-03`), `{time}` (`1405`), `{title}`, `{id}`, `{app}`; `{date:FORMAT}` and
/// `{time:FORMAT}` take a strftime format (`{date:%Y}/{date:%m}`). Times are in `tz`. `/` separates folders; every
/// component is made safe for a file name, and `.`/`..`/empty components are dropped, so a template can never
/// leave the export folder. An empty result falls back to [`DEFAULT_TEMPLATE`].
pub fn render_template<Tz: TimeZone>(template: &str, meeting: &MeetingJson, tz: &Tz) -> Utf8PathBuf
where
    Tz::Offset: std::fmt::Display,
{
    let local = meeting.started_at.with_timezone(tz);
    let title = meeting.title.as_deref().unwrap_or("Untitled meeting");
    let app = match meeting.app {
        App::Teams => "Teams",
        App::Manual => "Manual",
        App::Zoom => "Zoom",
        App::Meet => "Meet",
        App::Slack => "Slack",
    };
    let fmt = |f: &str| {
        // An invalid strftime string must not panic the export: fall back to the token text.
        let mut s = String::new();
        match std::fmt::write(&mut s, format_args!("{}", local.format(f))) {
            Ok(()) => s,
            Err(_) => f.to_owned(),
        }
    };
    let expand = |component: &str| {
        let mut out = String::new();
        let mut rest = component;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let Some(close) = rest[open..].find('}') else {
                break;
            };
            let token = &rest[open + 1..open + close];
            let (name, arg) = token
                .split_once(':')
                .map_or((token, None), |(n, a)| (n, Some(a)));
            match name {
                "date" => out.push_str(&fmt(arg.unwrap_or("%Y-%m-%d"))),
                "time" => out.push_str(&fmt(arg.unwrap_or("%H%M"))),
                // A title must not add folders of its own.
                "title" => out.push_str(&title.replace('/', " ")),
                "id" => out.push_str(meeting.id.as_str()),
                "app" => out.push_str(app),
                _ => {
                    out.push('{');
                    out.push_str(token);
                    out.push('}');
                }
            }
            rest = &rest[open + close + 1..];
        }
        out.push_str(rest);
        out
    };
    let render = |t: &str| -> Utf8PathBuf {
        t.split('/')
            .map(&expand)
            .map(|c| c.replace(['{', '}'], " "))
            .filter(|c| !c.trim().is_empty() && c.trim().chars().any(|ch| ch != '.'))
            .map(|c| sanitise_file_stem(&c))
            .collect()
    };
    let path = render(template);
    if path.as_str().is_empty() {
        render(DEFAULT_TEMPLATE)
    } else {
        path
    }
}

/// The JSON export: one self-contained file per meeting.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct MeetingExport {
    /// 1
    pub schema_version: u32,
    pub id: MeetingId,
    pub title: Option<String>,
    pub app: App,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: u64,
    pub participants: Vec<String>,
    pub speakers: Vec<SpeakerRecord>,
    /// Lines in order; `speaker` is the display name, `asr_text` the recogniser's wording where the text was
    /// corrected.
    pub segments: Vec<TranscriptLine>,
    pub marks: Vec<Mark>,
    pub frames: Vec<FrameEntry>,
}

impl MeetingExport {
    /// The export of `loaded` as it stands.
    pub fn of(loaded: &LoadedMeeting) -> Self {
        let mut segments = loaded.lines.clone();
        for l in &mut segments {
            l.speaker = Some(loaded.speakers.display_name(&l.speaker_key));
        }
        Self {
            schema_version: 1,
            id: loaded.id.clone(),
            title: loaded.meeting.title.clone(),
            app: loaded.meeting.app,
            started_at: loaded.meeting.started_at,
            ended_at: loaded.meeting.ended_at,
            duration_ms: loaded.meeting.duration_ms,
            participants: loaded.meeting.participants.clone(),
            speakers: loaded.speakers.records().to_vec(),
            segments,
            marks: loaded.marks.clone(),
            frames: loaded.frames.frames.clone(),
        }
    }
}

/// What an export wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exported {
    pub markdown: Option<Utf8PathBuf>,
    pub json: Option<Utf8PathBuf>,
}

fn remove_quietly(path: &Utf8Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            tracing::warn!(%path, error = %e, "auto-export: could not remove the previous file")
        }
    }
}

/// A free path for `wanted`: itself when nothing is there or it is this meeting's own previous export, else
/// `name (2)`, `name (3)`…
fn claim(wanted: &Utf8Path, previous: Option<&Utf8Path>) -> Utf8PathBuf {
    if previous == Some(wanted) {
        wanted.to_owned()
    } else {
        crate::export::dedupe_path(wanted)
    }
}

/// Writes the meeting to `cfg.dir` and records where in `.export.json`. A previous export of the same meeting under
/// another name (the title changed, the template changed) is removed. Files of other meetings are never
/// overwritten.
pub fn export_meeting<Tz: TimeZone>(
    loaded: &LoadedMeeting,
    cfg: &ExportConfig,
    tz: &Tz,
) -> Result<Exported>
where
    Tz::Offset: std::fmt::Display,
{
    if cfg.dir.as_str().trim().is_empty() {
        return Err(Error::Settings("auto-export: no folder is set".into()));
    }
    let mut state = ExportState::load(&loaded.dir);
    let rel = render_template(&cfg.template, &loaded.meeting, tz);
    let base = cfg.dir.join(&rel);
    let parent = base.parent().unwrap_or(&cfg.dir).to_owned();
    std::fs::create_dir_all(&parent).map_err(|e| io_err(&parent, e))?;
    let with_ext = |ext: &str| Utf8PathBuf::from(format!("{base}.{ext}"));

    // Markdown first: its final stem (after any " (2)") names the JSON file and the frames folder too.
    let md_path = cfg
        .format
        .markdown()
        .then(|| claim(&with_ext("md"), state.markdown.as_deref()));
    let stem_base = md_path
        .as_ref()
        .map(|p| p.with_extension(""))
        .unwrap_or_else(|| base.clone());
    let json_path = cfg.format.json().then(|| {
        claim(
            &Utf8PathBuf::from(format!("{stem_base}.json")),
            state.json.as_deref(),
        )
    });
    let want_frames = cfg.frames && md_path.is_some() && !loaded.frames.is_empty();
    let frames_dir = want_frames.then(|| Utf8PathBuf::from(format!("{stem_base} frames")));

    // Drop what the previous export left under other names.
    for (old, new) in [(&state.markdown, &md_path), (&state.json, &json_path)] {
        if let Some(old) = old
            && Some(old) != new.as_ref()
        {
            remove_quietly(old);
        }
    }
    if let Some(old) = &state.frames_dir
        && Some(old) != frames_dir.as_ref()
        && old.file_name().is_some_and(|n| n.ends_with(" frames"))
        && let Err(e) = std::fs::remove_dir_all(old)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %old, error = %e, "auto-export: could not remove the previous frames folder");
    }

    if let Some(dest) = &frames_dir {
        std::fs::create_dir_all(dest).map_err(|e| io_err(dest, e))?;
        let src = loaded.dir.join(FRAMES_DIR);
        for f in &loaded.frames.frames {
            let (from, to) = (src.join(&f.file), dest.join(&f.file));
            let same_size = match (std::fs::metadata(&from), std::fs::metadata(&to)) {
                (Ok(a), Ok(b)) => a.len() == b.len(),
                _ => false,
            };
            if !same_size {
                std::fs::copy(&from, &to).map_err(|e| io_err(&from, e))?;
            }
        }
    }
    if let Some(path) = &md_path {
        let source = loaded.dir.join(TRANSCRIPT_MD);
        let markdown = std::fs::read_to_string(&source).map_err(|e| io_err(&source, e))?;
        let markdown = match &frames_dir {
            Some(d) => markdown.replace(
                &format!("]({FRAMES_DIR}/"),
                &format!(
                    "]({}/",
                    d.file_name().unwrap_or("frames").replace(' ', "%20")
                ),
            ),
            // No images beside the file: point the links at the meeting folder instead of leaving them broken.
            None => markdown.replace(
                &format!("]({FRAMES_DIR}/"),
                &format!(
                    "](file://{}/",
                    loaded.dir.join(FRAMES_DIR).as_str().replace(' ', "%20")
                ),
            ),
        };
        atomic_write(path, markdown.as_bytes())?;
    }
    if let Some(path) = &json_path {
        let mut bytes =
            serde_json::to_vec_pretty(&MeetingExport::of(loaded)).map_err(|e| Error::Json {
                path: path.clone(),
                source: e,
            })?;
        bytes.push(b'\n');
        atomic_write(path, &bytes)?;
    }

    state.markdown = md_path.clone();
    state.json = json_path.clone();
    state.frames_dir = frames_dir;
    state.exported_at = Some(Utc::now());
    state.save(&loaded.dir)?;
    tracing::info!(meeting = %loaded.id, markdown = ?md_path, json = ?json_path, "auto-export written");
    Ok(Exported {
        markdown: md_path,
        json: json_path,
    })
}

/// [`export_meeting`] in the machine's time zone.
pub fn export_meeting_local(loaded: &LoadedMeeting, cfg: &ExportConfig) -> Result<Exported> {
    export_meeting(loaded, cfg, &Local)
}

/// What the meeting-ended hook is told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HookPayload {
    /// "meeting.ended"
    pub event: String,
    pub meeting_id: MeetingId,
    pub title: Option<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: u64,
    pub participants: Vec<String>,
    /// The meeting folder.
    pub meeting_dir: String,
    /// `transcript.md` inside it.
    pub transcript_md: String,
    /// The auto-exported files, when auto-export wrote any.
    pub export_md: Option<String>,
    pub export_json: Option<String>,
}

/// Event name sent to the hook.
pub const HOOK_EVENT: &str = "meeting.ended";

impl HookPayload {
    /// The payload for `loaded` and what was exported for it.
    pub fn new(loaded: &LoadedMeeting, exported: &Exported) -> Self {
        Self {
            event: HOOK_EVENT.to_owned(),
            meeting_id: loaded.id.clone(),
            title: loaded.meeting.title.clone(),
            started_at: loaded.meeting.started_at,
            ended_at: loaded.meeting.ended_at,
            duration_ms: loaded.meeting.duration_ms,
            participants: loaded.meeting.participants.clone(),
            meeting_dir: loaded.dir.to_string(),
            transcript_md: loaded.dir.join(TRANSCRIPT_MD).to_string(),
            export_md: exported.markdown.as_ref().map(ToString::to_string),
            export_json: exported.json.as_ref().map(ToString::to_string),
        }
    }

    /// The environment variables a hook command gets.
    pub fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("MT_EVENT", self.event.clone()),
            ("MT_MEETING_ID", self.meeting_id.to_string()),
            ("MT_MEETING_DIR", self.meeting_dir.clone()),
            ("MT_TRANSCRIPT_MD", self.transcript_md.clone()),
            ("MT_EXPORT_MD", self.export_md.clone().unwrap_or_default()),
            (
                "MT_EXPORT_JSON",
                self.export_json.clone().unwrap_or_default(),
            ),
            ("MT_TITLE", self.title.clone().unwrap_or_default()),
            ("MT_STARTED_AT", self.started_at.to_rfc3339()),
            ("MT_DURATION_MS", self.duration_ms.to_string()),
        ]
    }
}

/// How a hook step ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HookOutcome {
    pub ok: bool,
    /// One line for the log and the Settings test button ("exit 0", "timed out after 60 s", "HTTP 200").
    pub detail: String,
    /// The end of what the command printed (at most 2 000 characters).
    pub output: String,
}

/// Longest a hook command may run.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// Longest one POST attempt may take.
pub const WEBHOOK_TIMEOUT_S: u32 = 10;
const OUTPUT_TAIL_CHARS: usize = 2_000;

fn tail(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    let s = s.trim();
    let skip = s.chars().count().saturating_sub(OUTPUT_TAIL_CHARS);
    s.chars().skip(skip).collect()
}

/// Runs `child` to completion or kills it at `timeout`, feeding `stdin` first. Output is read on threads so a chatty
/// child cannot block on a full pipe.
fn run_with_timeout(mut cmd: Command, stdin: Option<&[u8]>, timeout: Duration) -> HookOutcome {
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    // Its own process group, so a timeout can stop the shell together with whatever it started.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return HookOutcome {
                ok: false,
                detail: format!("could not start: {e}"),
                output: String::new(),
            };
        }
    };
    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // A child that exits without reading closes the pipe: not an error worth reporting.
        let _ = pipe.write_all(bytes);
    }
    let reader = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = std::io::Read::read_to_end(&mut p, &mut buf);
            }
            buf
        })
    };
    let out = reader(child.stdout.take().map(|p| Box::new(p) as _));
    let err = reader(child.stderr.take().map(|p| Box::new(p) as _));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if started.elapsed() >= timeout => {
                #[cfg(unix)]
                if let Ok(pid) = i32::try_from(child.id()) {
                    let _ = nix::sys::signal::killpg(
                        nix::unistd::Pid::from_raw(pid),
                        nix::sys::signal::Signal::SIGKILL,
                    );
                }
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };
    let mut output = out.join().unwrap_or_default();
    output.extend(err.join().unwrap_or_default());
    match status {
        Some(s) => HookOutcome {
            ok: s.success(),
            detail: s
                .code()
                .map_or_else(|| "ended by a signal".to_owned(), |c| format!("exit {c}")),
            output: tail(&output),
        },
        None => HookOutcome {
            ok: false,
            detail: format!("timed out after {} s", timeout.as_secs()),
            output: tail(&output),
        },
    }
}

/// Runs the user's shell command through `/bin/sh -c` with the `MT_*` variables set and the payload as JSON on
/// stdin, from the meeting folder. Blocks for at most `timeout`.
pub fn run_hook_command(command: &str, payload: &HookPayload, timeout: Duration) -> HookOutcome {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(command).envs(payload.env());
    if Utf8Path::new(&payload.meeting_dir).is_dir() {
        cmd.current_dir(&payload.meeting_dir);
    }
    let body = serde_json::to_vec(payload).unwrap_or_default();
    run_with_timeout(cmd, Some(&body), timeout)
}

/// Whether `url` is something the webhook may POST to: http or https with a host.
pub fn valid_webhook_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    rest.is_some_and(|r| {
        let host = r.split(['/', '?', '#']).next().unwrap_or("");
        !host.is_empty() && !url.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

/// POSTs the payload as JSON to `url` with the system `curl` (present on every Mac): 10 s per try, three tries.
/// Blocks until done.
pub fn post_webhook(url: &str, payload: &HookPayload) -> HookOutcome {
    if !valid_webhook_url(url) {
        return HookOutcome {
            ok: false,
            detail: "not an http(s) address".to_owned(),
            output: String::new(),
        };
    }
    let mut cmd = Command::new("curl");
    cmd.args([
        "--silent",
        "--show-error",
        "--fail-with-body",
        "--max-time",
        &WEBHOOK_TIMEOUT_S.to_string(),
        "--retry",
        "2",
        "--retry-connrefused",
        "--request",
        "POST",
        "--header",
        "Content-Type: application/json",
        "--data-binary",
        "@-",
        "--write-out",
        "\nHTTP %{http_code}",
        "--",
        url,
    ]);
    let body = serde_json::to_vec(payload).unwrap_or_default();
    let total = Duration::from_secs(u64::from(WEBHOOK_TIMEOUT_S) * 3 + 10);
    let mut outcome = run_with_timeout(cmd, Some(&body), total);
    if let Some(code) = outcome
        .output
        .lines()
        .rev()
        .find(|l| l.starts_with("HTTP "))
    {
        outcome.detail = code.to_owned();
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_builder::build_fixture_root;
    use crate::paths::AppPaths;
    use crate::store::MeetingStore;

    fn fixture() -> (tempfile::TempDir, MeetingStore, MeetingId, Utf8PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(tmp.path()).unwrap().to_owned();
        let id = build_fixture_root(&root).unwrap();
        let store = MeetingStore::new(AppPaths::for_root(&root));
        let out = root.join("vault");
        (tmp, store, id, out)
    }

    #[test]
    fn templates_expand_and_cannot_escape() {
        let (_tmp, store, id, _) = fixture();
        let m = store.open(&id).unwrap().meeting;
        let utc = Utc;
        assert_eq!(
            render_template(DEFAULT_TEMPLATE, &m, &utc),
            "2026-10-31 Q4 planning sync"
        );
        assert_eq!(
            render_template("{date:%Y}/{date:%m}/{time} {title} [{app}]", &m, &utc),
            "2026/10/1402 Q4 planning sync [Teams]"
        );
        assert_eq!(
            render_template("../../etc/{id}", &m, &utc),
            Utf8PathBuf::from("etc").join(m.id.as_str())
        );
        assert_eq!(
            render_template("  / .. ", &m, &utc),
            "2026-10-31 Q4 planning sync"
        );
        assert_eq!(render_template("{nope} x", &m, &utc), "nope x");
        let mut slashed = m.clone();
        slashed.title = Some("a/b: c".into());
        assert_eq!(render_template("{title}", &slashed, &utc), "a b c");
        let east = chrono::FixedOffset::east_opt(11 * 3600).unwrap();
        assert_eq!(render_template("{date}", &m, &east), "2026-11-01");
    }

    #[test]
    fn export_overwrites_in_place_and_follows_a_rename() {
        let (_tmp, store, id, out) = fixture();
        let cfg = ExportConfig {
            dir: out.clone(),
            format: ExportFormat::Both,
            template: "{date:%Y}/{title}".into(),
            frames: true,
        };
        let loaded = store.open(&id).unwrap();
        let first = export_meeting(&loaded, &cfg, &Utc).unwrap();
        let md = first.markdown.clone().unwrap();
        assert_eq!(md, out.join("2026/Q4 planning sync.md"));
        let json = first.json.clone().unwrap();
        assert_eq!(json, out.join("2026/Q4 planning sync.json"));
        let frames = out.join("2026/Q4 planning sync frames");
        assert_eq!(
            std::fs::read_dir(&frames).unwrap().count(),
            loaded.frames.len()
        );
        let text = std::fs::read_to_string(&md).unwrap();
        assert!(text.contains("](Q4%20planning%20sync%20frames/"), "{text}");
        let parsed: MeetingExport =
            serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
        assert_eq!(parsed.segments.len(), loaded.lines.len());
        assert!(parsed.segments.iter().all(|s| s.speaker.is_some()));

        // Same meeting again: same files, no " (2)".
        assert_eq!(export_meeting(&loaded, &cfg, &Utc).unwrap(), first);
        assert_eq!(std::fs::read_dir(out.join("2026")).unwrap().count(), 3);

        // Another meeting's file with the name we want is never overwritten.
        std::fs::write(out.join("2026/Renamed.md"), "someone else's").unwrap();
        store.set_title(&id, Some("Renamed".into())).unwrap();
        let loaded = store.open(&id).unwrap();
        let second = export_meeting(&loaded, &cfg, &Utc).unwrap();
        assert_eq!(second.markdown.unwrap(), out.join("2026/Renamed (2).md"));
        assert_eq!(second.json.unwrap(), out.join("2026/Renamed (2).json"));
        assert!(!md.exists() && !json.exists() && !frames.exists());
        assert_eq!(
            std::fs::read_to_string(out.join("2026/Renamed.md")).unwrap(),
            "someone else's"
        );

        // Markdown only, no images: the JSON and frames folder go away and links point at the meeting folder.
        let cfg = ExportConfig {
            format: ExportFormat::Markdown,
            frames: false,
            ..cfg
        };
        let third = export_meeting(&loaded, &cfg, &Utc).unwrap();
        assert_eq!(third.json, None);
        assert!(!out.join("2026/Renamed (2).json").exists());
        assert!(!out.join("2026/Renamed (2) frames").exists());
        let text = std::fs::read_to_string(third.markdown.unwrap()).unwrap();
        assert!(text.contains("](file://"), "{text}");
        assert!(ExportState::load(&loaded.dir).exported_at.is_some());
    }

    #[test]
    fn export_needs_a_folder() {
        let (_tmp, store, id, _) = fixture();
        let cfg = ExportConfig {
            dir: Utf8PathBuf::new(),
            format: ExportFormat::Markdown,
            template: DEFAULT_TEMPLATE.into(),
            frames: false,
        };
        assert!(export_meeting(&store.open(&id).unwrap(), &cfg, &Utc).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn hook_command_gets_env_stdin_and_a_timeout() {
        let (_tmp, store, id, out) = fixture();
        let loaded = store.open(&id).unwrap();
        let payload = HookPayload::new(
            &loaded,
            &Exported {
                markdown: Some(out.join("x.md")),
                json: None,
            },
        );
        let ok = run_hook_command(
            r#"echo "$MT_EVENT $MT_MEETING_ID $MT_EXPORT_MD [$MT_EXPORT_JSON] $(pwd)"; cat"#,
            &payload,
            Duration::from_secs(10),
        );
        assert!(ok.ok, "{ok:?}");
        assert_eq!(ok.detail, "exit 0");
        assert!(
            ok.output
                .contains(&format!("meeting.ended {id} {} []", out.join("x.md")))
        );
        assert!(ok.output.contains(r#""event":"meeting.ended""#));

        let failed = run_hook_command("echo oops >&2; exit 3", &payload, Duration::from_secs(10));
        assert_eq!(
            (failed.ok, failed.detail.as_str(), failed.output.as_str()),
            (false, "exit 3", "oops")
        );

        let slow = run_hook_command("sleep 30", &payload, Duration::from_millis(300));
        assert!(!slow.ok);
        assert!(slow.detail.starts_with("timed out"));
    }

    #[test]
    fn webhook_urls() {
        assert!(valid_webhook_url("http://127.0.0.1:8787/hook"));
        assert!(valid_webhook_url("https://example.com"));
        for bad in [
            "",
            "ftp://x",
            "http://",
            "https:///path",
            "http://a b",
            "file:///etc/passwd",
            "-o /tmp/x",
        ] {
            assert!(!valid_webhook_url(bad), "{bad}");
        }
    }
}
