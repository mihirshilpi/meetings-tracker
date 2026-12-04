//! Live feed settings, kept in their own file (`<support>/live/config.json`, mode 0600) because it holds the token.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

pub const DEFAULT_PORT: u16 = 47821;
pub const CONFIG_FILE: &str = "config.json";
pub const ENDPOINT_FILE: &str = "endpoint.json";
pub const FEED_FILE: &str = "feed.jsonl";
const TOKEN_BYTES: usize = 24;
const TOKEN_PREFIX: &str = "mt_";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveConfig {
    /// Master switch. Off: nothing listens, nothing is written, nothing is kept in memory.
    pub enabled: bool,
    /// Loopback port for HTTP, SSE and WebSocket.
    pub port: u16,
    /// Shared secret every request must carry.
    pub token: String,
    /// Send words as they are recognised, before the segment is final.
    pub include_partials: bool,
    /// Also append durable events to `<support>/live/feed.jsonl`.
    pub jsonl: bool,
    /// POST batches of durable events to this URL.
    pub webhook_url: Option<String>,
    /// Let agents show cards.
    pub cards: bool,
    /// Ask macOS to leave the card panel out of screen sharing and recordings.
    pub hide_cards_from_capture: bool,
}

impl Default for LiveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            token: String::new(),
            include_partials: true,
            jsonl: true,
            webhook_url: None,
            cards: true,
            hide_cards_from_capture: true,
        }
    }
}

/// A fresh random token (`mt_` + 48 hex characters).
pub fn new_token() -> String {
    let mut buf = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut buf).expect("the operating system's random source is unavailable");
    let mut s = String::with_capacity(TOKEN_PREFIX.len() + TOKEN_BYTES * 2);
    s.push_str(TOKEN_PREFIX);
    for b in buf {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

impl LiveConfig {
    /// Normalises and checks. Port 0 (pick any) is accepted for tests only via `allow_any_port`.
    pub fn validated(mut self, allow_any_port: bool) -> Result<Self> {
        if self.port < 1024 && !(allow_any_port && self.port == 0) {
            return Err(Error::Invalid("port must be between 1024 and 65535".into()));
        }
        self.webhook_url = self
            .webhook_url
            .map(|u| u.trim().to_owned())
            .filter(|u| !u.is_empty());
        if let Some(u) = &self.webhook_url {
            let ok = reqwest::Url::parse(u)
                .map(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
                .unwrap_or(false);
            if !ok {
                return Err(Error::Invalid(
                    "webhook address must start with http:// or https://".into(),
                ));
            }
        }
        if self.token.len() < 16
            || !self.token.is_ascii()
            || self.token.contains(char::is_whitespace)
        {
            self.token = new_token();
        }
        Ok(self)
    }

    /// Reads the file; a missing or unreadable one gives the defaults (with a new token).
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(CONFIG_FILE);
        let cfg = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<LiveConfig>(&bytes).unwrap_or_else(|e| {
                tracing::warn!(path = %path.display(), error = %e, "live feed: settings unreadable, using defaults");
                LiveConfig::default()
            }),
            Err(_) => LiveConfig::default(),
        };
        cfg.clone().validated(true).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "live feed: saved settings invalid, using defaults");
            LiveConfig {
                token: cfg.token,
                ..LiveConfig::default()
            }
            .validated(true)
            .expect("defaults are valid")
        })
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        write_private(
            &dir.join(CONFIG_FILE),
            &serde_json::to_vec_pretty(self).unwrap_or_default(),
        )
    }
}

/// Creates `dir` (0700) if needed.
pub fn ensure_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Opens `path` for writing with mode 0600 from the first byte.
pub fn open_private(path: &Path, truncate: bool) -> Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).write(true);
    if truncate {
        o.truncate(true);
    } else {
        o.append(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let f = o.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(f)
}

/// Writes through a temporary file and a rename, mode 0600.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        ensure_dir(dir)?;
    }
    let tmp: PathBuf = path.with_extension("tmp");
    {
        let mut f = open_private(&tmp, true)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_long_and_differ() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 3 + 48);
        assert_ne!(a, b);
    }

    #[test]
    fn load_makes_a_token_and_save_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = LiveConfig::load(dir.path());
        assert!(!cfg.enabled);
        assert!(cfg.token.starts_with("mt_"));
        cfg.save(dir.path()).unwrap();
        assert_eq!(LiveConfig::load(dir.path()), cfg);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(CONFIG_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn validation() {
        let base = LiveConfig {
            token: new_token(),
            ..LiveConfig::default()
        };
        assert!(
            LiveConfig {
                port: 80,
                ..base.clone()
            }
            .validated(false)
            .is_err()
        );
        assert!(
            LiveConfig {
                port: 0,
                ..base.clone()
            }
            .validated(false)
            .is_err()
        );
        assert!(
            LiveConfig {
                port: 0,
                ..base.clone()
            }
            .validated(true)
            .is_ok()
        );
        assert!(
            LiveConfig {
                webhook_url: Some("ftp://x".into()),
                ..base.clone()
            }
            .validated(false)
            .is_err()
        );
        let c = LiveConfig {
            webhook_url: Some("  ".into()),
            ..base.clone()
        }
        .validated(false)
        .unwrap();
        assert_eq!(c.webhook_url, None);
        let c = LiveConfig {
            token: "short".into(),
            ..base
        }
        .validated(false)
        .unwrap();
        assert!(c.token.len() > 40);
    }
}
