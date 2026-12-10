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
