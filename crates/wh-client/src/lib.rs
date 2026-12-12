//! Client for the daemon's local API. The CLI and the desktop app both use
//! this; it speaks HTTP over the daemon's Unix socket.

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use wh_core::api::{ApiError, FleetView, LogDigest, PairCode, Status};
use wh_core::Event;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the Wheelhouse daemon is not running (no answer on {0})")]
    NotRunning(String),
    #[error("{0}")]
    Api(String),
    #[error("talking to the daemon: {0}")]
    Transport(String),
}

pub type Result<T> = std::result::Result<T, ClientError>;

/// The agent session a command is running inside, if any.
#[derive(Clone, Debug)]
pub struct Identity {
    pub session: String,
    pub agent: String,
}

impl Identity {
    /// Find the agent this process was started by: the nearest parent
    /// process that is a known agent program. The session id is the Rex
    /// terminal it runs in plus its process id, which is how the daemon names
    /// the same session. WHEELHOUSE_SESSION overrides the search.
    pub fn detect() -> Option<Self> {
        match std::env::var("WHEELHOUSE_SESSION") {
            Ok(s) if !s.is_empty() => return Some(Self { session: s, agent: std::env::var("WHEELHOUSE_AGENT").unwrap_or_default() }),
            // An empty value asks to act as the human. That is honoured only where no agent is
            // found above this process: an agent cannot make itself the human by clearing a variable.
            Ok(_) => return Self::from_ancestors(),
            Err(_) => {}
        }
        Self::from_ancestors()
    }

    fn from_ancestors() -> Option<Self> {
        let mut pid = std::process::id().to_string();
        for _ in 0..16 {
            let out = std::process::Command::new("/bin/ps").args(["-o", "ppid=,args=", "-p", &pid]).output().ok()?;
            let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let (ppid, args) = line.split_once(char::is_whitespace)?;
            let words: Vec<&str> = args.split_whitespace().collect();
            if let Some(agent) = wh_core::agent_of_command(&words) {
                let tmux = std::env::var("TMUX_PANE").ok().and_then(|p| p.strip_prefix('%').map(|n| format!("tmux:{n}")));
                let session = match std::env::var("REX_BLOCK") {
                    Ok(block) if !block.is_empty() => format!("{block}#{pid}"),
                    _ => match tmux {
                        Some(pane) => format!("{pane}#{pid}"),
                        None => format!("pid:{pid}"),
                    },
                };
                return Some(Self { session, agent: agent.to_string() });
            }
            if ppid.trim() == "1" || ppid.trim() == "0" {
                return None;
            }
            pid = ppid.trim().to_string();
        }
        None
    }
}

#[derive(Clone)]
pub struct Client {
    socket: PathBuf,
    identity: Option<Identity>,
}

impl Client {
    /// Client for the daemon whose data directory is `home`.
    pub fn new(home: &Path) -> Self {
        Self { socket: wh_core::paths::socket(home), identity: None }
    }

    /// Act as an agent session rather than as the human.
    pub fn acting_as(mut self, identity: Option<Identity>) -> Self {
        self.identity = identity;
        self
    }

    pub fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    /// Client for this user's default daemon.
    pub fn local() -> Self {
        Self::new(&wh_core::paths::home())
    }

    async fn request<T: DeserializeOwned>(&self, method: &str, path: &str, body: Option<Vec<u8>>) -> Result<T> {
        let t = |e: &dyn std::fmt::Display| ClientError::Transport(e.to_string());
        let stream = tokio::net::UnixStream::connect(&self.socket).await.map_err(|_| ClientError::NotRunning(self.socket.display().to_string()))?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.map_err(|e| t(&e))?;
        tokio::spawn(conn);
        let mut builder = hyper::Request::builder().method(method).uri(path).header("host", "wheelhoused").header("content-type", "application/json");
        if let Some(id) = &self.identity {
            builder = builder.header("x-wh-session", &id.session).header("x-wh-agent", &id.agent);
        }
        let req = builder
            .body(Full::new(Bytes::from(body.unwrap_or_default())))
            .map_err(|e| t(&e))?;
        let resp = sender.send_request(req).await.map_err(|e| t(&e))?;
        let status = resp.status();
        let bytes = resp.into_body().collect().await.map_err(|e| t(&e))?.to_bytes();
        if !status.is_success() {
            let msg = serde_json::from_slice::<ApiError>(&bytes).map(|e| e.error).unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned());
            return Err(ClientError::Api(msg));
        }
        serde_json::from_slice(&bytes).map_err(|e| t(&e))
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.request("GET", path, None).await
    }

    pub async fn post<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let bytes = serde_json::to_vec(body).map_err(|e| ClientError::Transport(e.to_string()))?;
        self.request("POST", path, Some(bytes)).await
    }

    pub async fn delete<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.request("DELETE", path, None).await
    }

    pub async fn status(&self) -> Result<Status> {
        self.get("/v1/status").await
    }

    pub async fn fleet(&self) -> Result<FleetView> {
        self.get("/v1/fleet").await
    }

    pub async fn init(&self, fleet_name: &str) -> Result<Status> {
        self.post("/v1/init", &json!({"fleet_name": fleet_name})).await
    }

    pub async fn pair_code(&self) -> Result<PairCode> {
        self.post("/v1/pair/code", &json!({})).await
    }

    pub async fn join(&self, addr: &str, code: &str) -> Result<Value> {
        self.post("/v1/join", &json!({"addr": addr, "code": code})).await
    }

    pub async fn network(&self) -> Result<wh_core::api::NetworkView> {
        self.get("/v1/network?fresh=true").await
    }

    pub async fn discover(&self) -> Result<Value> {
        self.get("/v1/discover").await
    }

    pub async fn events(&self, kind: &str, limit: usize) -> Result<Vec<Event>> {
        self.get(&format!("/v1/events?kind={kind}&limit={limit}")).await
    }

    pub async fn digest(&self) -> Result<LogDigest> {
        self.get("/v1/log/digest").await
    }

    pub async fn verify(&self) -> Result<Value> {
        self.get("/v1/log/verify").await
    }

    pub async fn tags(&self, add: &[String], remove: &[String]) -> Result<Value> {
        self.post("/v1/machine/tags", &json!({"add": add, "remove": remove})).await
    }

    pub async fn reset(&self) -> Result<Value> {
        self.post("/v1/reset", &json!({})).await
    }

    pub async fn remove_machine(&self, machine: &str) -> Result<Value> {
        self.post("/v1/machines/remove", &json!({"machine": machine})).await
    }
}
