//! The session layer: whatever keeps agent sessions alive on a machine and
//! can say what each one is doing. Rex is the first adapter.

use anyhow::Result;
use async_trait::async_trait;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use wh_core::api::Session;

#[async_trait]
pub trait SessionAdapter: Send + Sync {
    fn name(&self) -> &'static str;
    /// Every agent session on this machine right now.
    async fn list(&self) -> Result<Vec<Session>>;
}

/// No session layer: the machine reports metrics only.
pub struct NoSessions;

#[async_trait]
impl SessionAdapter for NoSessions {
    fn name(&self) -> &'static str {
        "none"
    }
    async fn list(&self) -> Result<Vec<Session>> {
        Ok(vec![])
    }
}

/// Fixed list supplied by a test.
#[derive(Default)]
pub struct FakeSessions(pub Mutex<Vec<Session>>);

#[async_trait]
impl SessionAdapter for FakeSessions {
    fn name(&self) -> &'static str {
        "fake"
    }
    async fn list(&self) -> Result<Vec<Session>> {
        Ok(self.0.lock().unwrap().clone())
    }
}

/// Map a program name, as a process or a status report gives it, to an agent type.
pub fn agent_type(name: &str) -> Option<&'static str> {
    let base = name.rsplit('/').next().unwrap_or(name).trim_start_matches('-').to_ascii_lowercase();
    match base.as_str() {
        "claude" | "claude-code" => Some("claude-code"),
        "codex" | "codex-cli" => Some("codex"),
        "gemini" | "gemini-cli" => Some("gemini"),
        "opencode" => Some("opencode"),
        "aider" => Some("aider"),
        _ => None,
    }
}

pub struct Rex {
    bin: String,
    git: Mutex<HashMap<String, (Instant, String, String)>>,
}

#[derive(Deserialize)]
struct RexSessions {
    #[serde(default)]
    sessions: Vec<RexSession>,
}
#[derive(Deserialize)]
struct RexSession {
    session_id: String,
}
#[derive(Deserialize)]
struct RexBlocks {
    #[serde(default)]
    blocks: Vec<RexBlock>,
}
#[derive(Deserialize)]
struct RexBlock {
    block_id: String,
    #[serde(default)]
    flavor: String,
}
#[derive(Deserialize, Default)]
struct RexProcess {
    foreground: Option<RexProc>,
    #[serde(default)]
    ancestors: Vec<RexProc>,
}
#[derive(Deserialize, Clone)]
struct RexProc {
    pid: i64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    argv0: String,
    #[serde(default)]
    invoked_path: String,
    #[serde(default)]
    cwd: String,
}
#[derive(Deserialize, Default)]
struct RexStatus {
    #[serde(default)]
    records: Vec<RexRecord>,
}
#[derive(Deserialize)]
struct RexRecord {
    state: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    effective_app: String,
    #[serde(default)]
    msg: String,
    #[serde(default)]
    updated_at: String,
    owner: Option<RexOwner>,
}
#[derive(Deserialize)]
struct RexOwner {
    pid: i64,
}
#[derive(Deserialize, Default)]
struct RexTitle {
    #[serde(default)]
    title: String,
}

const CALL: Duration = Duration::from_secs(5);

impl Rex {
    pub fn detect() -> Option<Self> {
        let bin = crate::find_program("rex")?;
        Some(Self { bin: bin.to_string_lossy().into_owned(), git: Mutex::new(HashMap::new()) })
    }

    async fn call<T: for<'de> Deserialize<'de> + Default>(&self, block: &str, method: &str) -> T {
        match crate::run(&self.bin, &["--autostart=false", "block", "call", "-b", block, method], CALL).await {
            Ok(out) => serde_json::from_str(&out).unwrap_or_default(),
            Err(_) => T::default(),
        }
    }

