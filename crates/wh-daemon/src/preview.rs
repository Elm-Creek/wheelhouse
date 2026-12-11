//! Preview links: share a dev server running in a session.
//!
//! The daemon lists the ports that sessions' processes listen on. Sharing one
//! puts a small gate of the daemon's own in front of it and asks the network
//! (Tailscale Serve for the user's own devices, Funnel for the internet) to
//! publish the gate. Every request passes the gate, which is where expiry,
//! the optional password, revocation and the record of who opened the link
//! are enforced. Only the human shares a public link.

use crate::tasks::Caller;
use crate::Daemon;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wh_core::api::{Opener, Port, Preview};
use wh_core::event::Author;

pub(crate) const SHARED: &str = "preview.shared";
pub(crate) const REVOKED: &str = "preview.revoked";
const DAY_MS: u64 = 24 * 3_600_000;

/// Publishes a local port on the private network or the internet.
#[async_trait::async_trait]
pub trait Exposer: Send + Sync {
    /// Publish `http://127.0.0.1:<gate>`; returns the link and the outside port used.
    /// `again` asks for a particular outside port, when restoring a share after a restart.
    async fn expose(&self, public: bool, gate: u16, again: Option<u16>) -> Result<(String, u16)>;
    async fn withdraw(&self, public: bool, outside: u16) -> Result<()>;
}

/// Tailscale Serve and Funnel, through the `tailscale` command.
pub struct TailscaleExposer;

