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
    /// How often the agents' usage records are read.
    pub usage: Duration,
    /// How often conditions that raise alerts are checked.
    pub alert_check: Duration,
    /// How often work in progress on claimed tasks is copied to a peer.
    pub wip_push: Duration,
    /// How often this machine's configuration is scanned for drift.
    pub drift: Duration,
    /// How often this machine's credentials are listed.
    pub keys: Duration,
    /// How often listening ports are looked for and links checked.
    pub ports: Duration,
    /// How often GitHub is asked which release is the latest.
    pub release_check: Duration,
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
            usage: Duration::from_secs(60),
            alert_check: Duration::from_secs(15),
            wip_push: Duration::from_secs(900),
            drift: Duration::from_secs(20),
            keys: Duration::from_secs(60),
            ports: Duration::from_secs(10),
            release_check: Duration::from_secs(24 * 3600),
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
    /// "auto" (Rex if it is installed, else tmux), "rex", "tmux" or "none".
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
    /// Where Claude Code keeps its transcripts, and Codex its session files.
    /// The user's home directory, where the agents keep their configuration.
    pub user_home: PathBuf,
    /// Whether to ask the installed tools for their versions.
    pub tool_versions: bool,
    /// Whether to look for the ports sessions listen on.
    pub port_scan: bool,
    pub claude_dir: PathBuf,
    pub codex_dir: PathBuf,
    /// Ask Codex itself for the account's limits now and then. Off in tests.
    pub codex_poll: bool,
    /// API list prices, dollars per million tokens, by the start of a model id:
    /// input, output, cache write, cache read. Added to the built-in list.
    pub prices: Vec<(String, [f64; 4])>,
    /// Raise an alert when a session has waited on the human this long.
    pub alert_waiting: Duration,
    /// Show alerts as notifications on this machine's screen.
    pub desktop_notify: bool,
    /// Where to send alerts for a phone: "ntfy", "pushover" or "webhook", with its address.
    pub notify_kind: String,
    pub notify_url: String,
    /// Ask GitHub once a day which release is the latest, to say when one is out.
    pub update_check: bool,
    /// The address that leads to the latest release's page. Set in tests.
    pub update_url: String,
    /// Where the programs are, for sending and receiving an update. Default: beside the running daemon. Set in tests.
    pub update_dir: Option<PathBuf>,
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
    claude_dir: Option<PathBuf>,
    codex_dir: Option<PathBuf>,
    prices: Option<std::collections::HashMap<String, [f64; 4]>>,
    /// Minutes a session may wait on the human before an alert.
    alert_waiting_minutes: Option<u64>,
    desktop_notify: Option<bool>,
    notify: Option<Notify>,
    update_check: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Notify {
    kind: String,
    #[serde(default)]
    url: String,
}

/// List prices on 2026-11-03, dollars per million tokens: input, output, 5-minute cache write, cache read.
fn builtin_prices() -> Vec<(String, [f64; 4])> {
    [
        ("claude-fable-5-2", [8.0, 40.0, 10.0, 0.2]),
        ("claude-mythos-5-2", [8.0, 40.0, 10.0, 0.2]),
        ("claude-fable-5-1", [10.0, 50.0, 12.5, 0.25]),
        ("claude-mythos-5-1", [10.0, 50.0, 12.5, 0.25]),
        ("claude-fable-5", [10.0, 50.0, 12.5, 1.0]),
        ("claude-mythos-5", [10.0, 50.0, 12.5, 1.0]),
        ("claude-opus-5-5", [4.0, 20.0, 5.0, 0.2]),
        ("claude-opus-5", [5.0, 25.0, 6.25, 0.5]),
        ("claude-opus-4", [5.0, 25.0, 6.25, 0.5]),
        ("claude-sonnet-5-5", [2.0, 10.0, 2.5, 0.1]),
        ("claude-sonnet-5", [2.0, 10.0, 2.5, 0.2]),
        ("claude-sonnet-4", [3.0, 15.0, 3.75, 0.3]),
        ("claude-haiku-5-5", [0.1, 0.5, 0.125, 0.01]),
        ("claude-haiku-4-5", [1.0, 5.0, 1.25, 0.1]),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

impl Config {
    /// Whether `text` would load as a config file.
    pub fn check(text: &str) -> anyhow::Result<()> {
        toml::from_str::<FileConfig>(text).map(|_| ()).map_err(|e| anyhow::anyhow!("{e}"))
    }

    pub fn defaults(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            name: None,
            listen: None,
            port: wh_core::paths::DEFAULT_PORT,
            keystore: wh_adapters::keystore::default_kind().to_string(),
            sessions: "auto".into(),
            network: "tailscale".into(),
            repos_dir: PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Code"),
            apps: vec!["tasks".into(), "control".into()],
            agents: None,
            writeback: vec![],
            agent_args: Default::default(),
            idle_cpu: 20.0,
            claude_dir: std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude")).join("projects"),
            codex_dir: PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex/sessions"),
            user_home: PathBuf::from(std::env::var_os("HOME").unwrap_or_default()),
            tool_versions: true,
            port_scan: true,
            codex_poll: true,
            prices: builtin_prices(),
            alert_waiting: Duration::from_secs(600),
            desktop_notify: true,
            notify_kind: String::new(),
            notify_url: String::new(),
            update_check: true,
            update_url: wh_core::release::LATEST.into(),
            update_dir: None,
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
            cfg.claude_dir = f.claude_dir.unwrap_or(cfg.claude_dir);
            cfg.codex_dir = f.codex_dir.unwrap_or(cfg.codex_dir);
            // A longer name is matched first, so an entry here overrides the built-in one.
            cfg.prices.extend(f.prices.unwrap_or_default().into_iter().map(|(k, v)| (format!("{k}"), v)));
            if let Some(m) = f.alert_waiting_minutes {
                cfg.alert_waiting = Duration::from_secs(m * 60);
            }
            cfg.desktop_notify = f.desktop_notify.unwrap_or(cfg.desktop_notify);
            cfg.update_check = f.update_check.unwrap_or(cfg.update_check);
            if let Some(n) = f.notify {
                cfg.notify_kind = n.kind;
                cfg.notify_url = n.url;
            }
            cfg.apps = f.apps.unwrap_or(cfg.apps);
            cfg.agents = f.agents.or(cfg.agents);
            cfg.writeback = f.writeback.unwrap_or(cfg.writeback);
        }
        Ok(cfg)
    }
}
