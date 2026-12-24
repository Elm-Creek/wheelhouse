//! wheelhoused: one per machine. It keeps the local event log, syncs it with
//! peers, samples the machine, watches agent sessions, and serves two APIs:
//! a local one on a Unix socket for the CLI and desktop app, and a peer one
//! on the private network for other daemons.

pub mod alerts;
pub mod approvals;
pub mod audit;
pub mod drift;
pub mod keys;
pub mod control;
pub mod update;
pub mod memory;
pub mod network;
pub mod presence;
pub mod setup;
pub mod preview;
mod release;
pub mod config;
mod failover;
mod handoff;
mod local;
mod loops;
mod peer;
pub mod chat;
pub mod jobs;
pub mod tasks;
pub mod usage;
mod view;

pub use config::{Config, Timing};
pub use handoff::SendRequest;

use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use wh_adapters::keystore;
use wh_adapters::network::{Fixed, Network, Tailscale};
use wh_adapters::sessions::{NoSessions, Rex, SessionAdapter, Tmux};
use wh_core::{Author, Clock, EphEntry, Event, MachineKey};
use wh_eventlog::Store;
use wh_sync::Members;

/// What other machines are told this daemon is: its version and the commit it was built from.
pub const VERSION: &str = update::BUILD;

/// An error answer from either API: a status and one plain sentence.
pub(crate) struct ApiErr(pub axum::http::StatusCode, pub String);