async fn tailscale(args: &[&str]) -> Result<String> {
    let program = wh_adapters::find_program("tailscale")
        .or_else(|| {
            Some(std::path::PathBuf::from(
                "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
            ))
            .filter(|p| p.exists())
        })
        .ok_or_else(|| anyhow!("the tailscale command is not installed on this machine"))?;
    let run = tokio::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(25), run).await.map_err(|_| anyhow!("tailscale did not answer. If it printed a link to turn a feature on, run `tailscale {}` in a terminal once and follow it.", args.join(" ")))??;
    if !out.status.success() {
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout)
        );
        bail!(
            "tailscale {}: {}",
            args.first().unwrap_or(&""),
            said.trim().lines().take(6).collect::<Vec<_>>().join(" ")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[async_trait::async_trait]
impl Exposer for TailscaleExposer {
    async fn expose(&self, public: bool, gate: u16, again: Option<u16>) -> Result<(String, u16)> {
        let status: serde_json::Value =
            serde_json::from_str(&tailscale(&["status", "--json"]).await?)?;
        let host = status["Self"]["DNSName"]
            .as_str()
            .unwrap_or_default()
            .trim_end_matches('.')
            .to_string();
        if host.is_empty() {
            bail!("this machine has no Tailscale name; turn on MagicDNS for the tailnet");
        }
        let serving: serde_json::Value = serde_json::from_str(
            &tailscale(&["serve", "status", "--json"])
                .await
                .unwrap_or_default(),
        )
        .unwrap_or_default();
        let taken = |p: u16| serving["TCP"].get(p.to_string()).is_some();
        // Funnel only works on these three ports. Private links stay clear of them.
        let choices: Vec<u16> = if public {
            vec![443, 8443, 10000]
        } else {
            (44300..44340).collect()
        };
        let outside = match again {
            Some(p) => p,
            None => choices.into_iter().find(|p| !taken(*p)).ok_or_else(|| anyhow!("{}", if public { "this machine already has three public links, which is all Tailscale Funnel allows; revoke one first" } else { "this machine has too many private links; revoke one first" }))?,
        };
        let target = format!("http://127.0.0.1:{gate}");
        let port = format!("--https={outside}");
        tailscale(&[
            if public { "funnel" } else { "serve" },
            "--bg",
            &port,
            &target,
        ])
        .await?;
        Ok((
            if outside == 443 {
                format!("https://{host}")
            } else {
                format!("https://{host}:{outside}")
            },
            outside,
        ))
    }

    async fn withdraw(&self, public: bool, outside: u16) -> Result<()> {
        let port = format!("--https={outside}");
        tailscale(&[if public { "funnel" } else { "serve" }, &port, "off"])
            .await
            .map(|_| ())
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Shared {
    id: String,
    machine: String,
    port: u16,
    public: bool,
    url: String,
    #[serde(default)]
    outside: u16,
    #[serde(default)]
    expires_ms: u64,
    /// Whether a password is asked for. The password itself is never recorded.
    #[serde(default)]
    password: bool,
    #[serde(default)]
    session: String,
    #[serde(default)]
    task: String,
    #[serde(default)]
    repo: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Revoked {
    id: String,
    #[serde(default)]
    reason: String,
    /// Who had opened the link by the time it ended.
    #[serde(default)]
    opened: Vec<Opener>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct ShareReq {
    /// Machine id or name; empty means this one.
    #[serde(default)]
    pub machine: String,
    pub port: u16,
    #[serde(default)]
    pub public: bool,
    /// Hours until the link ends. Public links default to 24; private ones do not end.
    #[serde(default)]
    pub hours: Option<f64>,
    #[serde(default)]
    pub password: Option<String>,
}

/// A share request passed to the machine that has the port.
#[derive(Serialize, Deserialize)]
pub(crate) struct Relay {
    req: ShareReq,
    /// The session that asked, or empty for the human.
    session: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RevokeRelay {
    pub id: String,
    pub session: String,
}

struct Gate {
    task: tokio::task::JoinHandle<()>,
    rule: Arc<Rule>,
}

/// What the gate enforces for one share.
struct Rule {
    id: String,
    port: u16,
    expires_ms: u64,
    /// (salt, hash) of the password, if one is asked for.
    password: Option<(String, String)>,
    opens: std::sync::Mutex<BTreeMap<String, (u32, u64)>>,
    failures: std::sync::atomic::AtomicU32,
}

#[derive(Default)]
pub(crate) struct State {
    gates: HashMap<String, Gate>,
    ports: Vec<Port>,
    published_ports: Option<Vec<Port>>,
    published_opens: Option<BTreeMap<String, Vec<Opener>>>,
    restored: bool,
}

fn hash_password(salt: &str, password: &str) -> String {
    wh_core::sha256_hex(format!("{salt}\0{password}").as_bytes())
}

fn respond(status: &str, extra: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{extra}\r\n{body}", body.len()).into_bytes()
}

/// One connection through the gate: check the first request, then pass bytes both ways.
async fn pass(mut inbound: tokio::net::TcpStream, rule: Arc<Rule>) -> Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > 64 * 1024 {
            inbound
                .write_all(&respond(
                    "431 Request Header Fields Too Large",
                    "",
                    "The request was too large.\n",
                ))
                .await?;
            return Ok(());
        }
        let mut chunk = [0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(30), inbound.read(&mut chunk)).await??;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end - 4]).into_owned();
    let mut lines = head.split("\r\n");
    let request = lines.next().unwrap_or_default().to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        })
        .collect();
    let get = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };

    if rule.expires_ms > 0 && wh_core::now_ms() >= rule.expires_ms {
        inbound
            .write_all(&respond("410 Gone", "", "This preview link has ended.\n"))
            .await?;
        return Ok(());
    }
    if let Some((salt, want)) = &rule.password {
        use base64::Engine;
        let given = get("authorization")
            .and_then(|a| {
                a.strip_prefix("Basic ")
                    .or_else(|| a.strip_prefix("basic "))
            })
            .and_then(|b| {
                base64::engine::general_purpose::STANDARD
                    .decode(b.trim())
                    .ok()
            })
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|pair| pair.split_once(':').map(|(_, p)| p.to_string()));
        let ok = given.is_some_and(|p| {
            // Compared as hashes, so the time taken says nothing about the password.
            let got = hash_password(salt, &p);
            got.len() == want.len()
                && got
                    .bytes()
                    .zip(want.bytes())
                    .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                    == 0
        });
        if !ok {
            if get("authorization").is_some() {
                // Each wrong guess costs more time, up to five seconds.
                let n = rule
                    .failures
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis((200 * (n as u64 + 1)).min(5000))).await;
            }
            inbound
                .write_all(&respond(
                    "401 Unauthorized",
                    "WWW-Authenticate: Basic realm=\"Preview\", charset=\"UTF-8\"\r\n",
                    "This preview asks for a password. Leave the user name empty.\n",
                ))
                .await?;
            return Ok(());
        }
    }
    // Who opened it: Tailscale names the user on the private network; otherwise the address.
    let who = get("tailscale-user-login")
        .map(|s| s.to_string())
        .or_else(|| {
            get("x-forwarded-for").map(|s| s.split(',').next().unwrap_or(s).trim().to_string())
        })
        .unwrap_or_else(|| "unknown".into());
    {
        let mut opens = rule.opens.lock().unwrap();
        if opens.len() < 200 || opens.contains_key(&who) {
            let e = opens.entry(who).or_insert((0, 0));
            e.0 += 1;
            e.1 = wh_core::now_ms();
        }
    }

    let mut upstream = match tokio::net::TcpStream::connect(("127.0.0.1", rule.port)).await {
        Ok(s) => s,
        Err(_) => match tokio::net::TcpStream::connect(("::1", rule.port)).await {
            Ok(s) => s,
            Err(_) => {
                inbound
                    .write_all(&respond(
                        "502 Bad Gateway",
                        "",
                        "The dev server behind this preview is not running right now.\n",
                    ))
                    .await?;
                return Ok(());
            }
        },
    };
    // The dev server sees a local request: its own host name, no preview password, and
    // one request per connection so that every request passes the checks above.
    let upgrade = get("upgrade").is_some();
    let mut out = format!("{request}\r\nHost: localhost:{}\r\n", rule.port);
    for (k, v) in &headers {
        let lower = k.to_ascii_lowercase();
        if lower == "host"
            || lower == "authorization"
            || (!upgrade
                && (lower == "connection" || lower == "keep-alive" || lower == "proxy-connection"))
        {
            continue;
        }
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    if !upgrade {
        out.push_str("Connection: close\r\n");
    }
    out.push_str("\r\n");
    upstream.write_all(out.as_bytes()).await?;
    upstream.write_all(&buf[head_end..]).await?;
    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut upstream).await;
    Ok(())
}

