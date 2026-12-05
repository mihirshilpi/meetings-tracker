//! `meetings-mcp`: read-only MCP server for Meetings Tracker over stdio (BACKEND-SPEC 1.4) or loopback HTTP, plus
//! the `token` and `install` helpers. User documentation: docs/MCP.md.
//!
//! Startup: `root = --root | $MT_STORAGE_ROOT | Settings::load_or_default(AppPaths::discover()).storage_location`.
//! Logging goes to stderr (stdout is the wire) and to `meetings-mcp.<date>.log`.

mod catalog;
mod check;
mod extra;
mod http;
mod images;
mod install;
mod live;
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
meetings-mcp — read-only MCP server for meetings recorded by Meetings Tracker

USAGE:
    meetings-mcp [--root <dir>]                     serve MCP on stdin/stdout
    meetings-mcp [--root <dir>] --http [--port <n>] serve MCP over HTTP on 127.0.0.1 (token required)
    meetings-mcp [--root <dir>] --check             print one JSON status line and exit
    meetings-mcp token [--rotate]                   print the HTTP token (create it if needed)
    meetings-mcp install <client> [options]         connect a client to this server
    meetings-mcp --version | --help

OPTIONS:
    --root <dir>          storage folder holding meetings/ and meetings.sqlite
                          (default: $MT_STORAGE_ROOT, else the app's storage location setting)
    --check               verify the storage folder and index, print {\"ok\":…} and exit 0
    --http                serve Streamable HTTP at http://127.0.0.1:<port>/mcp instead of stdio
    --port <n>            port for --http (default 8737; 0 picks a free one)
    --allow-origin <o>    let web pages from this origin call --http (repeatable; default: none)
    -V, --version         print the version
    -h, --help            print this help

INSTALL:
    meetings-mcp install claude-code [--remove] [--dry-run]
        register with Claude Code for every project (runs `claude mcp add --scope user`)
    meetings-mcp install claude-desktop [--output <file.mcpb>] [--no-open]
        build a Claude Desktop extension and open it so Claude Desktop offers to install it
    meetings-mcp install print
        print the settings for any other client (stdio command, JSON snippet, HTTP address)
    --json                print the result of install as one JSON line (used by the app)";

/// Exit code for a command-line usage error.
pub const EXIT_USAGE: u8 = 2;

/// What `install` should set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallTarget {
    ClaudeCode,
    ClaudeDesktop,
    Print,
}

/// A subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `token [--rotate]`
    Token { rotate: bool },
    /// `install <client> …`
    Install {
        target: InstallTarget,
        remove: bool,
        dry_run: bool,
        no_open: bool,
        json: bool,
        output: Option<Utf8PathBuf>,
    },
}

/// The parsed command line.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Args {
    pub root: Option<Utf8PathBuf>,
    pub check: bool,
    pub version: bool,
    /// `--help` / `-h`.
    pub help: bool,
    /// `--http`
    pub http: bool,
    /// `--port <n>`
    pub port: Option<u16>,
    /// `--allow-origin <o>`, repeatable.
    pub allow_origins: Vec<String>,
    pub command: Option<Command>,
}