    /// Repository name and branch for a directory, cached briefly.
    async fn git_info(&self, cwd: &str) -> (String, String) {
        if cwd.is_empty() {
            return (String::new(), String::new());
        }
        if let Some((at, repo, branch)) = self.git.lock().unwrap().get(cwd) {
            if at.elapsed() < Duration::from_secs(15) {
                return (repo.clone(), branch.clone());
            }
        }
        let top = crate::run("git", &["-C", cwd, "rev-parse", "--show-toplevel"], CALL).await.unwrap_or_default();
        let repo = top.trim().rsplit('/').next().unwrap_or("").to_string();
        let branch = if repo.is_empty() {
            String::new()
        } else {
            crate::run("git", &["-C", cwd, "symbolic-ref", "--short", "-q", "HEAD"], CALL).await.map(|s| s.trim().to_string()).unwrap_or_default()
        };
        self.git.lock().unwrap().insert(cwd.to_string(), (Instant::now(), repo.clone(), branch.clone()));
        (repo, branch)
    }

    async fn inspect(&self, block: &str) -> Option<Session> {
        let (proc_, status): (RexProcess, RexStatus) = tokio::join!(self.call(block, "process"), self.call(block, "program_status"));
        // The agent is the foreground program, or a parent of it while the
        // agent runs a tool in the terminal.
        let candidates = proc_.foreground.iter().chain(proc_.ancestors.iter());
        let found = candidates
            .filter_map(|p| [&p.argv0, &p.invoked_path, &p.name].into_iter().find_map(|n| agent_type(n)).map(|a| (a, p.clone())))
            .next();
        let (agent, p) = found?;
        let record = status
            .records
            .iter()
            .find(|r| agent_type(&r.effective_app) == Some(agent) && r.owner.as_ref().map_or(true, |o| o.pid == p.pid));
        let (state, waiting_on, msg, updated) = match record {
            Some(r) => {
                let state = match r.state.as_str() {
                    "working" => "working",
                    "blocked" => "waiting",
                    "done" => "done",
                    "error" => "failed",
                    _ => "idle",
                };
                let ms = chrono::DateTime::parse_from_rfc3339(&r.updated_at).map(|t| t.timestamp_millis() as u64).unwrap_or(0);
                (state, if state == "waiting" { r.kind.clone() } else { String::new() }, r.msg.clone(), ms)
            }
            None => ("idle", String::new(), String::new(), 0),
        };
        let title: RexTitle = self.call(block, "title").await;
        let (repo, branch) = self.git_info(&p.cwd).await;
        Some(Session {
            id: format!("{block}#{}", p.pid),
            agent: agent.to_string(),
            state: state.to_string(),
            waiting_on,
            title: title.title,
            msg,
            cwd: p.cwd,
            repo,
            branch,
            started_ms: 0,
            last_activity_ms: updated,
        })
    }
}

#[async_trait]
impl SessionAdapter for Rex {
    fn name(&self) -> &'static str {
        "rex"
    }

    async fn list(&self) -> Result<Vec<Session>> {
        // Never start a Rex server just to look: no server means no sessions.
        let out = match crate::run(&self.bin, &["--autostart=false", "ls", "--json"], CALL).await {
            Ok(o) => o,
            Err(_) => return Ok(vec![]),
        };
        let sessions: RexSessions = serde_json::from_str(&out)?;
        let mut blocks = Vec::new();
        for s in sessions.sessions {
            let out = crate::run(&self.bin, &["--autostart=false", "block", "ls", "-s", &s.session_id, "--json", "--short=false"], CALL).await?;
            let b: RexBlocks = serde_json::from_str(&out)?;
            blocks.extend(b.blocks.into_iter().filter(|b| b.flavor.contains("terminal")).map(|b| b.block_id));
        }
        let found = futures::future::join_all(blocks.iter().map(|b| self.inspect(b))).await;
        Ok(found.into_iter().flatten().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_agents_by_name() {
        assert_eq!(agent_type("/Users/x/.local/bin/claude"), Some("claude-code"));
        assert_eq!(agent_type("claude-code"), Some("claude-code"));
        assert_eq!(agent_type("codex"), Some("codex"));
        assert_eq!(agent_type("-zsh"), None);
        assert_eq!(agent_type("2.1.341"), None);
    }
}
