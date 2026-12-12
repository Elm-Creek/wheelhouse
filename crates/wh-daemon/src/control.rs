//! Starting an agent session, reading what one shows, and stopping one, from
//! any machine in the fleet. All three are the human's: an agent starting
//! agents, or reading another session's terminal, is not something a session
//! may ask for.

use crate::tasks::Caller;
use crate::Daemon;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StartReq {
    /// Machine name or id; this machine when empty.
    #[serde(default)]
    pub machine: String,
    pub repo: String,
    /// "claude-code" or "codex"; the first one installed when empty.
    #[serde(default)]
    pub agent: String,
    /// A task for the session to pick up.
    #[serde(default)]
    pub task: String,
    /// What to tell the agent first. May be empty: the agent then waits for you.
    #[serde(default)]
    pub prompt: String,
    /// Work in a fresh worktree, leaving the repository's own checkout alone.
    #[serde(default)]
    pub worktree: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionRef {
    #[serde(default)]
    pub machine: String,
    pub session: String,
    #[serde(default)]
    pub lines: Option<usize>,
}

impl Daemon {
    fn target(&self, machine: &str) -> Result<String> {
        if machine.trim().is_empty() {
            Ok(self.id.clone())
        } else {
            self.machine_id(machine)
        }
    }

    /// Start an agent on a machine. Returns the terminal it runs in.
    pub async fn session_start(&self, caller: &Caller, mut req: StartReq) -> Result<String> {
        self.human(caller, &format!("start an agent session in {}", req.repo), false)?;
        if req.repo.trim().is_empty() {
            bail!("say which repository to start in");
        }
        let machine = self.target(&req.machine)?;
        if !req.task.is_empty() {
            // Checked here, where the board is known to be current for the person asking.
            let t = self.task(&req.task)?;
            if req.prompt.trim().is_empty() {
                req.prompt = format!("Work on Wheelhouse task {} \"{}\". Claim it with the task_claim tool first, set it in progress, and complete it with a summary when you are done.", t.id, t.title);
            } else {
                req.prompt = format!("{}\n\nThis is for Wheelhouse task {} \"{}\": claim it with the task_claim tool first.", req.prompt.trim(), t.id, t.title);
            }
        }
        if machine == self.id {
            self.session_start_here(&req).await
        } else {
            let v: serde_json::Value = crate::peer::call_machine(self, &machine, "/peer/v1/session/start", &req).await?;
            Ok(v["block"].as_str().unwrap_or_default().to_string())
        }
    }

    pub(crate) async fn session_start_here(&self, req: &StartReq) -> Result<String> {
        if self.sessions.name() == "none" {
            bail!("{} has no session layer, so it cannot start an agent", self.name);
        }
        let agent = if req.agent.is_empty() { ["claude-code", "codex"].iter().find(|a| self.agents.contains_key(**a)).map(|a| a.to_string()).unwrap_or_default() } else { req.agent.clone() };
        let program = self.agents.get(&agent).ok_or_else(|| anyhow!("{} is not installed on {}", if agent.is_empty() { "no agent" } else { &agent }, self.name))?.clone();
        let repo = self.find_repo(&req.repo, "").await.ok_or_else(|| anyhow!("no repository named {} in {} on {}", req.repo, self.cfg.repos_dir.display(), self.name))?;
        let dir = if req.worktree {
            let tag = hex::encode(wh_core::random_bytes::<3>());
            let wt = self.cfg.repos_dir.join(".worktrees").join(format!("{}-{tag}", req.repo));
            crate::handoff::git(&repo, &["worktree", "add", "-q", "-b", &format!("wheelhouse/{tag}"), &wt.to_string_lossy(), "HEAD"], &[]).await.context("making a worktree for the session")?;
            wt
        } else {
            repo
        };
        let mut argv = vec![program];
        if !req.prompt.trim().is_empty() {
            argv.push(req.prompt.trim().to_string());
        }
        self.sessions.start(&dir, &argv, &format!("{} · {}", req.repo, agent)).await
    }

    /// The last lines a session's terminal shows, with anything that looks like a secret masked.
    pub async fn session_screen(&self, caller: &Caller, r: &SessionRef) -> Result<String> {
        if caller.session.is_some() {
            bail!("only the human can read a session's terminal");
        }
        let machine = self.target(&r.machine)?;
        if machine == self.id {
            self.session_screen_here(r).await
        } else {
            let v: serde_json::Value = crate::peer::call_machine(self, &machine, "/peer/v1/session/screen", r).await?;
            Ok(v["text"].as_str().unwrap_or_default().to_string())
        }
    }

    pub(crate) async fn session_screen_here(&self, r: &SessionRef) -> Result<String> {
        let text = self.sessions.screen(&r.session, r.lines.unwrap_or(200).clamp(1, 2000)).await?;
        Ok(crate::audit::redact(&text))
    }

    /// Ask the agent in a session to exit.
    pub async fn session_stop(&self, caller: &Caller, r: &SessionRef) -> Result<()> {
        self.human(caller, "stop an agent session", false)?;
        let machine = self.target(&r.machine)?;
        if machine == self.id {
            self.sessions.stop(&r.session).await
        } else {
            let _: serde_json::Value = crate::peer::call_machine(self, &machine, "/peer/v1/session/stop", r).await?;
            Ok(())
        }
    }
}