/// Listening ports and the processes that hold them, from `lsof`.
async fn listeners() -> Vec<(u32, String, u16, bool)> {
    let run = tokio::process::Command::new("lsof")
        .args(["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpcn"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(10), run).await else {
        return vec![];
    };
    let mut found = Vec::new();
    let (mut pid, mut cmd) = (0u32, String::new());
    for l in String::from_utf8_lossy(&out.stdout).lines() {
        match l.split_at(l.len().min(1)) {
            ("p", v) => pid = v.parse().unwrap_or(0),
            ("c", v) => cmd = v.to_string(),
            ("n", v) => {
                if let Some((addr, port)) = v.rsplit_once(':') {
                    if let Ok(port) = port.parse::<u16>() {
                        let local = addr == "127.0.0.1" || addr == "[::1]" || addr == "localhost";
                        if !found
                            .iter()
                            .any(|(p, _, q, _): &(u32, String, u16, bool)| *p == pid && *q == port)
                        {
                            found.push((pid, cmd.clone(), port, local));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    found
}

async fn parents() -> HashMap<u32, u32> {
    let run = tokio::process::Command::new("ps")
        .args(["-axo", "pid=,ppid="])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(10), run).await else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            l.split_whitespace()
                .map(|w| w.parse::<u32>().ok())
                .collect::<Option<Vec<u32>>>()
        })
        .filter(|v| v.len() == 2)
        .map(|v| (v[0], v[1]))
        .collect()
}

impl Daemon {
    /// The ports that sessions' processes are listening on, on this machine.
    async fn ports_scan(&self) -> Vec<Port> {
        let sessions = self.sessions_now.lock().unwrap().clone();
        // A session's id ends in the process id of its agent.
        let by_pid: HashMap<u32, &wh_core::api::Session> = sessions
            .iter()
            .filter_map(|s| {
                s.id.rsplit_once('#')
                    .and_then(|(_, p)| p.parse().ok())
                    .map(|p| (p, s))
            })
            .collect();
        if by_pid.is_empty() {
            return vec![];
        }
        let up = parents().await;
        let board = self.board().ok();
        let mut out = Vec::new();
        for (pid, command, port, local) in listeners().await {
            // Walk up from the listening process to the agent that started it.
            let mut at = pid;
            let mut owner = None;
            for _ in 0..40 {
                if let Some(s) = by_pid.get(&at) {
                    owner = Some(*s);
                    break;
                }
                match up.get(&at) {
                    Some(p) if *p > 1 => at = *p,
                    _ => break,
                }
            }
            let Some(s) = owner else { continue };
            // The agent's own listeners and this daemon are not dev servers.
            if at == pid || command.starts_with("wheelhoused") {
                continue;
            }
            let task = board
                .as_ref()
                .and_then(|b| {
                    b.tasks
                        .values()
                        .find(|t| {
                            t.owner.as_ref().is_some_and(|o| {
                                o.machine == self.id && wh_tasks::same_session(&o.session, &s.id)
                            })
                        })
                        .map(|t| t.id.clone())
                })
                .unwrap_or_default();
            out.push(Port {
                machine: self.id.clone(),
                machine_name: self.name.clone(),
                port,
                pid,
                command,
                local_only: local,
                session: s.id.clone(),
                task,
                repo: s.repo.clone(),
            });
        }
        out.sort_by_key(|p| p.port);
        out.dedup_by_key(|p| p.port);
        out
    }

    /// For tests and tools: say which ports this machine's sessions hold.
    pub fn ports_set(&self, ports: Vec<Port>) {
        self.preview.lock().unwrap().ports = ports;
    }

    fn ports_publish(&self) -> Result<()> {
        let mut st = self.preview.lock().unwrap();
        if st.published_ports.as_ref() != Some(&st.ports) {
            self.publish("ports", &st.ports)?;
            st.published_ports = Some(st.ports.clone());
        }
        let opens: BTreeMap<String, Vec<Opener>> = st
            .gates
            .iter()
            .map(|(id, g)| {
                (
                    id.clone(),
                    g.rule
                        .opens
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|(who, (count, last))| Opener {
                            who: who.clone(),
                            count: *count,
                            last_ms: *last,
                        })
                        .collect(),
                )
            })
            .collect();
        if st.published_opens.as_ref() != Some(&opens) {
            self.publish("previews", &opens)?;
            st.published_opens = Some(opens);
        }
        Ok(())
    }

    /// Every listening port a session holds, across the fleet.
    pub fn ports(&self) -> Result<Vec<Port>> {
        let view = self.fleet_view()?;
        let mut out = Vec::new();
        for (e, _) in self
            .store
            .state_all()?
            .into_iter()
            .filter(|(e, _)| e.key == "ports")
        {
            let Some(m) = view
                .machines
                .iter()
                .find(|m| m.id == e.origin && m.status != "offline")
            else {
                continue;
            };
            for mut p in e.value_as::<Vec<Port>>().unwrap_or_default() {
                p.machine = m.id.clone();
                p.machine_name = m.name.clone();
                out.push(p);
            }
        }
        Ok(out)
    }

    fn shares(&self) -> Result<Vec<(Shared, wh_core::event::Event, Option<(String, u64, Vec<Opener>)>)>> {
        let mut out: Vec<(Shared, wh_core::event::Event, Option<(String, u64, Vec<Opener>)>)> = Vec::new();
        for ev in self.store.events_by_kind("preview.")? {
            if ev.kind == SHARED {
                if let Ok(s) = ev.payload_as::<Shared>() {
                    out.push((s, ev, None));
                }
            } else if ev.kind == REVOKED {
                if let Ok(r) = ev.payload_as::<Revoked>() {
                    let at = wh_core::clock::id_ms(&ev.id).unwrap_or(0);
                    if let Some(x) = out.iter_mut().find(|x| x.0.id == r.id && x.2.is_none()) {
                        x.2 = Some((r.reason, at, r.opened));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Everything currently exposed, newest first; with `all`, also what ended in the last day.
    pub fn previews(&self, all: bool) -> Result<Vec<Preview>> {
        let view = self.fleet_view()?;
        let now = wh_core::now_ms();
        let opens: HashMap<String, Vec<Opener>> = self
            .store
            .state_all()?
            .into_iter()
            .filter(|(e, _)| e.key == "previews")
            .flat_map(|(e, _)| {
                e.value_as::<BTreeMap<String, Vec<Opener>>>()
                    .unwrap_or_default()
            })
            .collect();
        let mut out = Vec::new();
        for (s, ev, revoked) in self.shares()? {
            let ended_ms = revoked.as_ref().map(|r| r.1).unwrap_or(0);
            if ended_ms > 0 && (!all || now.saturating_sub(ended_ms) > DAY_MS) {
                continue;
            }
            let by = match ev.author.kind.as_str() {
                "human" => "human".to_string(),
                "session" => format!("session {}", crate::chat::handle(&ev.author.id)),
                _ => "daemon".to_string(),
            };
            out.push(Preview {
                machine_name: view
                    .machines
                    .iter()
                    .find(|m| m.id == s.machine)
                    .map(|m| m.name.clone())
                    .unwrap_or_default(),
                opened: revoked.as_ref().map(|r| r.2.clone()).filter(|o| !o.is_empty()).or_else(|| opens.get(&s.id).cloned()).unwrap_or_default(),
                id: s.id,
                machine: s.machine,
                port: s.port,
                public: s.public,
                url: s.url,
                expires_ms: s.expires_ms,
                password: s.password,
                session: s.session,
                task: s.task,
                repo: s.repo,
                shared_ms: wh_core::clock::id_ms(&ev.id).unwrap_or(0),
                shared_by: by,
                ended_ms,
                ended_why: revoked.map(|r| r.0).unwrap_or_default(),
            });
        }
        out.reverse();
        Ok(out)
    }

    /// Share a port. Agents may share on the private network; only the human shares publicly.
    pub async fn preview_share(&self, caller: &Caller, req: ShareReq) -> Result<Preview> {
        if req.public && caller.session.is_some() {
            bail!("only the human shares a public link. Share on the private network, or ask the human.");
        }
        if req.public {
            self.human(caller, &format!("share port {} on the public internet", req.port), true)?;
        }
        let machine = if req.machine.is_empty() {
            self.id.clone()
        } else {
            self.machine_id(&req.machine)?
        };
        let relay = Relay {
            req: ShareReq {
                machine: machine.clone(),
                ..req
            },
            session: caller.session.clone().unwrap_or_default(),
        };
        let id: String = if machine == self.id {
            self.preview_host(relay).await?
        } else {
            let v: serde_json::Value =
                crate::peer::call_machine(self, &machine, "/peer/v1/preview/share", &relay).await?;
            self.sync_now(Duration::from_millis(1500)).await;
            v["id"].as_str().unwrap_or_default().to_string()
        };
        self.previews(false)?.into_iter().find(|p| p.id == id).ok_or_else(|| anyhow!("the link was made but has not reached this machine yet; look at the list in a moment"))
    }

    async fn gate_open(self: &Daemon, rule: Arc<Rule>) -> Result<u16> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let gate = listener.local_addr()?.port();
        let r = rule.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((conn, _)) = listener.accept().await else {
                    break;
                };
                let r = r.clone();
                tokio::spawn(async move {
                    let _ = pass(conn, r).await;
                });
            }
        });
        if let Some(old) = self
            .preview
            .lock()
            .unwrap()
            .gates
            .insert(rule.id.clone(), Gate { task, rule })
        {
            old.task.abort();
        }
        Ok(gate)
    }

    /// This machine has the port: put a gate in front of it and publish the gate.
    pub(crate) async fn preview_host(&self, relay: Relay) -> Result<String> {
        let req = relay.req;
        if req.public && !relay.session.is_empty() {
            bail!("only the human shares a public link");
        }
        let ports = self.preview.lock().unwrap().ports.clone();
        let port = ports
            .iter()
            .find(|p| p.port == req.port)
            .ok_or_else(|| {
                anyhow!(
                    "no session on {} is listening on port {}",
                    self.name,
                    req.port
                )
            })?
            .clone();
        if let Some(existing) = self
            .previews(false)?
            .into_iter()
            .find(|p| p.machine == self.id && p.port == req.port && p.public == req.public)
        {
            bail!(
                "port {} is already shared {}: {}. Revoke that link first to change it.",
                req.port,
                if req.public {
                    "publicly"
                } else {
                    "on the private network"
                },
                existing.url
            );
        }
        let password = req
            .password
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        if password.is_some_and(|p| p.len() < 6) {
            bail!("use a password of at least six characters");
        }
        let hours = req.hours.or(if req.public { Some(24.0) } else { None });
        if hours.is_some_and(|h| !(h > 0.0 && h <= 24.0 * 30.0)) {
            bail!("a link lasts between a few minutes and thirty days");
        }
        let expires_ms = hours
            .map(|h| wh_core::now_ms() + (h * 3_600_000.0) as u64)
            .unwrap_or(0);
        let id = format!("P-{}", hex::encode(wh_core::random_bytes::<3>()));
        let secret = password.map(|p| {
            let salt = hex::encode(wh_core::random_bytes::<8>());
            let hash = hash_password(&salt, p);
            (salt, hash)
        });
        let rule = Arc::new(Rule {
            id: id.clone(),
            port: req.port,
            expires_ms,
            password: secret.clone(),
            opens: Default::default(),
            failures: Default::default(),
        });
        let gate = self.gate_open(rule).await?;
        let (url, outside) = match self.exposer.expose(req.public, gate, None).await {
            Ok(x) => x,
            Err(e) => {
                self.gate_close(&id);
                return Err(e);
            }
        };
        // The password's hash stays on this machine, so the gate can be rebuilt after a restart.
        if let Some(secret) = &secret {
            let mut kept = self.gate_secrets();
            kept.insert(id.clone(), secret.clone());
            self.store
                .meta_set("preview-secrets", &serde_json::to_string(&kept)?)?;
        }
        let author = if relay.session.is_empty() {
            Author::human()
        } else {
            Author::session(&relay.session)
        };
        self.append(
            author,
            SHARED,
            &Shared {
                id: id.clone(),
                machine: self.id.clone(),
                port: req.port,
                public: req.public,
                url,
                outside,
                expires_ms,
                password: secret.is_some(),
                session: port.session,
                task: port.task,
                repo: port.repo,
            },
        )?;
        Ok(id)
    }

    fn gate_secrets(&self) -> BTreeMap<String, (String, String)> {
        self.store
            .meta_get("preview-secrets")
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn gate_close(&self, id: &str) {
        if let Some(g) = self.preview.lock().unwrap().gates.remove(id) {
            g.task.abort();
        }
    }

    /// End a link. The human can end any; a session only one it shared.
    pub async fn preview_revoke(&self, caller: &Caller, id: &str) -> Result<()> {
        let (s, ev, revoked) = self
            .shares()?
            .into_iter()
            .find(|(s, _, _)| s.id.eq_ignore_ascii_case(id))
            .ok_or_else(|| anyhow!("no link {id}"))?;
        if revoked.is_some() {
            bail!("{} has already ended", s.id);
        }
        if let Some(me) = &caller.session {
            if !(ev.author.kind == "session" && wh_tasks::same_session(&ev.author.id, me))
            {
                bail!("a session can only revoke a link it shared; ask the human");
            }
        }
        let relay = RevokeRelay {
            id: s.id.clone(),
            session: caller.session.clone().unwrap_or_default(),
        };
        if s.machine == self.id {
            self.preview_end(&relay, "revoked").await
        } else {
            let _: serde_json::Value =
                crate::peer::call_machine(self, &s.machine, "/peer/v1/preview/revoke", &relay)
                    .await?;
            self.sync_now(Duration::from_millis(1500)).await;
            Ok(())
        }
    }

    /// Take down a link hosted here: stop answering first, then tell the network.
    pub(crate) async fn preview_end(&self, relay: &RevokeRelay, why: &str) -> Result<()> {
        let (s, _, revoked) = self
            .shares()?
            .into_iter()
            .find(|(s, _, _)| s.id == relay.id && s.machine == self.id)
            .ok_or_else(|| anyhow!("no such link on this machine"))?;
        if revoked.is_some() {
            return Ok(());
        }
        let opened: Vec<Opener> = self.preview.lock().unwrap().gates.get(&s.id).map(|g| g.rule.opens.lock().unwrap().iter().map(|(who, (count, last))| Opener { who: who.clone(), count: *count, last_ms: *last }).collect()).unwrap_or_default();
        self.gate_close(&s.id);
        let withdrawn = self.exposer.withdraw(s.public, s.outside).await;
        let mut kept = self.gate_secrets();
        if kept.remove(&s.id).is_some() {
            let _ = self
                .store
                .meta_set("preview-secrets", &serde_json::to_string(&kept)?);
        }
        let author = if relay.session.is_empty() && why == "revoked" {
            Author::human()
        } else if relay.session.is_empty() {
            Author::daemon()
        } else {
            Author::session(&relay.session)
        };
        self.append(
            author,
            REVOKED,
            &Revoked { id: s.id.clone(), reason: why.to_string(), opened },
        )?;
        if let Err(e) = withdrawn {
            // The gate is closed, so the link is dead either way; the network entry is clutter.
            tracing::warn!(link = %s.id, "the link has ended but its network entry could not be removed: {e:#}");
        }
        Ok(())
    }

    /// After a restart, rebuild the gates of links this machine still hosts; end those past their time.
    async fn previews_keep(&self) -> Result<()> {
        let now = wh_core::now_ms();
        let first = !std::mem::replace(&mut self.preview.lock().unwrap().restored, true);
        for (s, _, revoked) in self.shares()? {
            if s.machine != self.id || revoked.is_some() {
                continue;
            }
            if s.expires_ms > 0 && now >= s.expires_ms {
                self.preview_end(
                    &RevokeRelay {
                        id: s.id.clone(),
                        session: String::new(),
                    },
                    "expired",
                )
                .await?;
                continue;
            }
            let has_gate = self.preview.lock().unwrap().gates.contains_key(&s.id);
            if first && !has_gate {
                let secret = self.gate_secrets().get(&s.id).cloned();
                if s.password && secret.is_none() {
                    // Never reopen without its password.
                    self.preview_end(
                        &RevokeRelay {
                            id: s.id.clone(),
                            session: String::new(),
                        },
                        "its password could not be restored after a restart",
                    )
                    .await?;
                    continue;
                }
                let rule = Arc::new(Rule {
                    id: s.id.clone(),
                    port: s.port,
                    expires_ms: s.expires_ms,
                    password: secret,
                    opens: Default::default(),
                    failures: Default::default(),
                });
                let gate = self.gate_open(rule).await?;
                if let Err(e) = self.exposer.expose(s.public, gate, Some(s.outside)).await {
                    tracing::warn!(link = %s.id, "could not restore the link: {e:#}");
                    self.preview_end(
                        &RevokeRelay {
                            id: s.id.clone(),
                            session: String::new(),
                        },
                        "it could not be restored after a restart",
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }
}

/// Watch this machine's ports and keep its links honest.
pub(crate) async fn watch(d: Arc<Daemon>) {
    loop {
        tokio::time::sleep(d.cfg.timing.ports).await;
        if !d.initialized() {
            continue;
        }
        if d.cfg.port_scan {
            let ports = d.ports_scan().await;
            d.preview.lock().unwrap().ports = ports;
        }
        if let Err(e) = d.ports_publish() {
            tracing::warn!("ports: {e:#}");
        }
        if let Err(e) = d.previews_keep().await {
            tracing::warn!("preview links: {e:#}");
        }
    }
}