impl axum::response::IntoResponse for ApiErr {
    fn into_response(self) -> axum::response::Response {
        (self.0, axum::Json(wh_core::api::ApiError { error: self.1 })).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for ApiErr {
    fn from(e: E) -> Self {
        ApiErr(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.into().to_string())
    }
}

/// Parts a test can replace.
#[derive(Default)]
pub struct Overrides {
    pub sessions: Option<Arc<dyn SessionAdapter>>,
    pub network: Option<Arc<dyn Network>>,
    pub exposer: Option<Arc<dyn preview::Exposer>>,
    /// How to confirm that a person is present. Default: the system's own question.
    pub presence: Option<Arc<dyn presence::Presence>>,
    /// Tests only: do not look for an agent above a calling process. The test
    /// runner may itself be run by an agent, which must not change the result.
    pub ignore_ancestors: bool,
}

pub(crate) struct Offer {
    code: String,
    expires: Instant,
    attempts_left: u32,
}

pub struct Daemon {
    pub cfg: Config,
    pub store: Store,
    pub id: String,
    pub name: String,
    /// Address the peer API is bound to.
    pub listen: SocketAddr,
    pub(crate) key: MachineKey,
    pub(crate) clock: Clock,
    pub(crate) members: RwLock<Option<Members>>,
    pub(crate) offer: Mutex<Option<Offer>>,
    /// The last look at the private network, kept for a few seconds.
    pub(crate) scan: Mutex<Option<(Instant, wh_core::api::NetworkView)>>,
    pub(crate) http: reqwest::Client,
    pub(crate) wake: Notify,
    pub(crate) hardware: String,
    pub(crate) sessions: Arc<dyn SessionAdapter>,
    pub(crate) network: Arc<dyn Network>,
    pub(crate) keystore_name: &'static str,
    /// The last address that worked for each peer.
    pub(crate) good_addr: Mutex<HashMap<String, String>>,
    /// Peers this daemon refuses to talk to. Tests use it to cut the network.
    pub(crate) blocked: Mutex<HashSet<String>>,
    pub(crate) keystore: Box<dyn keystore::Keystore>,
    /// The task board, with the event count it was built from.
    pub(crate) board: Mutex<Option<(u64, Arc<wh_tasks::Board>)>>,
    /// The session list as of the last look.
    pub(crate) sessions_now: Mutex<Vec<wh_core::api::Session>>,
    /// Agent programs found on this machine: type -> program path.
    pub(crate) agents: HashMap<String, String>,
    /// Outside trackers this machine can read, refreshed now and then.
    pub(crate) providers: Mutex<Vec<String>>,
    /// Handoff notes written by sessions that were asked for one.
    pub(crate) notes: Mutex<HashMap<String, String>>,
    pub(crate) note_arrived: Notify,
    /// Rung when a message is posted here, so delivery does not wait for its next round.
    pub(crate) chat_wake: Notify,
    /// What sessions running jobs reported, by terminal id.
    pub(crate) job_reports: Mutex<HashMap<String, String>>,
    pub(crate) job_wake: Notify,
    /// Token use and limits, as last read from the agents' records.
    pub(crate) usage: Mutex<usage::State>,
    pub(crate) drift: Mutex<drift::State>,
    pub(crate) keys: Mutex<keys::State>,
    pub(crate) preview: Mutex<preview::State>,
    /// The latest release GitHub has named, once it has been asked.
    pub(crate) latest_release: Mutex<Option<String>>,
    pub(crate) exposer: Arc<dyn preview::Exposer>,
    pub(crate) presence: Arc<dyn presence::Presence>,
    pub(crate) presence_ask: Mutex<()>,
    pub(crate) ignore_ancestors: bool,
    pub(crate) presence_state: Mutex<presence::State>,
    /// This daemon, for jobs that outlive the call that starts them.
    pub(crate) me: std::sync::Weak<Daemon>,
}

pub struct Handle {
    pub daemon: Arc<Daemon>,
    tasks: Vec<JoinHandle<()>>,
}

impl Handle {
    pub async fn shutdown(self) {
        for t in &self.tasks {
            t.abort();
        }
        for t in self.tasks {
            let _ = t.await;
        }
        let _ = std::fs::remove_file(wh_core::paths::socket(&self.daemon.cfg.home));
    }

    /// Run until the process is told to stop.
    pub async fn wait(self) {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        self.shutdown().await;
    }
}

/// Agent type -> program to run. A configured list is taken at its word.
fn find_agents(cfg: &Config) -> HashMap<String, String> {
    const KNOWN: [(&str, &str); 2] = [("claude-code", "claude"), ("codex", "codex")];
    match &cfg.agents {
        Some(list) => list.iter().map(|a| (a.clone(), KNOWN.iter().find(|k| k.0 == a).map(|k| k.1).unwrap_or(a).to_string())).collect(),
        None => KNOWN.iter().filter_map(|(kind, bin)| Some((kind.to_string(), wh_adapters::find_program(bin)?.to_string_lossy().into_owned()))).collect(),
    }
}

fn host_name() -> String {
    let out = std::process::Command::new("hostname").arg("-s").output().ok();
    let s = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if s.is_empty() {
        "machine".into()
    } else {
        s
    }
}

/// launchd starts a process with room for 256 open files, which a daemon
/// that serves peers and sessions can use up. Ask for what the system allows.
fn raise_file_limit() {
    #[cfg(unix)]
    {
        let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: `lim` is a valid rlimit for both calls to read and write.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) != 0 {
                return;
            }
            // macOS refuses a soft limit above OPEN_MAX (10240) even when the hard limit is unlimited.
            let want = lim.rlim_max.min(10240);
            if lim.rlim_cur < want {
                lim.rlim_cur = want;
                if libc::setrlimit(libc::RLIMIT_NOFILE, &lim) != 0 {
                    tracing::debug!("cannot raise the open file limit: {}", std::io::Error::last_os_error());
                }
            }
        }
    }
}

