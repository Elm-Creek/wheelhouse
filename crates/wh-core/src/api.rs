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
    /// Tokens used so far, from the agent's own record.
    #[serde(default)]
    pub tokens: Tokens,
    #[serde(default)]
    pub model: String,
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
    /// Names the picture the human gave this machine, and changes when the
    /// picture does. Empty when it has none. The picture itself is fetched apart.
    #[serde(default)]
    pub picture: String,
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
    /// This machine was removed from the fleet: it must be reset before it can join one again.
    #[serde(default)]
    pub removed: bool,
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
    /// Set while the task is ready because its owner's machine stopped renewing the claim:
    /// that machine, the agent it was running, and the claim that lapsed.
    #[serde(default)]
    pub lapsed_from: String,
    #[serde(default)]
    pub lapsed_agent: String,
    #[serde(default)]
    pub lapsed_claim: String,
    /// The day it is due, as YYYY-MM-DD, or empty.
    #[serde(default)]
    pub due: String,
    /// Tasks that must be done before this one is started.
    #[serde(default)]
    pub after: Vec<String>,
    /// Set by the daemon when serving: those of `after` that are not done yet.
    #[serde(default)]
    pub blocked_by: Vec<String>,
    /// Set by the daemon when serving: open, and its due day has passed.
    #[serde(default)]
    pub overdue: bool,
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

/// One chat message, as the interfaces show it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ChatMessage {
    pub id: String,
    /// "fleet", "task:<id>", or "dm:<machine id>/<session id>".
    pub room: String,
    pub body: String,
    /// "human", "session", or "daemon".
    pub from_kind: String,
    #[serde(default)]
    pub from_session: String,
    #[serde(default)]
    pub from_agent: String,
    pub from_machine: String,
    #[serde(default)]
    pub from_machine_name: String,
    /// Who it is addressed to: "human", "machine:<id>", "session:<machine id>/<session id>".
    #[serde(default)]
    pub to: Vec<String>,
    /// The same, in words.
    #[serde(default)]
    pub to_names: Vec<String>,
    pub ts_ms: u64,
    /// How many agent-to-agent messages led to this one without the human.
    #[serde(default)]
    pub depth: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ChatRoom {
    pub id: String,
    pub name: String,
    pub messages: u64,
    pub last_ms: u64,
    #[serde(default)]
    pub last_body: String,
    /// Messages addressed to the human that the human has not read here.
    #[serde(default)]
    pub unread: u64,
}

/// One run of a job on one machine.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct JobRun {
    pub id: String,
    pub job: String,
    pub machine: String,
    #[serde(default)]
    pub machine_name: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub worktree: String,
    pub started_ms: u64,
    #[serde(default)]
    pub ended_ms: u64,
    /// "starting", "running", "done", "failed", or "stopped".
    pub state: String,
    /// Why it ended, when that needs saying: "token budget reached", for example.
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub tokens: u64,
    /// For a scheduled job: the time this run was due.
    #[serde(default)]
    pub slot_ms: u64,
}

/// Standing work: an idle queue entry, or a job on a machine's schedule.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Job {
    pub id: String,
    /// "idle" or "schedule".
    pub kind: String,
    pub name: String,
    pub repo: String,
    pub instructions: String,
    pub agent: String,
    /// Idle: machines allowed to run it, empty for any. Schedule: the one machine it belongs to.
    #[serde(default)]
    pub machines: Vec<String>,
    #[serde(default)]
    pub machine_names: Vec<String>,
    pub budget_tokens: u64,
    /// Idle: the least time between runs.
    #[serde(default)]
    pub min_interval_s: u64,
    /// Schedule: "every 6h", "daily 07:30", "weekdays 07:30", or "mon,thu 07:30".
    #[serde(default)]
    pub when: String,
    pub created_ms: u64,
    /// Newest first.
    #[serde(default)]
    pub runs: Vec<JobRun>,
    /// Schedule: when it is next due. Idle: the earliest it may run again.
    #[serde(default)]
    pub next_ms: u64,
    /// Schedule: the last due time passed without a run.
    #[serde(default)]
    pub missed: bool,
}

