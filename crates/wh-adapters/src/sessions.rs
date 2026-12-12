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

/// tmux as the session layer, for machines without Rex. A session is an
/// agent running in a tmux pane; its terminal id is "tmux:" and the pane's
/// number. tmux knows nothing about what an agent is doing, so a session is
/// "working" while its pane has produced output in the last few seconds and
/// "idle" otherwise; it is never shown as waiting.
pub struct Tmux {
    bin: String,
    /// A server of its own, for tests. `None` is the user's server.
    socket: Option<String>,
    git: Mutex<HashMap<String, (Instant, String, String)>>,
}

/// One line of `ps`: a process, its parent and its command.
struct Proc {
    pid: i64,
    ppid: i64,
    argv0: String,
    /// The second word of the command: the script, when the first is an interpreter.
    argv1: String,
}

impl Proc {
    fn agent(&self) -> Option<&'static str> {
        const INTERPRETERS: [&str; 6] = ["node", "bun", "deno", "sh", "bash", "zsh"];
        let base = self.argv0.rsplit('/').next().unwrap_or("");
        agent_type(&self.argv0).or_else(|| if INTERPRETERS.contains(&base) { agent_type(&self.argv1) } else { None })
    }
}

/// A pane as tmux lists it.
#[derive(Debug, PartialEq)]
struct Pane {
    id: String,
    pid: i64,
    cwd: String,
    title: String,
    activity_s: u64,
}

fn parse_panes(out: &str) -> Vec<Pane> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let id = f.first()?.strip_prefix('%')?;
            Some(Pane { id: format!("tmux:{id}"), pid: f.get(1)?.parse().ok()?, cwd: f.get(2).unwrap_or(&"").to_string(), title: f.get(4).unwrap_or(&"").to_string(), activity_s: f.get(3).and_then(|a| a.parse().ok()).unwrap_or(0) })
        })
        .collect()
}

fn parse_procs(out: &str) -> Vec<Proc> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some(Proc { pid: f.next()?.parse().ok()?, ppid: f.next()?.parse().ok()?, argv0: f.next().unwrap_or("").to_string(), argv1: f.next().unwrap_or("").to_string() })
        })
        .collect()
}

/// The agent running in a pane: the nearest descendant of the pane's shell
/// that is a known agent program.
fn agent_in(procs: &[Proc], root: i64) -> Option<(&'static str, i64)> {
    let mut level = vec![root];
    for _ in 0..8 {
        if let Some(found) = level.iter().find_map(|pid| procs.iter().find(|p| p.pid == *pid).and_then(|p| p.agent().map(|a| (a, p.pid)))) {
            return Some(found);
        }
        level = procs.iter().filter(|p| level.contains(&p.ppid)).map(|p| p.pid).collect();
        if level.is_empty() {
            break;
        }
    }
    None
}

/// "tmux:3#812" or "tmux:3" to the name tmux knows the pane by, "%3".
fn pane_of(session: &str) -> Result<String> {
    let n = block_of(session).strip_prefix("tmux:").filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    n.map(|n| format!("%{n}")).ok_or_else(|| anyhow::anyhow!("{session} is not a tmux session"))
}

impl Tmux {
    pub fn detect() -> Option<Self> {
        let bin = crate::find_program("tmux")?;
        Some(Self { bin: bin.to_string_lossy().into_owned(), socket: None, git: Mutex::new(HashMap::new()) })
    }

    async fn tmux(&self, args: &[&str], wait: Duration) -> Result<String> {
        let mut all: Vec<&str> = Vec::new();
        if let Some(s) = &self.socket {
            all.extend(["-S", s.as_str()]);
        }
        all.extend(args);
        crate::run(&self.bin, &all, wait).await
    }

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
        let branch = if repo.is_empty() { String::new() } else { crate::run("git", &["-C", cwd, "symbolic-ref", "--short", "-q", "HEAD"], CALL).await.map(|s| s.trim().to_string()).unwrap_or_default() };
        self.git.lock().unwrap().insert(cwd.to_string(), (Instant::now(), repo.clone(), branch.clone()));
        (repo, branch)
    }
}

