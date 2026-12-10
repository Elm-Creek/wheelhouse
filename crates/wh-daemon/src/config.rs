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
    /// How long a claim stands without its owner's machine renewing it.
    pub lease: Duration,
    /// How often leases are renewed and other machines' leases are checked.
    pub lease_check: Duration,
    /// How long "Send to" waits for the agent to write its handoff note.
    pub note_wait: Duration,
    /// How often sessions that are not working are checked for undelivered messages.
    pub chat_check: Duration,
    /// How often jobs are checked: what is due, and how the running one is doing.
    pub job_check: Duration,
    /// How long a machine must have been quiet before it takes idle work.
    pub idle_for: Duration,
    /// How long a job over its token budget gets to report before it is stopped.
    pub job_grace: Duration,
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
            lease: Duration::from_millis(wh_tasks::LEASE_MS),
            lease_check: Duration::from_secs(30),
            note_wait: Duration::from_secs(180),
            chat_check: Duration::from_secs(3),
            job_check: Duration::from_secs(15),
            idle_for: Duration::from_secs(600),
            job_grace: Duration::from_secs(60),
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
    /// Where repositories live on this machine. Handoffs look here for a
    /// clone and put their worktrees under `.worktrees` inside it.
    pub repos_dir: PathBuf,
    /// Installed apps: "tasks", "control". Decides which tools agents see.
    pub apps: Vec<String>,
    /// Agent programs to report as installed. Default: look for them.
    pub agents: Option<Vec<String>>,
    /// Repositories whose finished tasks post a comment on their outside ticket.
    pub writeback: Vec<String>,
    /// Extra arguments for an agent when a job starts it unattended, by agent type.
    pub agent_args: std::collections::HashMap<String, Vec<String>>,
    /// A machine is not idle while its processor is at or above this percentage.
    pub idle_cpu: f32,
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
    repos_dir: Option<PathBuf>,
    apps: Option<Vec<String>>,
    agents: Option<Vec<String>>,
    writeback: Option<Vec<String>>,
    agent_args: Option<std::collections::HashMap<String, Vec<String>>>,
    idle_cpu: Option<f32>,
    /// Minutes of quiet before idle work starts.
    idle_minutes: Option<u64>,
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
            repos_dir: PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Code"),
            apps: vec!["tasks".into(), "control".into()],
            agents: None,
            writeback: vec![],
            agent_args: Default::default(),
            idle_cpu: 20.0,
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
            cfg.agent_args = f.agent_args.unwrap_or(cfg.agent_args);
            cfg.idle_cpu = f.idle_cpu.unwrap_or(cfg.idle_cpu);
            if let Some(m) = f.idle_minutes {
                cfg.timing.idle_for = Duration::from_secs(m * 60);
            }
            cfg.repos_dir = f.repos_dir.unwrap_or(cfg.repos_dir);
            cfg.apps = f.apps.unwrap_or(cfg.apps);
            cfg.agents = f.agents.or(cfg.agents);
            cfg.writeback = f.writeback.unwrap_or(cfg.writeback);
        }
        Ok(cfg)
    }
}
