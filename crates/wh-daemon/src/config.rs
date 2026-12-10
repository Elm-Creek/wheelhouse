use serde::Deserialize;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often the daemon does each of its jobs, and how it judges its peers.
#[derive(Clone, Debug)]
pub struct Timing {
    pub heartbeat: Duration,
    pub sync: Duration,
    pub metrics: Duration,
    pub sessions: Duration,
    /// Width of one metrics rollup window.
    pub rollup: Duration,
    /// A peer whose last heartbeat is older than this is degraded.
    pub late_after: Duration,
    /// A peer whose last heartbeat is older than this is offline.
    pub offline_after: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_secs(5),
            sync: Duration::from_secs(2),
            metrics: Duration::from_secs(10),
            sessions: Duration::from_secs(2),
            rollup: Duration::from_secs(300),
            late_after: Duration::from_secs(20),
            offline_after: Duration::from_secs(120),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub home: PathBuf,
    /// Display name; defaults to the host name.
    pub name: Option<String>,
    /// Address for the peer API. Default: this machine's private-network
    /// address on `port`.
    pub listen: Option<SocketAddr>,
    pub port: u16,
    /// "keychain" or "file".
    pub keystore: String,
    /// "rex" or "none".
    pub sessions: String,
    /// "tailscale" or "fixed".
    pub network: String,
    pub timing: Timing,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    name: Option<String>,
    listen: Option<SocketAddr>,
    port: Option<u16>,
    keystore: Option<String>,
    sessions: Option<String>,
    network: Option<String>,
}

impl Config {
    pub fn defaults(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            name: None,
            listen: None,
            port: wh_core::paths::DEFAULT_PORT,
            keystore: wh_adapters::keystore::default_kind().to_string(),
            sessions: "rex".into(),
            network: "tailscale".into(),
            timing: Timing::default(),
        }
    }

    /// Defaults, overlaid with `config.toml` in the data directory if present.
    pub fn load(home: &Path) -> anyhow::Result<Self> {
        let mut cfg = Self::defaults(home);
        let path = wh_core::paths::config(home);
        if let Ok(text) = std::fs::read_to_string(&path) {
            let f: FileConfig = toml::from_str(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
            cfg.name = f.name.or(cfg.name);
            cfg.listen = f.listen.or(cfg.listen);
            cfg.port = f.port.unwrap_or(cfg.port);
            cfg.keystore = f.keystore.unwrap_or(cfg.keystore);
            cfg.sessions = f.sessions.unwrap_or(cfg.sessions);
            cfg.network = f.network.unwrap_or(cfg.network);
        }
        Ok(cfg)
    }
}