pub async fn start(cfg: Config, over: Overrides) -> Result<Handle> {
    raise_file_limit();
    std::fs::create_dir_all(&cfg.home).with_context(|| format!("creating {}", cfg.home.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cfg.home, std::fs::Permissions::from_mode(0o700))?;
    }

    let ks = keystore::open(&cfg.keystore, &cfg.home)?;
    // A person asked this machine to forget its fleet: start with an empty log
    // and a new identity, since the old one stays refused where it was removed.
    let marker = cfg.home.join(control::RESET_MARKER);
    if marker.exists() {
        let db = wh_core::paths::database(&cfg.home);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
        }
        ks.set("signing-key", &MachineKey::generate().to_hex()).context("making a new identity")?;
        std::fs::remove_file(&marker)?;
        tracing::info!("this machine was reset: its log is empty and it has a new identity");
    }
    let db_key = keystore::get_or_create(ks.as_ref(), "db-key", || hex::encode(wh_core::random_bytes::<32>())).context("database key")?;
    let sign_key = keystore::get_or_create(ks.as_ref(), "signing-key", || MachineKey::generate().to_hex()).context("signing key")?;
    // Read every other secret now, while nothing is being served: the keychain
    // may stop to ask the person for permission, and it must not do that later
    // on a thread that is answering requests.
    let mut later = vec![keys::FP_ITEM.to_string(), "notify-pushover-token".into(), "notify-pushover-user".into()];
    later.extend(wh_adapters::links::PROVIDERS[1..].iter().map(|p| format!("provider-{p}")));
    for item in later {
        tracing::debug!("reading {item} from the {}", ks.name());
        if let Err(e) = ks.get(&item) {
            tracing::warn!("{item} cannot be read from the {}: {e:#}", ks.name());
        }
    }
    let key = MachineKey::from_hex(&sign_key)?;
    let id = key.machine_id();
    let store = Store::open(&wh_core::paths::database(&cfg.home), Some(&db_key))?;

    let network: Arc<dyn Network> = match over.network {
        Some(n) => n,
        None if cfg.network == "tailscale" => Arc::new(Tailscale),
        None => Arc::new(Fixed(std::net::Ipv4Addr::LOCALHOST.into())),
    };
    let sessions: Arc<dyn SessionAdapter> = match over.sessions {
        Some(s) => s,
        None => {
            let rex = || Rex::detect().map(|r| Arc::new(r) as Arc<dyn SessionAdapter>);
            let tmux = || Tmux::detect().map(|t| Arc::new(t) as Arc<dyn SessionAdapter>);
            let found = match cfg.sessions.as_str() {
                "auto" => rex().or_else(tmux),
                "rex" => rex(),
                "tmux" => tmux(),
                _ => None,
            };
            found.unwrap_or_else(|| {
                if cfg.sessions != "none" {
                    tracing::warn!("no session layer was found (sessions = \"{}\"); this machine will report no sessions", cfg.sessions);
                }
                Arc::new(NoSessions)
            })
        }
    };

    let want = match cfg.listen {
        Some(a) => a,
        None => match network.self_ip().await {
            Ok(ip) => SocketAddr::new(ip, cfg.port),
            Err(e) => {
                tracing::warn!("no private network address ({e}); peers cannot reach this daemon until it restarts with one");
                SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), cfg.port)
            }
        },
    };
    let peer_listener = tokio::net::TcpListener::bind(want).await.with_context(|| format!("listening on {want}"))?;
    let listen = peer_listener.local_addr()?;

    let sock = wh_core::paths::socket(&cfg.home);
    if sock.exists() {
        if tokio::net::UnixStream::connect(&sock).await.is_ok() {
            anyhow::bail!("another wheelhoused is already running for {}", cfg.home.display());
        }
        std::fs::remove_file(&sock)?;
    }
    let local_listener = tokio::net::UnixListener::bind(&sock).with_context(|| format!("binding {}", sock.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600))?;
    }

    let name = cfg.name.clone().or(store.meta_get("name")?).unwrap_or_else(host_name);
    let agents = find_agents(&cfg);
    let hardware = wh_adapters::metrics::hardware().await;
    let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(20)).build()?;
    let daemon = Arc::new_cyclic(|me| Daemon {
        me: me.clone(),
        clock: Clock::new(&id),
        id,
        name,
        listen,
        key,
        store,
        members: RwLock::new(None),
        offer: Mutex::new(None),
        scan: Mutex::new(None),
        http,
        wake: Notify::new(),
        hardware,
        sessions,
        network,
        keystore_name: ks.name(),
        good_addr: Mutex::new(HashMap::new()),
        blocked: Mutex::new(HashSet::new()),
        keystore: ks,
        board: Mutex::new(None),
        sessions_now: Mutex::new(Vec::new()),
        agents,
        providers: Mutex::new(Vec::new()),
        notes: Mutex::new(HashMap::new()),
        note_arrived: Notify::new(),
        chat_wake: Notify::new(),
        job_reports: Mutex::new(HashMap::new()),
        job_wake: Notify::new(),
        usage: Mutex::new(Default::default()),
        drift: Mutex::new(Default::default()),
        keys: Mutex::new(Default::default()),
        preview: Mutex::new(Default::default()),
        latest_release: Mutex::new(None),
        exposer: over.exposer.clone().unwrap_or_else(|| Arc::new(preview::TailscaleExposer)),
        presence: over.presence.clone().unwrap_or_else(presence::system),
        presence_ask: Mutex::new(()),
        ignore_ancestors: over.ignore_ancestors,
        presence_state: Mutex::new(Default::default()),
        cfg,
    });
    daemon.reload_members()?;
    tracing::info!(machine = %&daemon.id[..8], name = %daemon.name, peer_api = %listen, "wheelhoused {VERSION} started");

    let mut tasks = Vec::new();
    let app = local::router(daemon.clone());
    tasks.push(tokio::spawn(async move {
        if let Err(e) = axum::serve(local_listener, app.into_make_service_with_connect_info::<local::PeerPid>()).await {
            tracing::error!("local API stopped: {e}");
        }
    }));
    let app = peer::router(daemon.clone());
    tasks.push(tokio::spawn(async move {
        // A peer that goes to sleep or drops off the network never closes its
        // connections, so without probes they stay open here until the
        // process runs out of file descriptors.
        let peer_listener = axum::serve::ListenerExt::tap_io(peer_listener, |tcp| {
            let probe = socket2::TcpKeepalive::new().with_time(Duration::from_secs(60)).with_interval(Duration::from_secs(15));
            #[cfg(unix)]
            let probe = probe.with_retries(4);
            if let Err(e) = socket2::SockRef::from(&*tcp).set_tcp_keepalive(&probe) {
                tracing::debug!("cannot turn on keepalive for a peer connection: {e}");
            }
        });
        if let Err(e) = axum::serve(peer_listener, app).await {
            tracing::error!("peer API stopped: {e}");
        }
    }));
    tasks.push(tokio::spawn(loops::heartbeat(daemon.clone())));
    tasks.push(tokio::spawn(loops::metrics(daemon.clone())));
    tasks.push(tokio::spawn(loops::sessions(daemon.clone())));
    tasks.push(tokio::spawn(loops::sync(daemon.clone())));
    tasks.push(tokio::spawn(loops::leases(daemon.clone())));
    tasks.push(tokio::spawn(loops::providers(daemon.clone())));
    tasks.push(tokio::spawn(chat::deliver(daemon.clone())));
    tasks.push(tokio::spawn(release::watch(daemon.clone())));
    tasks.push(tokio::spawn(jobs::runner(daemon.clone())));
    tasks.push(tokio::spawn(usage::scan(daemon.clone())));
    tasks.push(tokio::spawn(alerts::watch(daemon.clone())));
    tasks.push(tokio::spawn(failover::watch(daemon.clone())));
    tasks.push(tokio::spawn(audit::commits(daemon.clone())));
    tasks.push(tokio::spawn(drift::watch(daemon.clone())));
    tasks.push(tokio::spawn(keys::watch(daemon.clone())));
    tasks.push(tokio::spawn(preview::watch(daemon.clone())));
    Ok(Handle { daemon, tasks })
}

