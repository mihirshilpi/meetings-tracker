//! `--check` (BACKEND-SPEC 1.4): one JSON line on stdout, exit 0 either way.
//!
//! The Tauri `check_mcp` command spawns `meetings-mcp --check` and parses the single line; anything else (a non-zero
//! exit, no JSON) is shown as "meetings-mcp did not respond". So every failure that can be described is described
//! here as `{"ok":false,...}`.

use camino::Utf8Path;
use mt_core::index::Index;
use mt_core::store::layout::{DB_FILE, MEETING_JSON, MEETINGS_DIR};
use serde::{Deserialize, Serialize};

/// The `--check` line: `{"ok":true,"version":…,"meetings":142,"root":…}` or `{"ok":false,"version":…,"error":…}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckOutput {
    pub ok: bool,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meetings: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl CheckOutput {
    /// A failed check with `error`.
    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            meetings: None,
            root: None,
            error: Some(error.into()),
        }
    }

    /// The single stdout line (no trailing newline).
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            format!(
                r#"{{"ok":false,"version":"{}","error":"cannot serialise check output"}}"#,
                env!("CARGO_PKG_VERSION")
            )
        })
    }
}

/// Opens the index read-only, counts meetings, verifies `meetings_dir` is readable.
///
/// Without `meetings.sqlite` (the app has not indexed yet) the count is the number of meeting folders (folders with a
/// `meeting.json`), since the tools then read folders too. An index that exists but cannot be opened (corrupt, or
/// written by a newer app) fails the check with SQLite's message.
pub fn run_check(root: &Utf8Path) -> CheckOutput {
    let out = check_inner(root);
    match &out {
        Ok(n) => tracing::info!(%root, meetings = n, "check passed"),
        Err(e) => tracing::warn!(%root, error = %e, "check failed"),
    }
    match out {
        Ok(meetings) => CheckOutput {
            ok: true,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            meetings: Some(meetings),
            root: Some(root.to_string()),
            error: None,
        },
        Err(e) => CheckOutput::failed(e),
    }
}

fn check_inner(root: &Utf8Path) -> Result<u64, String> {
    if !root.is_dir() {
        return Err(format!("storage folder {root} does not exist"));
    }
    let meetings_dir = root.join(MEETINGS_DIR);
    let entries = match meetings_dir.read_dir_utf8() {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("no meetings folder in {root}"));
        }
        Err(e) => return Err(format!("cannot read {meetings_dir}: {e}")),
    };
    let db = root.join(DB_FILE);
    if db.is_file() {
        let index = Index::open_ro(&db).map_err(|e| format!("cannot open {db}: {e}"))?;
        let (count, _bytes) = index
            .count_and_bytes()
            .map_err(|e| format!("cannot read {db}: {e}"))?;
        return Ok(count);
    }
    let folders = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            mt_core::ids::MeetingId::parse(e.file_name()).is_ok_and(|id| !id.is_test())
                && e.path().join(MEETING_JSON).is_file()
        })
        .count();
    Ok(u64::try_from(folders).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;
    use mt_core::fixture_builder::build_fixture_root;

    fn temp() -> (tempfile::TempDir, Utf8PathBuf) {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8Path::from_path(d.path()).expect("utf8").to_owned();
        (d, root)
    }

    #[test]
    fn good_root_counts_meetings() {
        let (_d, root) = temp();
        build_fixture_root(&root).expect("fixture");
        let out = run_check(&root);
        assert_eq!(
            out,
            CheckOutput {
                ok: true,
                version: env!("CARGO_PKG_VERSION").into(),
                meetings: Some(1),
                root: Some(root.to_string()),
                error: None,
            }
        );
        let line = out.to_line();
        assert!(!line.contains('\n'));
        let v: serde_json::Value = serde_json::from_str(&line).expect("json");
        assert_eq!(v["ok"], true);
        assert_eq!(v["meetings"], 1);
        assert!(v.get("error").is_none());
    }

    #[test]
    fn missing_index_counts_folders() {
        let (_d, root) = temp();
        build_fixture_root(&root).expect("fixture");
        std::fs::remove_file(root.join(DB_FILE)).expect("rm db");
        std::fs::create_dir_all(root.join(MEETINGS_DIR).join("not-a-meeting")).expect("mkdir");
        let out = run_check(&root);
        assert!(out.ok, "{out:?}");
        assert_eq!(out.meetings, Some(1));
    }

    #[test]
    fn missing_root_or_meetings_dir_fails() {
        let (_d, root) = temp();
        let out = run_check(&root.join("nope"));
        assert!(!out.ok);
        assert!(
            out.error
                .as_deref()
                .is_some_and(|e| e.contains("does not exist")),
            "{out:?}"
        );
        assert_eq!(out.meetings, None);
        let v: serde_json::Value = serde_json::from_str(&out.to_line()).expect("json");
        assert_eq!(v["ok"], false);
        assert!(v.get("meetings").is_none() && v.get("root").is_none());

        let out = run_check(&root);
        assert!(!out.ok);
        assert!(
            out.error
                .as_deref()
                .is_some_and(|e| e.contains("no meetings folder")),
            "{out:?}"
        );
    }

    #[test]
    fn corrupt_index_fails() {
        let (_d, root) = temp();
        build_fixture_root(&root).expect("fixture");
        std::fs::write(root.join(DB_FILE), b"this is not a database").expect("write");
        let out = run_check(&root);
        assert!(!out.ok);
        assert!(
            out.error
                .as_deref()
                .is_some_and(|e| e.contains("meetings.sqlite")),
            "{out:?}"
        );
    }
}
