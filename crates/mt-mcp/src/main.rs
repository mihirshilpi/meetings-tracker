//! `meetings-mcp`: read-only MCP server over stdio for Meetings Tracker (BACKEND-SPEC 1.4).
//!
//! Startup: `root = --root | $MT_STORAGE_ROOT | Settings::load_or_default(AppPaths::discover()).storage_location`.
//! Logging goes to stderr (stdout is the wire) and to `meetings-mcp.<date>.log`.

mod catalog;
mod check;
mod extra;
mod images;
mod paging;
mod prompts;
mod resources;
mod server;
mod text;
mod tools;
mod watcher;

#[cfg(test)]
mod tests_extended;

use std::process::ExitCode;

use camino::Utf8PathBuf;
use mt_core::paths::AppPaths;
use mt_core::settings::Settings;

/// Usage text for `--help` and argument errors.
pub const USAGE: &str = "\
meetings-mcp — read-only MCP server (stdio) for meetings recorded by Meetings Tracker

USAGE:
    meetings-mcp [--root <dir>]            serve MCP on stdin/stdout
    meetings-mcp [--root <dir>] --check    print one JSON status line and exit
    meetings-mcp --version | --help

OPTIONS:
    --root <dir>   storage folder holding meetings/ and meetings.sqlite
                   (default: $MT_STORAGE_ROOT, else the app's storage location setting)
    --check        verify the storage folder and index, print {\"ok\":…} and exit 0
    -V, --version  print the version
    -h, --help     print this help";

/// Exit code for a command-line usage error.
pub const EXIT_USAGE: u8 = 2;

/// `[--root <dir>] [--check] [--version]`
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Args {
    pub root: Option<Utf8PathBuf>,
    pub check: bool,
    pub version: bool,
    /// `--help` / `-h`.
    pub help: bool,
}

impl Args {
    /// Parses the arguments after the program name. `--root` takes a value (`--root <dir>` or `--root=<dir>`);
    /// unknown arguments, a repeated or empty `--root` are errors.
    pub fn parse(argv: impl Iterator<Item = String>) -> anyhow::Result<Args> {
        let mut args = Args::default();
        let mut argv = argv;
        while let Some(arg) = argv.next() {
            let root_value = match arg.as_str() {
                "--check" => {
                    args.check = true;
                    continue;
                }
                "--version" | "-V" => {
                    args.version = true;
                    continue;
                }
                "--help" | "-h" => {
                    args.help = true;
                    continue;
                }
                "--root" => argv
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--root needs a folder"))?,
                other => match other.strip_prefix("--root=") {
                    Some(v) => v.to_owned(),
                    None => anyhow::bail!("unknown argument {other:?}"),
                },
            };
            if root_value.trim().is_empty() {
                anyhow::bail!("--root needs a folder");
            }
            if args.root.is_some() {
                anyhow::bail!("--root given more than once");
            }
            args.root = Some(Utf8PathBuf::from(root_value));
        }
        Ok(args)
    }
}

pub const ENV_STORAGE_ROOT: &str = "MT_STORAGE_ROOT";

/// `~/x` → `$HOME/x` (shells do this, but MCP client configs pass arguments verbatim).
fn expand_home(path: Utf8PathBuf) -> Utf8PathBuf {
    let Some(rest) = path.as_str().strip_prefix("~/") else {
        return path;
    };
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() => Utf8PathBuf::from(home).join(rest),
        _ => path,
    }
}

/// Resolves the storage root per BACKEND-SPEC 1.4.
pub fn resolve_root(args: &Args) -> anyhow::Result<Utf8PathBuf> {
    if let Some(root) = &args.root {
        return Ok(expand_home(root.clone()));
    }
    if let Ok(env) = std::env::var(ENV_STORAGE_ROOT)
        && !env.trim().is_empty()
    {
        return Ok(expand_home(Utf8PathBuf::from(env.trim())));
    }
    let paths = AppPaths::discover()?;
    let settings = Settings::load_or_default(&paths)?;
    let location = settings.storage_location.trim();
    if location.is_empty() {
        Ok(paths.support_dir)
    } else {
        Ok(expand_home(Utf8PathBuf::from(location)))
    }
}

/// stderr + daily log file in the app's logs dir; stderr only when the logs dir cannot be used. Stdout is never
/// written by logging (it is the MCP wire).
fn init_logging() -> Option<impl Drop> {
    let file_logging = AppPaths::discover()
        .map_err(|e| e.to_string())
        .and_then(|p| {
            mt_core::logging::init_logging(&p.logs_dir, "meetings-mcp", true)
                .map_err(|e| e.to_string())
        });
    match file_logging {
        Ok(guard) => Some(guard),
        Err(e) => {
            let filter =
                tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                    tracing_subscriber::EnvFilter::new(mt_core::logging::DEFAULT_FILTER)
                });
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .try_init();
            tracing::warn!(error = %e, "file logging unavailable; logging to stderr only");
            None
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("meetings-mcp: {e}\n\n{USAGE}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    if args.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if args.version {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let _log_guard = init_logging();
    let root = resolve_root(&args);
    if args.check {
        let out = match &root {
            Ok(root) => check::run_check(root),
            Err(e) => check::CheckOutput::failed(format!("cannot resolve the storage folder: {e}")),
        };
        println!("{}", out.to_line());
        return ExitCode::SUCCESS;
    }
    let root = match root {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "cannot resolve the storage folder");
            eprintln!("meetings-mcp: cannot resolve the storage folder: {e}");
            return ExitCode::FAILURE;
        }
    };
    match server::serve_stdio(root).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "meetings-mcp failed");
            eprintln!("meetings-mcp: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(v: &[&str]) -> anyhow::Result<Args> {
        Args::parse(v.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_flags_and_root() {
        assert_eq!(parse(&[]).expect("empty"), Args::default());
        let a = parse(&["--root", "/tmp/x", "--check"]).expect("root");
        assert_eq!(a.root.as_deref().map(|p| p.as_str()), Some("/tmp/x"));
        assert!(a.check && !a.version);
        let a = parse(&["--root=/a b", "-V"]).expect("eq form");
        assert_eq!(a.root.as_deref().map(|p| p.as_str()), Some("/a b"));
        assert!(a.version);
        assert!(parse(&["--help"]).expect("help").help);
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(parse(&["--root"]).is_err());
        assert!(parse(&["--root="]).is_err());
        assert!(parse(&["--root", "a", "--root", "b"]).is_err());
        assert!(parse(&["--frobnicate"]).is_err());
        assert!(parse(&["serve"]).is_err());
    }

    #[test]
    fn explicit_root_wins_and_home_expands() {
        let a = Args {
            root: Some("/explicit".into()),
            ..Default::default()
        };
        assert_eq!(resolve_root(&a).expect("root").as_str(), "/explicit");
        if let Ok(home) = std::env::var("HOME") {
            let a = Args {
                root: Some("~/meetings".into()),
                ..Default::default()
            };
            assert_eq!(
                resolve_root(&a).expect("root"),
                Utf8PathBuf::from(home).join("meetings")
            );
        }
    }
}