impl Daemon {
    pub fn members(&self) -> Option<Members> {
        self.members.read().unwrap().clone()
    }

    pub fn initialized(&self) -> bool {
        self.members.read().unwrap().is_some()
    }

    pub(crate) fn reload_members(&self) -> Result<()> {
        let m = match self.store.meta_get("fleet")? {
            Some(fleet) => Some(Members::compute(&self.store, &fleet)?),
            None => None,
        };
        *self.members.write().unwrap() = m;
        Ok(())
    }

    /// Addresses other daemons can reach this one on.
    pub(crate) fn addrs(&self) -> Vec<String> {
        if self.listen.ip().is_unspecified() {
            vec![]
        } else {
            vec![self.listen.to_string()]
        }
    }

    /// Append to this machine's log and wake the sync loop.
    pub fn append<P: serde::Serialize>(&self, author: Author, kind: &str, payload: &P) -> Result<Event> {
        let ev = self.store.append(&self.key, &self.clock, author, kind, payload)?;
        if kind.starts_with("machine.") || kind.starts_with("fleet.") {
            self.reload_members()?;
        }
        self.wake.notify_one();
        Ok(ev)
    }

    /// Publish a latest-state entry about this machine.
    pub(crate) fn publish<P: serde::Serialize>(&self, key: &str, value: &P) -> Result<()> {
        let e = EphEntry::create(&self.key, &self.clock, key, value)?;
        self.store.state_put(&e)?;
        self.wake.notify_one();
        Ok(())
    }

