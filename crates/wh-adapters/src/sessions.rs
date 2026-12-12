//! The session layer: whatever keeps agent sessions alive on a machine and
//! can say what each one is doing. Rex is the first adapter.

use anyhow::Result;
use async_trait::async_trait;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use wh_core::api::Session;

#[async_trait]
pub trait SessionAdapter: Send + Sync {
    fn name(&self) -> &'static str;
    /// Every agent session on this machine right now.
    async fn list(&self) -> Result<Vec<Session>>;
    /// Type a line into a session and press Enter, as the human would.
    async fn send(&self, session: &str, text: &str) -> Result<()>;
    /// Press one key in a session: "enter" or "escape".
    async fn key(&self, _session: &str, _key: &str) -> Result<()> {
        anyhow::bail!("this machine cannot type into sessions")
    }
    /// Start a program in a new terminal in `cwd`. Returns the id of the
    /// terminal, which is also the prefix of the session id that appears in it.
    async fn start(&self, cwd: &Path, argv: &[String], label: &str) -> Result<String>;
    /// Ask the agent in a session to exit. The terminal may stay open.
    async fn stop(&self, session: &str) -> Result<()>;
    /// What a session's terminal shows: its last `lines` lines of text.
    async fn screen(&self, _session: &str, _lines: usize) -> Result<String> {
        anyhow::bail!("this machine cannot read a session's terminal")
    }
    /// Tokens a session has used since `since_ms`, where its agent keeps records we can read.
    async fn usage(&self, session: &Session, since_ms: u64) -> Option<crate::usage::Usage> {
        match session.agent.as_str() {
            "claude-code" => {
                let cwd = std::path::PathBuf::from(&session.cwd);
                tokio::task::spawn_blocking(move || crate::usage::claude(&cwd, since_ms)).await.ok().flatten()
            }
            _ => None,
        }
    }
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
    async fn send(&self, _: &str, _: &str) -> Result<()> {
        anyhow::bail!("this machine has no session layer")
    }
    async fn start(&self, _: &Path, _: &[String], _: &str) -> Result<String> {
        anyhow::bail!("this machine has no session layer, so it cannot start an agent")
    }
    async fn stop(&self, _: &str) -> Result<()> {
        Ok(())
    }
}

/// A session layer for tests: a list the test sets, and a record of what
/// the daemon asked it to do.
#[derive(Default)]
pub struct FakeSessions {
    pub list: Mutex<Vec<Session>>,
    pub sent: Mutex<Vec<(String, String)>>,
    pub started: Mutex<Vec<(std::path::PathBuf, Vec<String>)>>,
    pub stopped: Mutex<Vec<String>>,
    /// What `usage` answers, by session id.
    pub usage: Mutex<HashMap<String, crate::usage::Usage>>,
}

#[async_trait]
impl SessionAdapter for FakeSessions {
    fn name(&self) -> &'static str {
        "fake"
    }
    async fn list(&self) -> Result<Vec<Session>> {
        Ok(self.list.lock().unwrap().clone())
    }
    async fn send(&self, session: &str, text: &str) -> Result<()> {
        self.sent.lock().unwrap().push((session.to_string(), text.to_string()));
        Ok(())
    }
    async fn start(&self, cwd: &Path, argv: &[String], _: &str) -> Result<String> {
        let mut started = self.started.lock().unwrap();
        started.push((cwd.to_path_buf(), argv.to_vec()));
        let block = format!("block:fake-{}", started.len());
        // The new agent shows up in the list, as it would in a real terminal.
        self.list.lock().unwrap().push(Session { id: format!("{block}#1"), agent: agent_type(&argv[0]).unwrap_or("agent").into(), state: "working".into(), cwd: cwd.display().to_string(), ..Default::default() });
        Ok(block)
    }
    async fn key(&self, session: &str, key: &str) -> Result<()> {
        self.sent.lock().unwrap().push((session.to_string(), format!("<{key}>")));
        Ok(())
    }
    async fn screen(&self, session: &str, lines: usize) -> Result<String> {
        Ok((1..=lines.min(3)).map(|i| format!("{session} line {i}")).collect::<Vec<_>>().join("\n"))
    }
    async fn stop(&self, session: &str) -> Result<()> {
        self.stopped.lock().unwrap().push(session.to_string());
        self.list.lock().unwrap().retain(|s| s.id != session);
        Ok(())
    }
    async fn usage(&self, session: &Session, _: u64) -> Option<crate::usage::Usage> {
        self.usage.lock().unwrap().get(&session.id).cloned()
    }
}

pub use wh_core::agent_type;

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
            ..Default::default()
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

    async fn send(&self, session: &str, text: &str) -> Result<()> {
        let block = block_of(session);
        // One line: a newline inside the text would submit it early.
        let line = text.replace(['\n', '\r'], " ");
        crate::run(&self.bin, &["--autostart=false", "send", "-b", block, &line], CALL).await?;
        // Give the program a moment to take the paste before Enter.
        tokio::time::sleep(Duration::from_millis(400)).await;
        crate::run(&self.bin, &["--autostart=false", "send-key", "-b", block, "enter"], CALL).await?;
        Ok(())
    }

    async fn key(&self, session: &str, key: &str) -> Result<()> {
        let block = block_of(session);
        crate::run(&self.bin, &["--autostart=false", "send-key", "-b", block, key], CALL).await?;
        Ok(())
    }

    async fn start(&self, cwd: &Path, argv: &[String], label: &str) -> Result<String> {
        let cwd = cwd.to_string_lossy();
        let have_session = crate::run(&self.bin, &["ls", "-q"], CALL).await.map(|o| !o.trim().is_empty()).unwrap_or(false);
        let mut args: Vec<&str> = if have_session {
            vec!["run", "--focus=false", "--keep-open", "--cwd", &cwd, "--label", label, "--json", "--"]
        } else {
            // A machine nobody is sitting at may have no session yet.
            vec!["new", "wheelhouse", "--keep-open", "--cwd", &cwd, "--json", "--"]
        };
        args.extend(argv.iter().map(|a| a.as_str()));
        let out = crate::run(&self.bin, &args, Duration::from_secs(20)).await?;
        let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| anyhow::anyhow!("unexpected answer from rex: {e}"))?;
        find_block_id(&v).ok_or_else(|| anyhow::anyhow!("rex started the program but did not say in which terminal"))
    }

    async fn stop(&self, session: &str) -> Result<()> {
        self.send(session, "/exit").await
    }

    async fn screen(&self, session: &str, lines: usize) -> Result<String> {
        let out = crate::run(&self.bin, &["--autostart=false", "capture", "-b", block_of(session), "--trim"], CALL).await?;
        let all: Vec<&str> = out.lines().collect();
        Ok(all[all.len().saturating_sub(lines)..].join("\n"))
    }
}

fn block_of(session: &str) -> &str {
    session.split('#').next().unwrap_or(session)
}

/// The first "block:…" id anywhere in a JSON answer.
fn find_block_id(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) if s.starts_with("block:") => Some(s.clone()),
        serde_json::Value::Array(a) => a.iter().find_map(find_block_id),
        serde_json::Value::Object(o) => o.get("block_id").and_then(find_block_id).or_else(|| o.values().find_map(find_block_id)),
        _ => None,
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