// ---- usage and quota ----

/// Token counts as the agents' own records give them.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    #[serde(default)]
    pub cache_write: u64,
    #[serde(default)]
    pub cache_read: u64,
    /// The part of `cache_write` kept for an hour, which is priced higher.
    #[serde(default)]
    pub cache_write_1h: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_write + self.cache_read
    }
    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_write += o.cache_write;
        self.cache_read += o.cache_read;
        self.cache_write_1h += o.cache_write_1h;
    }
    pub fn is_zero(&self) -> bool {
        self.total() == 0
    }
}

/// One machine's usage on one day, for one repository, agent and model.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageDay {
    /// Local date on the machine that did the work, "2026-12-10".
    pub day: String,
    #[serde(default)]
    pub repo: String,
    pub agent: String,
    #[serde(default)]
    pub model: String,
    pub tokens: Tokens,
    /// What this would cost at API list prices. None when the model's price is not known.
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub machine_name: String,
}

/// Usage of one agent session, from its own record.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionUsage {
    /// The Wheelhouse session (terminal) id, when the session ran in one we know.
    #[serde(default)]
    pub id: String,
    /// The agent's own id for the session.
    #[serde(default)]
    pub agent_session: String,
    pub agent: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub task: String,
    pub tokens: Tokens,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub machine_name: String,
    #[serde(default)]
    pub last_ms: u64,
}

/// One limit window of a subscription account.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct QuotaWindow {
    /// "5 hours", "7 days", or "spend".
    pub name: String,
    pub used_pct: f32,
    /// When the window resets, 0 if not known.
    #[serde(default)]
    pub resets_ms: u64,
}

/// What one machine knows about one agent account's limits.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Quota {
    /// "claude-code" or "codex".
    pub agent: String,
    #[serde(default)]
    pub plan: String,
    #[serde(default)]
    pub windows: Vec<QuotaWindow>,
    /// "reported" by the provider, or an "estimate" from observed usage.
    pub source: String,
    /// For an estimate: tokens seen in the last five hours and seven days.
    #[serde(default)]
    pub recent_5h: u64,
    #[serde(default)]
    pub recent_7d: u64,
    /// "ok", "expired", or "" when not checked.
    #[serde(default)]
    pub login: String,
    /// The provider said the account is rate limited right now.
    #[serde(default)]
    pub limited: bool,
    pub ts_ms: u64,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub machine_name: String,
}