    pub(crate) fn tags(&self) -> Vec<String> {
        self.store.meta_get("tags").ok().flatten().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Create a new fleet with this machine as its first member.
    pub fn init_fleet(&self, fleet_name: &str) -> Result<()> {
        if self.initialized() {
            anyhow::bail!("this machine already belongs to a fleet");
        }
        if self.store.head(&self.id)?.is_some() {
            anyhow::bail!("this machine's log is not empty; it cannot start a new fleet");
        }
        self.store.meta_set("fleet", &self.id)?;
        self.store.meta_set("name", &self.name)?;
        self.append(
            Author::human(),
            wh_sync::KIND_FLEET_CREATED,
            &wh_sync::FleetCreated { fleet_name: fleet_name.to_string(), machine_name: self.name.clone(), addrs: self.addrs() },
        )?;
        Ok(())
    }

    /// Issue a one-time code that admits one new machine. It replaces any
    /// earlier code and expires after ten minutes or five wrong guesses.
    pub fn pair_code(&self) -> Result<wh_core::api::PairCode> {
        const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        const TTL: Duration = Duration::from_secs(600);
        if !self.initialized() {
            anyhow::bail!("this machine is not in a fleet yet; run `wheelhouse init` first");
        }
        let chars: String = wh_core::random_bytes::<8>().iter().map(|b| ALPHABET[(b % 32) as usize] as char).collect();
        let code = format!("{}-{}", &chars[..4], &chars[4..]);
        *self.offer.lock().unwrap() = Some(Offer { code: code.clone(), expires: Instant::now() + TTL, attempts_left: 5 });
        Ok(wh_core::api::PairCode { code, expires_in_s: TTL.as_secs(), addrs: self.addrs() })
    }

    /// Join the fleet of the daemon at `addr`, proving knowledge of its code.
    pub async fn join(&self, addr: &str, code: &str) -> Result<wh_sync::PairResponse> {
        peer::join(self, addr, code).await
    }

    pub fn fleet_view(&self) -> Result<wh_core::api::FleetView> {
        view::fleet(self)
    }

    /// Cut or restore contact with a peer. For tests that simulate a partition.
    pub fn set_blocked(&self, machine: &str, blocked: bool) {
        let mut b = self.blocked.lock().unwrap();
        if blocked {
            b.insert(machine.to_string());
        } else {
            b.remove(machine);
        }
    }

    pub(crate) fn is_blocked(&self, machine: &str) -> bool {
        self.blocked.lock().unwrap().contains(machine)
    }
}