#[async_trait]
impl SessionAdapter for Tmux {
    fn name(&self) -> &'static str {
        "tmux"
    }

    async fn list(&self) -> Result<Vec<Session>> {
        // No server running means no sessions; that is not an error.
        let out = match self.tmux(&["list-panes", "-a", "-F", "#{pane_id}\t#{pane_pid}\t#{pane_current_path}\t#{window_activity}\t#{pane_title}"], CALL).await {
            Ok(o) => o,
            Err(_) => return Ok(vec![]),
        };
        let panes = parse_panes(&out);
        if panes.is_empty() {
            return Ok(vec![]);
        }
        let procs = parse_procs(&crate::run("/bin/ps", &["-axo", "pid=,ppid=,args="], CALL).await.unwrap_or_default());
        let now_s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let mut found = Vec::new();
        for p in panes {
            let Some((agent, pid)) = agent_in(&procs, p.pid) else { continue };
            let (repo, branch) = self.git_info(&p.cwd).await;
            let quiet_s = now_s.saturating_sub(p.activity_s);
            found.push(Session {
                id: format!("{}#{pid}", p.id),
                agent: agent.to_string(),
                state: if p.activity_s > 0 && quiet_s < 8 { "working" } else { "idle" }.to_string(),
                title: p.title,
                cwd: p.cwd,
                repo,
                branch,
                last_activity_ms: p.activity_s * 1000,
                ..Default::default()
            });
        }
        Ok(found)
    }

    async fn send(&self, session: &str, text: &str) -> Result<()> {
        let pane = pane_of(session)?;
        let line = text.replace(['\n', '\r'], " ");
        // -l types the text as it is, so a word such as "Enter" is not taken for a key.
        self.tmux(&["send-keys", "-t", &pane, "-l", "--", &line], CALL).await?;
        tokio::time::sleep(Duration::from_millis(400)).await;
        self.tmux(&["send-keys", "-t", &pane, "Enter"], CALL).await?;
        Ok(())
    }

    async fn key(&self, session: &str, key: &str) -> Result<()> {
        let name = match key {
            "enter" => "Enter",
            "escape" => "Escape",
            other => anyhow::bail!("{other} is not a key Wheelhouse presses"),
        };
        self.tmux(&["send-keys", "-t", &pane_of(session)?, name], CALL).await?;
        Ok(())
    }

    async fn start(&self, cwd: &Path, argv: &[String], label: &str) -> Result<String> {
        let cwd = cwd.to_string_lossy();
        let have_server = self.tmux(&["list-sessions"], CALL).await.map(|o| !o.trim().is_empty()).unwrap_or(false);
        // A window's name cannot hold a dot or a colon.
        let name: String = label.chars().map(|c| if c == '.' || c == ':' { '-' } else { c }).take(40).collect();
        let name = if name.is_empty() { "wheelhouse".to_string() } else { name };
        let mut args: Vec<&str> = if have_server { vec!["new-window", "-d", "-P", "-F", "#{pane_id}", "-c", &cwd, "-n", &name, "--"] } else { vec!["new-session", "-d", "-P", "-F", "#{pane_id}", "-s", "wheelhouse", "-c", &cwd, "-n", &name, "--"] };
        args.extend(argv.iter().map(|a| a.as_str()));
        let out = self.tmux(&args, Duration::from_secs(20)).await?;
        let id = out.trim().strip_prefix('%').ok_or_else(|| anyhow::anyhow!("tmux started the program but did not say in which pane"))?;
        Ok(format!("tmux:{id}"))
    }

    async fn stop(&self, session: &str) -> Result<()> {
        self.send(session, "/exit").await
    }

    async fn screen(&self, session: &str, lines: usize) -> Result<String> {
        let from = format!("-{}", lines.max(1));
        let out = self.tmux(&["capture-pane", "-p", "-t", &pane_of(session)?, "-S", &from], CALL).await?;
        let all: Vec<&str> = out.trim_end().lines().collect();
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
    fn tmux_panes_and_the_agent_inside_them() {
        let panes = parse_panes("%0\t100\t/home/a/app\t1700000000\tzsh\n%12\t200\t/home/a/api\t1700000050\tapi work\nbroken line\n");
        assert_eq!(panes.len(), 2);
        assert_eq!(panes[1], Pane { id: "tmux:12".into(), pid: 200, cwd: "/home/a/api".into(), title: "api work".into(), activity_s: 1700000050 });
        // Pane 100 is a shell with nothing in it; pane 200's shell runs claude, which runs a tool.
        let procs = parse_procs("  100     1 -zsh\n  200     1 -zsh\n  210   200 /home/a/.local/bin/claude --resume\n  220   210 /bin/sh -c cargo test\n  300     1 codex\n");
        assert_eq!(agent_in(&procs, 100), None);
        assert_eq!(agent_in(&procs, 200), Some(("claude-code", 210)));
        assert_eq!(agent_in(&procs, 300), Some(("codex", 300)), "an agent started as the pane's own program");
        let script = parse_procs("  400     1 -zsh\n  410   400 node /usr/local/bin/codex --full-auto\n  500     1 node server.js\n");
        assert_eq!(agent_in(&script, 400), Some(("codex", 410)), "an agent that is a script run by node");
        assert_eq!(agent_in(&script, 500), None);
        assert_eq!(pane_of("tmux:12#210").unwrap(), "%12");
        assert_eq!(pane_of("tmux:12").unwrap(), "%12");
        assert!(pane_of("block:abc#1").is_err());
        assert!(pane_of("tmux:1;kill-server").is_err(), "only a pane number is passed to tmux");
    }

    /// Against a real tmux, on a server of its own so nobody's sessions are touched.
    /// Skipped where tmux is not installed.
    #[tokio::test]
    async fn tmux_starts_lists_types_reads_and_stops() {
        let Some(mut t) = Tmux::detect() else { return };
        let dir = std::env::temp_dir().join(format!("wh-tmux-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        // A stand-in agent: a program named "claude" that echoes what is typed into it.
        let agent = dir.join("claude");
        std::fs::write(&agent, "#!/bin/sh\nwhile read line; do echo \"$line\"; done\n").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        t.socket = Some(dir.join("s").to_string_lossy().into_owned());
        assert!(t.list().await.unwrap().is_empty(), "no server yet is not an error");

        let first = t.start(&dir, &[agent.to_string_lossy().into_owned()], "T-abc.1: first").await.unwrap();
        let second = t.start(&dir, &[agent.to_string_lossy().into_owned()], "second").await.unwrap();
        assert!(first.starts_with("tmux:") && second.starts_with("tmux:") && first != second);

        let mut list = vec![];
        for _ in 0..40 {
            list = t.list().await.unwrap();
            if list.len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(list.len(), 2, "both agents are found: {list:?}");
        let s = list.iter().find(|s| s.id.starts_with(&format!("{first}#"))).expect("the first pane's session");
        assert_eq!(s.agent, "claude-code");
        assert!(s.cwd.ends_with(dir.file_name().unwrap().to_str().unwrap()), "{}", s.cwd);

        t.send(&s.id, "hello from Enter").await.unwrap();
        let mut screen = String::new();
        for _ in 0..40 {
            screen = t.screen(&s.id, 20).await.unwrap();
            if screen.matches("hello from Enter").count() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(screen.matches("hello from Enter").count() >= 2, "typed once and echoed once: {screen:?}");
        t.key(&s.id, "enter").await.unwrap();
        assert!(t.key(&s.id, "f5").await.is_err());
        assert!(t.send("block:abc#1", "x").await.is_err(), "another layer's session is refused");

        let _ = t.tmux(&["kill-server"], CALL).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recognises_agents_by_name() {
        assert_eq!(agent_type("/Users/x/.local/bin/claude"), Some("claude-code"));
        assert_eq!(agent_type("claude-code"), Some("claude-code"));
        assert_eq!(agent_type("codex"), Some("codex"));
        assert_eq!(agent_type("-zsh"), None);
        assert_eq!(agent_type("2.1.341"), None);
    }
}