impl Args {
    /// Parses the arguments after the program name. Options that take a value accept `--opt <v>` and `--opt=<v>`;
    /// unknown arguments, a repeated or empty `--root` and options that do not belong to the command are errors.
    pub fn parse(argv: impl Iterator<Item = String>) -> anyhow::Result<Args> {
        let mut args = Args::default();
        let mut argv = argv.peekable();
        let (mut sub, mut target): (Option<String>, Option<InstallTarget>) = (None, None);
        let (mut rotate, mut remove, mut dry_run, mut no_open, mut json) =
            (false, false, false, false, false);
        let mut output: Option<Utf8PathBuf> = None;
        while let Some(arg) = argv.next() {
            let (name, inline) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n.to_owned(), Some(v.to_owned())),
                _ => (arg.clone(), None),
            };
            let mut value = |what: &str| -> anyhow::Result<String> {
                let v = match inline.clone() {
                    Some(v) => v,
                    None => argv
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("{name} needs {what}"))?,
                };
                if v.trim().is_empty() {
                    anyhow::bail!("{name} needs {what}");
                }
                Ok(v)
            };
            match name.as_str() {
                "--check" => args.check = true,
                "--version" | "-V" => args.version = true,
                "--help" | "-h" => args.help = true,
                "--http" => args.http = true,
                "--rotate" => rotate = true,
                "--remove" => remove = true,
                "--dry-run" => dry_run = true,
                "--no-open" => no_open = true,
                "--json" => json = true,
                "--root" => {
                    let v = value("a folder")?;
                    if args.root.is_some() {
                        anyhow::bail!("--root given more than once");
                    }
                    args.root = Some(Utf8PathBuf::from(v));
                }
                "--port" => {
                    let v = value("a port number")?;
                    args.port = Some(
                        v.parse()
                            .map_err(|_| anyhow::anyhow!("--port: {v:?} is not a port number"))?,
                    );
                }
                "--allow-origin" => args
                    .allow_origins
                    .push(value("an origin like http://localhost:5173")?),
                "--output" => output = Some(Utf8PathBuf::from(value("a file")?)),
                "token" | "install" if sub.is_none() => sub = Some(name.clone()),
                "claude-code" if sub.as_deref() == Some("install") && target.is_none() => {
                    target = Some(InstallTarget::ClaudeCode)
                }
                "claude-desktop" if sub.as_deref() == Some("install") && target.is_none() => {
                    target = Some(InstallTarget::ClaudeDesktop)
                }
                "print" if sub.as_deref() == Some("install") && target.is_none() => {
                    target = Some(InstallTarget::Print)
                }
                other => anyhow::bail!("unknown argument {other:?}"),
            }
        }
        let has_output = output.is_some();
        args.command = match sub.as_deref() {
            Some("token") => Some(Command::Token { rotate }),
            Some("install") => Some(Command::Install {
                target: target.ok_or_else(|| {
                    anyhow::anyhow!("install needs a client: claude-code, claude-desktop or print")
                })?,
                remove,
                dry_run,
                no_open,
                json,
                output,
            }),
            _ => None,
        };
        let is_install = matches!(args.command, Some(Command::Install { .. }));
        let is_token = matches!(args.command, Some(Command::Token { .. }));
        if rotate && !is_token {
            anyhow::bail!("--rotate belongs to `meetings-mcp token`");
        }
        if (remove || dry_run || no_open || json || has_output) && !is_install {
            anyhow::bail!(
                "--remove, --dry-run, --no-open, --json and --output belong to `meetings-mcp install`"
            );
        }
        if (args.port.is_some() || !args.allow_origins.is_empty()) && !args.http && !is_install {
            anyhow::bail!("--port and --allow-origin need --http");
        }
        if args.http && (args.check || is_token) {
            anyhow::bail!("--http cannot be combined with --check or token");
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
    match &args.command {
        Some(Command::Token { rotate }) => return token_command(*rotate),
        Some(Command::Install { .. }) => return install::run(&args),
        None => {}
    }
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
    let served = if args.http {
        serve_http(root, &args).await
    } else {
        server::serve_stdio(root).await
    };
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "meetings-mcp failed");
            eprintln!("meetings-mcp: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The app's support folder, where the HTTP token lives.
pub(crate) fn support_dir() -> anyhow::Result<Utf8PathBuf> {
    Ok(AppPaths::discover()?.support_dir)
}

/// `meetings-mcp token [--rotate]`: prints the token alone on stdout.
fn token_command(rotate: bool) -> ExitCode {
    let token = support_dir()
        .and_then(|dir| Ok(http::load_or_create_token(&http::token_path(&dir), rotate)?));
    match token {
        Ok(token) => {
            println!("{token}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("meetings-mcp: cannot read or create the token: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `--http`: binds, prints where it listens (stderr; the token is never printed here) and serves until stopped.
async fn serve_http(root: Utf8PathBuf, args: &Args) -> anyhow::Result<()> {
    let token_path = http::token_path(&support_dir()?);
    let token = http::load_or_create_token(&token_path, false)
        .map_err(|e| anyhow::anyhow!("cannot read or create {token_path}: {e}"))?;
    let options = http::HttpOptions {
        port: args.port.unwrap_or(http::DEFAULT_PORT),
        allowed_origins: args.allow_origins.clone(),
    };
    let server = server::MeetingsServer::open(root)?;
    let http = http::HttpServer::bind(server.share(), &options, token).await?;
    tracing::info!(url = %http.url(), root = %server.root(), "meetings-mcp serving over HTTP");
    eprintln!(
        "meetings-mcp: serving {} (send \"Authorization: Bearer $(meetings-mcp token)\"; Ctrl-C stops)",
        http.url()
    );
    let cancel = http.cancellation_token();
    let signals = tokio::spawn(async move {
        server::shutdown_signal().await;
        cancel.cancel();
    });
    let result = http.run().await;
    signals.abort();
    result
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
    fn parses_http_token_and_install() {
        let a = parse(&[
            "--http",
            "--port=0",
            "--allow-origin",
            "http://localhost:5173",
        ])
        .expect("http");
        assert!(a.http);
        assert_eq!(a.port, Some(0));
        assert_eq!(a.allow_origins, ["http://localhost:5173"]);
        assert_eq!(
            parse(&["token", "--rotate"]).expect("token").command,
            Some(Command::Token { rotate: true })
        );
        let a = parse(&[
            "install",
            "claude-desktop",
            "--no-open",
            "--output",
            "/tmp/x.mcpb",
            "--json",
        ])
        .expect("install");
        assert_eq!(
            a.command,
            Some(Command::Install {
                target: InstallTarget::ClaudeDesktop,
                remove: false,
                dry_run: false,
                no_open: true,
                json: true,
                output: Some("/tmp/x.mcpb".into()),
            })
        );
        let a = parse(&["install", "claude-code", "--remove", "--root", "/r"]).expect("remove");
        assert!(matches!(
            a.command,
            Some(Command::Install {
                target: InstallTarget::ClaudeCode,
                remove: true,
                ..
            })
        ));
        assert_eq!(a.root.as_deref().map(|p| p.as_str()), Some("/r"));
    }

    #[test]
    fn options_must_belong_to_their_command() {
        assert!(parse(&["install"]).is_err());
        assert!(parse(&["install", "emacs"]).is_err());
        assert!(parse(&["--rotate"]).is_err());
        assert!(parse(&["--port", "1"]).is_err());
        assert!(parse(&["--http", "--port", "seventy"]).is_err());
        assert!(parse(&["--http", "--check"]).is_err());
        assert!(parse(&["--http", "token"]).is_err());
        assert!(parse(&["--dry-run"]).is_err());
        assert!(parse(&["token", "--json"]).is_err());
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
