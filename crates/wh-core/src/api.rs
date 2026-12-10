//! View types served by the daemon's local API and shared by every client.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Metrics {
    pub ts_ms: u64,
    pub cpu_pct: f32,
    pub load1: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disk_used: u64,
    pub disk_total: u64,
    /// "nominal", "throttled", or "unknown".
    pub thermal: String,
    #[serde(default)]
    pub models: Vec<LoadedModel>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LoadedModel {
    pub name: String,
    pub bytes: u64,
}

/// One 5-minute rollup point.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Rollup {
    pub ts_ms: u64,
    pub cpu_pct: f32,
    pub mem_pct: f32,
}

/// What a machine says about itself every few seconds.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Heartbeat {
    pub ts_ms: u64,
    pub name: String,
    pub os: String,
    pub arch: String,
    pub hardware: String,
    pub version: String,
    pub addrs: Vec<String>,
    pub tags: Vec<String>,
    pub session_adapter: String,
    /// Agent programs installed here, such as "claude-code" and "codex".
    #[serde(default)]
    pub agents: Vec<String>,
    /// Outside trackers this machine holds a credential for.
    #[serde(default)]
    pub providers: Vec<String>,
    /// Which apps are installed: "tasks", "control".
    #[serde(default)]
    pub apps: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub id: String,
    /// "claude-code", "codex", or another agent name.
    pub agent: String,
    /// "working", "waiting", "idle", "done", or "failed".
    pub state: String,
    /// For a waiting session: "permission", "question", "auth", or "".
    #[serde(default)]
    pub waiting_on: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub msg: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub started_ms: u64,
    #[serde(default)]
    pub last_activity_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionView {
    #[serde(flatten)]
    pub session: Session,
    pub machine_id: String,
    pub machine_name: String,
    /// The task this session holds, if any.
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub task_title: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MachineView {
    pub id: String,
    pub name: String,
    pub is_self: bool,
    /// "online", "degraded", or "offline".
    pub status: String,
    /// Why a machine is degraded, in plain words. Empty otherwise.
    pub status_reason: String,
    /// Milliseconds since this daemon last received a heartbeat; None if never.
    pub last_seen_ago_ms: Option<u64>,
    pub os: String,
    pub arch: String,
    pub hardware: String,
    pub version: String,
    pub addrs: Vec<String>,
    pub tags: Vec<String>,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub session_adapter: String,
    pub metrics: Option<Metrics>,
    pub day: Vec<Rollup>,
    pub session_counts: BTreeMap<String, u32>,
    pub events: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FleetView {
    pub fleet_id: String,
    pub fleet_name: String,
    pub self_id: String,
    pub now_ms: u64,
    pub machines: Vec<MachineView>,
    pub sessions: Vec<SessionView>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Status {
    pub initialized: bool,
    pub machine_id: String,
    pub name: String,
    pub version: String,
    pub fleet_id: String,
    pub fleet_name: String,
    pub listen: String,
    pub members: u32,
    pub events: u64,
    pub keystore: String,
    #[serde(default)]
    pub apps: Vec<String>,
}

/// A fingerprint of the whole replicated log. Two machines hold identical
/// logs exactly when their digests match.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogDigest {
    pub digest: String,
    pub events: u64,
    /// origin -> (last seq, hash of last event)
    pub heads: BTreeMap<String, (u64, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairCode {
    pub code: String,
    pub expires_in_s: u64,
    pub addrs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}

// ---- tasks ----

pub const TASK_STATUSES: [&str; 7] = ["backlog", "ready", "claimed", "in_progress", "needs_review", "done", "failed"];

/// A pointer from a task to a ticket or error in an outside system.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct TaskLink {
    /// "github", "linear", "jira", "gitlab", "sentry", or "url".
    pub provider: String,
    /// The provider's own id for the item, such as "owner/repo#12" or "ENG-431".
    #[serde(default)]
    pub reference: String,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub assignee: String,
    /// When the outside item last changed, as the provider reports it.
    #[serde(default)]
    pub updated: String,
    /// When this snapshot was taken.
    #[serde(default)]
    pub fetched_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskComment {
    pub by: String,
    pub machine: String,
    pub ts_ms: u64,
    pub body: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct TaskOwner {
    /// "session" or "human".
    pub kind: String,
    /// For a session: its id, or the id of the terminal block it runs in.
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub agent: String,
    pub machine: String,
    /// Id of the event that gave this owner the task.
    pub claim: String,
    pub since_ms: u64,
}

/// A claim that arrived after another had already won.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LostClaim {
    pub session: String,
    pub machine: String,
    pub ts_ms: u64,
    pub won_by: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub repo: String,
    pub status: String,
    /// 0 urgent, 1 high, 2 normal, 3 low.
    pub priority: u8,
    /// Role tags a machine must have to take this task.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub parent: String,
    pub owner: Option<TaskOwner>,
    /// The machine that last worked on it, kept after release or completion.
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub sessions: Vec<String>,
    #[serde(default)]
    pub links: Vec<TaskLink>,
    #[serde(default)]
    pub comments: Vec<TaskComment>,
    #[serde(default)]
    pub lost_claims: Vec<LostClaim>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub handoff_note: String,
    /// Picked up by another machine without asking if its owner goes dark.
    #[serde(default)]
    pub auto_reassign: bool,
    pub created_by: String,
    pub created_ms: u64,
    pub updated_ms: u64,
    /// Set by the daemon when serving: an outside ticket is closed while the task is still open.
    #[serde(default)]
    pub mismatch: String,
}

/// Progress of one "Send to": moving a session, and its task, to another machine.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Handoff {
    pub id: String,
    /// "running", "done", or "failed".
    pub state: String,
    pub steps: Vec<String>,
    #[serde(default)]
    pub error: String,
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub new_session: String,
    #[serde(default)]
    pub worktree: String,
    pub started_ms: u64,
}