impl Quota {
    /// The fullest window, 0 to 100. None when nothing is reported.
    pub fn used(&self) -> Option<f32> {
        self.windows.iter().map(|w| w.used_pct).fold(None, |a, b| Some(a.map_or(b, |a: f32| a.max(b))))
    }
    pub fn exhausted(&self) -> bool {
        self.limited || self.used().is_some_and(|u| u >= 100.0)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct TaskUsage {
    pub task: String,
    #[serde(default)]
    pub title: String,
    pub tokens: Tokens,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    pub sessions: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UsageView {
    pub days: Vec<UsageDay>,
    /// Sessions seen in the last 30 days, newest first.
    pub sessions: Vec<SessionUsage>,
    pub tasks: Vec<TaskUsage>,
    pub quota: Vec<Quota>,
    pub now_ms: u64,
    /// The person's spending limits, at API list prices; 0 means none.
    #[serde(default)]
    pub budget: Budget,
    /// Estimated cost across the fleet today and this calendar month, by this machine's date.
    #[serde(default)]
    pub spent_day_usd: f64,
    #[serde(default)]
    pub spent_month_usd: f64,
    #[serde(default)]
    pub today: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Budget {
    #[serde(default)]
    pub day_usd: f64,
    #[serde(default)]
    pub month_usd: f64,
}

// ---- alerts ----

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Alert {
    /// What it is about, such as "offline:<machine id>". One alert is open per key at a time.
    pub key: String,
    /// "offline", "session_failed", "task_failed", "waiting", "job_failed", "job_missed",
    /// "quota", "login", "disk", "memory", "handoff_failed", "reassigned".
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    /// The machine it concerns.
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub machine_name: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub task: String,
    pub raised_ms: u64,
    /// The machine that noticed.
    #[serde(default)]
    pub raised_by: String,
    #[serde(default)]
    pub cleared_ms: u64,
    #[serde(default)]
    pub acked_ms: u64,
    /// Id of the event that raised it.
    #[serde(default)]
    pub id: String,
}

impl Alert {
    pub fn open(&self) -> bool {
        self.cleared_ms == 0
    }
}

// ---- audit and approvals ----

/// One line of the timeline.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AuditEntry {
    pub id: String,
    pub ts_ms: u64,
    pub machine: String,
    pub machine_name: String,
    /// The event kind, such as "task.claimed" or "audit.command".
    pub kind: String,
    /// "session", "command", "file", "commit", "task", "handoff", "chat", "job", "alert", "approval", "fleet".
    pub category: String,
    /// "human", "daemon", or the session that did it.
    pub by: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub repo: String,
    pub text: String,
}

/// An agent stopped to ask permission for one action.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Approval {
    pub id: String,
    pub machine: String,
    #[serde(default)]
    pub machine_name: String,
    pub session: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub repo: String,
    pub tool: String,
    /// The exact command or file, with anything that looks like a secret masked.
    pub action: String,
    /// 1 routine inside the repository, 2 outside it or on the network, 3 irreversible or sensitive.
    pub tier: u8,
    /// Why it was put in that tier.
    #[serde(default)]
    pub why: String,
    pub asked_ms: u64,
    /// "", "allow", "deny", "allow_task", "rule" (allowed by a saved rule) or "local" (answered at the terminal).
    #[serde(default)]
    pub answer: String,
    #[serde(default)]
    pub answered_ms: u64,
}

/// One thing on a machine that can drift: a skill, hook, command, subagent,
/// MCP server, settings file or instruction file.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct ConfigItem {
    /// "<agent>/<kind>/<name>", the same on every machine.
    pub key: String,
    pub kind: String,
    pub agent: String,
    pub name: String,
    pub path: String,
    /// Short content hash, taken with the home directory's path replaced.
    pub hash: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub modified_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct DriftMachine {
    pub id: String,
    pub name: String,
    pub online: bool,
    /// Whether it has published an inventory.
    pub reported: bool,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct DriftCell {
    pub machine: String,
    /// Empty when the machine does not have the item.
    pub hash: String,
    pub modified_ms: u64,
    pub size: u64,
    /// Times a skill was used there in the last 30 days.
    pub uses: u32,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct DriftRow {
    pub key: String,
    pub kind: String,
    pub agent: String,
    pub name: String,
    /// One per machine that has reported, in the order of `DriftView.machines`.
    pub cells: Vec<DriftCell>,
    /// "same", "differs" or "missing" (the same wherever it exists, but absent somewhere).
    pub status: String,
    /// Machine whose copy is marked as the standard, if any.
    pub standard: String,
    pub in_profile: bool,
    pub copyable: bool,
    /// Why the answering machine will not bring a profile item in step by itself.
    pub conflict: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct VersionRow {
    pub tool: String,
    pub cells: Vec<String>,
    pub differs: bool,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct DriftView {
    pub machines: Vec<DriftMachine>,
    pub rows: Vec<DriftRow>,
    pub versions: Vec<VersionRow>,
    pub now_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct FileDiff {
    pub path: String,
    pub state: String,
    pub diff: String,
}

/// One credential on one machine. Never carries the value.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct KeyEntry {
    pub id: String,
    /// "env", "dotenv", "login", "ssh" or "cloud".
    pub kind: String,
    pub name: String,
    pub location: String,
    pub modified_ms: u64,
    /// Eight characters of a keyed hash of the value; empty when there is no value to read.
    pub fingerprint: String,
    pub status: String,
    #[serde(default)]
    pub expires_ms: u64,
    #[serde(default)]
    pub copyable: bool,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct KeyCell {
    pub present: bool,
    pub id: String,
    pub fingerprint: String,
    pub modified_ms: u64,
    pub status: String,
    pub expires_ms: u64,
    pub copyable: bool,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct KeyRow {
    pub kind: String,
    pub name: String,
    pub location: String,
    /// One per machine that has reported, in the order of `KeysView.machines`.
    pub cells: Vec<KeyCell>,
    /// "same", "differs" (fingerprints differ) or "missing" (absent somewhere).
    pub status: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct KeysView {
    pub machines: Vec<DriftMachine>,
    pub rows: Vec<KeyRow>,
    pub now_ms: u64,
}

/// A port a session's process is listening on.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Port {
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub machine_name: String,
    pub port: u16,
    pub pid: u32,
    pub command: String,
    /// Listening on this machine only, so other devices cannot reach it without a link.
    pub local_only: bool,
    pub session: String,
    pub task: String,
    pub repo: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Opener {
    /// The Tailscale user on the private network; otherwise the address.
    pub who: String,
    pub count: u32,
    pub last_ms: u64,
}

/// A shared link to a dev server.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Preview {
    pub id: String,
    pub machine: String,
    pub machine_name: String,
    pub port: u16,
    pub public: bool,
    pub url: String,
    /// 0 when the link does not end by itself.
    pub expires_ms: u64,
    pub password: bool,
    pub session: String,
    pub task: String,
    pub repo: String,
    pub shared_ms: u64,
    pub shared_by: String,
    pub opened: Vec<Opener>,
    pub ended_ms: u64,
    pub ended_why: String,
}

/// One shared memory: a short note every agent on the fleet may be shown once
/// the human has approved it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Memory {
    pub id: String,
    pub text: String,
    /// "global", "repo" or "machine".
    pub scope: String,
    /// The repository a "repo" note is about.
    #[serde(default)]
    pub repo: String,
    /// The machine a "machine" note is about.
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub machine_name: String,
    /// "held" (waiting for review), "approved", "rejected" or "deleted".
    pub status: String,
    /// "human", or "session" for a note an agent proposed.
    pub from_kind: String,
    #[serde(default)]
    pub from_session: String,
    #[serde(default)]
    pub from_agent: String,
    pub from_machine: String,
    #[serde(default)]
    pub from_machine_name: String,
    /// The task the proposing session held.
    #[serde(default)]
    pub task: String,
    pub created_ms: u64,
    /// When the human approved, rejected or deleted it.
    #[serde(default)]
    pub decided_ms: u64,
    /// The human changed the words after it was proposed.
    #[serde(default)]
    pub edited: bool,
    /// The last day agents are given it, as YYYY-MM-DD, or empty for no end.
    #[serde(default)]
    pub expires: String,
    /// Set when serving: its last day has passed, so agents no longer get it.
    #[serde(default)]
    pub expired: bool,
    /// Set when serving: how many times agents were given it, on all machines, and when last.
    #[serde(default)]
    pub used: u64,
    #[serde(default)]
    pub used_ms: u64,
    /// Set when serving: other approved notes for the same place that share most of its words.
    /// They may repeat or contradict each other; a person has to read them to tell.
    #[serde(default)]
    pub overlaps: Vec<String>,
}

/// One computer on the private network, as this machine sees it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NetworkHost {
    /// Its name on the network.
    pub host: String,
    /// Where its daemon would answer.
    pub addr: String,
    pub os: String,
    pub online: bool,
    /// "member": in this fleet. "ready": runs Wheelhouse, in no fleet.
    /// "other_fleet": runs Wheelhouse, in a fleet that is not this machine's.
    /// "removed": was removed from this fleet. "none": no Wheelhouse answered.
    /// "offline": off or asleep, so nothing is known.
    pub state: String,
    /// What its daemon calls itself, when one answered.
    pub name: String,
    pub version: String,
    pub machine_id: String,
    /// The fleet it is in, when it is not this one.
    pub fleet_name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NetworkView {
    /// "tailscale", or "fixed" where there is nothing to look at.
    pub network: String,
    /// Why the network could not be read, if it could not.
    pub error: String,
    pub hosts: Vec<NetworkHost>,
    /// Members of this fleet that are no longer on the network at all.
    pub missing: Vec<String>,
    pub checked_ms: u64,
}
