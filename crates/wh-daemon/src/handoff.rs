//! "Send to": move a session, and the task it holds, to another machine.
//!
//! 1. The source agent is asked to stop and write a handoff note.
//! 2. The source daemon snapshots work in progress as a commit, including
//!    untracked files but not ignored ones, without touching the working
//!    tree, and sends it straight to the target daemon as a git bundle.
//! 3. The target daemon checks it out in a new worktree and adds the note
//!    and the transcript.
//! 4. The target starts a new session there.
//! 5. The task changes owner and the source session is closed.
//!
//! If any step fails the task stays where it was and an alert is raised.

use crate::tasks::cannot_take;
use crate::Daemon;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wh_core::api::{Handoff, Session};
use wh_core::Author;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SendRequest {
    /// The session to move. May be omitted when `task` is held by a session.
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    /// Target machine, by name or id.
    pub to: String,
    /// Do not ask the agent for a note; use this text instead.
    #[serde(default)]
    pub note: Option<String>,
    /// Set by the daemon that accepted the request, so every daemon uses one id.
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Prepare {
    pub repo: String,
    pub remote: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Prepared {
    pub has_repo: bool,
    /// Commits the target already holds, so the bundle can leave them out.
    pub haves: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Package {
    pub id: String,
    pub repo: String,
    pub remote: String,
    /// The snapshot: HEAD itself if the tree was clean, else a commit on top of it.
    pub commit: String,
    pub head: String,
    pub branch: String,
    pub dirty: bool,
    pub agent: String,
    pub note: String,
    pub from_name: String,
    pub task_id: String,
    pub task_title: String,
    pub task_description: String,
    pub bundle_len: u64,
    pub transcript_len: u64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Received {
    pub block: String,
    pub worktree: String,
}

pub(crate) async fn git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C").arg(dir).args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    // A handoff must never stop to ask for a passphrase or open an editor.
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = tokio::time::timeout(Duration::from_secs(300), cmd.output()).await.map_err(|_| anyhow!("git {} timed out", args[0]))??;
    if !out.status.success() {
        bail!("git {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

const IDENTITY: [(&str, &str); 4] =
    [("GIT_AUTHOR_NAME", "Wheelhouse"), ("GIT_AUTHOR_EMAIL", "handoff@wheelhouse.invalid"), ("GIT_COMMITTER_NAME", "Wheelhouse"), ("GIT_COMMITTER_EMAIL", "handoff@wheelhouse.invalid")];

struct Snapshot {
    root: PathBuf,
    commit: String,
    head: String,
    branch: String,
    dirty: bool,
    remote: String,
}

/// Record the working tree as a commit under refs/wheelhouse/handoff/<id>.
/// Uses a private index, so the branch, the staging area and the files are
/// left exactly as they were.
async fn snapshot(cwd: &Path, id: &str) -> Result<Snapshot> {
    let root = PathBuf::from(git(cwd, &["rev-parse", "--show-toplevel"], &[]).await.map_err(|_| anyhow!("{} is not inside a git repository", cwd.display()))?);
    let head = git(&root, &["rev-parse", "--verify", "HEAD"], &[]).await.map_err(|_| anyhow!("the repository has no commits yet; commit once before sending it"))?;
    let branch = git(&root, &["symbolic-ref", "--short", "-q", "HEAD"], &[]).await.unwrap_or_default();
    let remote = git(&root, &["config", "--get", "remote.origin.url"], &[]).await.unwrap_or_default();
    let git_dir = PathBuf::from(git(&root, &["rev-parse", "--absolute-git-dir"], &[]).await?);
    let index = git_dir.join(format!("wheelhouse-index-{id}"));
    let index_s = index.to_string_lossy().into_owned();
    let env = [("GIT_INDEX_FILE", index_s.as_str())];
    let result = async {
        git(&root, &["read-tree", "HEAD"], &env).await?;
        git(&root, &["add", "-A"], &env).await?;
        let tree = git(&root, &["write-tree"], &env).await?;
        let head_tree = git(&root, &["rev-parse", "HEAD^{tree}"], &[]).await?;
        if tree == head_tree {
            return Ok((head.clone(), false));
        }
        let msg = format!("Wheelhouse handoff {id}: work in progress");
        let commit = git(&root, &["commit-tree", &tree, "-p", &head, "-m", &msg], &IDENTITY).await?;
        anyhow::Ok((commit, true))
    }
    .await;
    let _ = std::fs::remove_file(&index);
    let (commit, dirty) = result?;
    git(&root, &["update-ref", &format!("refs/wheelhouse/handoff/{id}"), &commit], &[]).await?;
    Ok(Snapshot { root, commit, head, branch, dirty, remote })
}

fn repo_name(root: &Path, remote: &str) -> String {
    let from_remote = remote.trim_end_matches('/').trim_end_matches(".git").rsplit(['/', ':']).next().unwrap_or("");
    if from_remote.is_empty() {
        root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into())
    } else {
        from_remote.to_string()
    }
}

fn same_remote(a: &str, b: &str) -> bool {
    let norm = |u: &str| u.trim().trim_end_matches('/').trim_end_matches(".git").replace("git@", "").replace("ssh://", "").replace("https://", "").replace(':', "/").to_lowercase();
    !a.is_empty() && norm(a) == norm(b)
}

/// The newest transcript an agent wrote for a directory, if we know where to look.
fn find_transcript(agent: &str, cwd: &str) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let newest = |dir: &Path| -> Option<PathBuf> {
        let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "jsonl") {
                let t = e.metadata().ok()?.modified().ok()?;
                if best.as_ref().is_none_or(|b| t > b.0) {
                    best = Some((t, p));
                }
            }
        }
        best.map(|b| b.1)
    };
    match agent {
        "claude-code" => {
            let slug: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            newest(&home.join(".claude/projects").join(slug))
        }
        _ => None,
    }
}

impl Daemon {
    fn handoff_event(&self, kind: &str, payload: serde_json::Value) {
        if let Err(e) = self.append(Author::daemon(), kind, &payload) {
            tracing::warn!("recording {kind}: {e}");
        }
    }

    /// Handoffs as the log records them, newest first.
    pub fn handoffs(&self) -> Result<Vec<Handoff>> {
        let mut out: Vec<Handoff> = Vec::new();
        for ev in self.store.events_by_kind("handoff.")? {
            let v: serde_json::Value = ev.payload_as()?;
            let id = v["id"].as_str().unwrap_or_default().to_string();
            let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            match ev.kind.as_str() {
                "handoff.started" => out.push(Handoff {
                    id,
                    state: "running".into(),
                    from: text("from"),
                    to: text("to"),
                    session: text("session"),
                    task: text("task"),
                    started_ms: wh_core::clock::id_ms(&ev.id).unwrap_or(0),
                    ..Default::default()
                }),
                kind => {
                    let Some(h) = out.iter_mut().find(|h| h.id == id) else { continue };
                    match kind {
                        "handoff.step" => h.steps.push(text("step")),
                        "handoff.failed" => {
                            h.state = "failed".into();
                            h.error = text("error");
                        }
                        "handoff.completed" => {
                            h.state = "done".into();
                            h.new_session = text("new_session");
                            h.worktree = text("worktree");
                        }
                        _ => {}
                    }
                }
            }
        }
        out.reverse();
        Ok(out)
    }

    pub fn handoff(&self, id: &str) -> Result<Handoff> {
        self.handoffs()?.into_iter().find(|h| h.id == id).ok_or_else(|| anyhow!("no handoff {id}"))
    }

    /// Start a handoff. Checks everything that can be checked first, so a
    /// send that cannot work is refused with the reason. Returns its id; the
    /// work continues in the background and is recorded in the log.
    pub async fn send(&self, mut req: SendRequest) -> Result<String> {
        if !self.initialized() {
            bail!("this machine is not in a fleet yet");
        }
        let view = self.fleet_view()?;
        if matches!(req.to.to_lowercase().as_str(), "best" | "auto") {
            req.to = self.best_target(&view, &req)?;
        }
        let to = self.machine_id(&req.to)?;
        let target = view.machines.iter().find(|m| m.id == to).expect("machine_id returned a listed machine");

        let task = match &req.task {
            Some(t) => Some(self.task(t)?),
            None => None,
        };
        // Which session, on which machine?
        let found = match (&req.session, &task) {
            (Some(s), _) => view.sessions.iter().find(|v| v.session.id == *s || v.session.id.starts_with(&format!("{s}#")) || (s.len() >= 8 && v.session.id.contains(s.as_str()))),
            (None, Some(t)) => {
                let o = t.owner.as_ref().filter(|o| o.kind == "session").ok_or_else(|| anyhow!("{} is not held by a session; nothing to send. Assign it by claiming it on {}.", t.id, target.name))?;
                view.sessions.iter().find(|v| v.machine_id == o.machine && wh_tasks::same_session(&v.session.id, &o.session))
            }
            (None, None) => bail!("say which session or task to send"),
        };
        let found = found.ok_or_else(|| anyhow!("that session is not running on any machine in the fleet"))?.clone();

        // Forward to the machine that has the session.
        if found.machine_id != self.id {
            req.session = Some(found.session.id.clone());
            let id: serde_json::Value = crate::peer::call_machine(self, &found.machine_id, "/peer/v1/send", &req).await?;
            return Ok(id["id"].as_str().unwrap_or_default().to_string());
        }

        let task = match task {
            Some(t) => Some(t),
            None if !found.task_id.is_empty() => Some(self.task(&found.task_id)?),
            None => None,
        };
        if to == self.id {
            bail!("the session is already on {}", target.name);
        }
        if target.status == "offline" {
            bail!("{} is offline", target.name);
        }
        let (hb, _) = self.heartbeat_of(&to).ok_or_else(|| anyhow!("{} has not reported in yet", target.name))?;
        if hb.session_adapter == "none" || hb.session_adapter.is_empty() {
            bail!("{} has no session layer (Rex), so it cannot start an agent", target.name);
        }
        if !hb.agents.contains(&found.session.agent) {
            bail!("{} does not have {} installed", target.name, found.session.agent);
        }
        if let Some(why) = task.as_ref().and_then(|t| cannot_take(t, &hb)) {
            bail!("{} cannot take {}: {why}", target.name, task.as_ref().unwrap().id);
        }
        if let Some(q) = self.fleet_quota()?.into_iter().find(|q| q.machine == to && q.agent == found.session.agent) {
            if q.login == "expired" {
                bail!("{}'s {} login has expired; sign in there first", target.name, q.agent);
            }
            if q.exhausted() {
                bail!("{}'s {} account is at its limit; pick another machine, or send to \"best\"", target.name, q.agent);
            }
        }

        let id = req.id.clone().unwrap_or_else(|| hex::encode(wh_core::random_bytes::<4>()));
        self.handoff_event(
            "handoff.started",
            serde_json::json!({"id": id, "from": self.name, "to": target.name, "session": found.session.id, "task": task.as_ref().map(|t| t.id.clone()).unwrap_or_default()}),
        );
        let d = self.me.upgrade().expect("daemon is running");
        let (job_id, session, target_name) = (id.clone(), found.session.clone(), target.name.clone());
        tokio::spawn(async move {
            if let Err(e) = d.clone().run_handoff(&job_id, &session, task, &to, &target_name, req.note).await {
                tracing::warn!(handoff = %job_id, "failed: {e:#}");
                d.handoff_event("handoff.failed", serde_json::json!({"id": job_id, "error": format!("{e:#}")}));
                d.handoff_event("alert.raised", serde_json::json!({"kind": "handoff_failed", "handoff": job_id, "text": format!("Sending {} to {target_name} failed: {e:#}", session.id)}));
            }
        });
        Ok(id)
    }

    async fn run_handoff(self: Arc<Self>, id: &str, session: &Session, task: Option<wh_core::api::Task>, to: &str, to_name: &str, given_note: Option<String>) -> Result<()> {
        let step = |s: &str| self.handoff_event("handoff.step", serde_json::json!({"id": id, "step": s}));

        // 1. The note.
        let note = match given_note {
            Some(n) => n,
            None => {
                step("asking the agent to stop and write a handoff note");
                self.notes.lock().unwrap().retain(|k, _| !wh_tasks::same_session(k, &session.id));
                let ask = format!(
                    "Wheelhouse: this work is being sent to {to_name}. Stop at a safe point, do not commit or push, and write a handoff note with the handoff_note tool (or run: wheelhouse handoff note \"...\"). Say what is done, what is left, and anything the next agent must know. Then stop."
                );
                self.sessions.send(&session.id, &ask).await.context("could not reach the session")?;
                let deadline = tokio::time::Instant::now() + self.cfg.timing.note_wait;
                loop {
                    let hit = self.notes.lock().unwrap().iter().find(|(k, _)| wh_tasks::same_session(k, &session.id)).map(|(k, v)| (k.clone(), v.clone()));
                    if let Some((k, note)) = hit {
                        self.notes.lock().unwrap().remove(&k);
                        break note;
                    }
                    if tokio::time::timeout_at(deadline, self.note_arrived.notified()).await.is_err() {
                        bail!("the agent did not write a handoff note within {} seconds", self.cfg.timing.note_wait.as_secs());
                    }
                }
            }
        };

        // 2. Snapshot and pack.
        step("packing work in progress");
        let (body, work, script, _) = self.pack(Path::new(&session.cwd), id, to, &session.agent, &note, task.as_ref()).await?;

        // 3 and 4 happen on the target.
        step(&format!("transferring to {to_name} ({} of work, {} of transcript)", size(work), size(script)));
        let received: Received = crate::peer::call_machine_raw(&self, to, "/peer/v1/handoff/receive", body, Duration::from_secs(600)).await?;

        // 5. Ownership moves; the old session closes.
        step(&format!("started a new session on {to_name}"));
        if let Some(t) = &task {
            self.append(
                Author::daemon(),
                wh_tasks::HANDED_OFF,
                &wh_tasks::HandedOff { task: t.id.clone(), to_machine: to.to_string(), to_session: received.block.clone(), agent: session.agent.clone(), note },
            )?;
        }
        self.handoff_event("handoff.completed", serde_json::json!({"id": id, "new_session": received.block, "worktree": received.worktree}));
        if let Err(e) = self.sessions.stop(&session.id).await {
            tracing::warn!("closing the source session: {e}");
        }
        Ok(())
    }

    /// Snapshot the work in `cwd` and pack it for the machine `to`, leaving out what that
    /// machine already has. Returns the package, the sizes of its two parts, and the snapshot's commit.
    pub(crate) async fn pack(&self, cwd: &Path, id: &str, to: &str, agent: &str, note: &str, task: Option<&wh_core::api::Task>) -> Result<(Vec<u8>, usize, usize, String)> {
        let snap = snapshot(cwd, id).await?;
        let repo = repo_name(&snap.root, &snap.remote);
        let prepared: Prepared = crate::peer::call_machine(self, to, "/peer/v1/handoff/prepare", &Prepare { repo: repo.clone(), remote: snap.remote.clone() }).await?;
        let mut basis = Vec::new();
        let mut target_has_it = false;
        for have in &prepared.haves {
            if git(&snap.root, &["cat-file", "-e", &format!("{have}^{{commit}}")], &[]).await.is_ok() {
                if git(&snap.root, &["merge-base", "--is-ancestor", &snap.commit, have], &[]).await.is_ok() {
                    target_has_it = true;
                }
                basis.push(format!("^{have}"));
            }
        }
        let mut bundle = Vec::new();
        if !target_has_it {
            let file = std::env::temp_dir().join(format!("wheelhouse-{id}.bundle"));
            let file_s = file.to_string_lossy().into_owned();
            let refname = format!("refs/wheelhouse/handoff/{id}");
            let mut args = vec!["bundle", "create", file_s.as_str(), refname.as_str()];
            args.extend(basis.iter().map(|s| s.as_str()));
            let made = git(&snap.root, &args, &[]).await;
            let bytes = std::fs::read(&file);
            let _ = std::fs::remove_file(&file);
            made?;
            bundle = bytes?;
        }
        let _ = git(&snap.root, &["update-ref", "-d", &format!("refs/wheelhouse/handoff/{id}")], &[]).await;
        let transcript = find_transcript(agent, &cwd.to_string_lossy()).and_then(|p| std::fs::read(p).ok()).unwrap_or_default();

        let package = Package {
            id: id.to_string(),
            repo,
            remote: snap.remote.clone(),
            commit: snap.commit.clone(),
            head: snap.head.clone(),
            branch: snap.branch.clone(),
            dirty: snap.dirty,
            agent: agent.to_string(),
            note: note.to_string(),
            from_name: self.name.clone(),
            task_id: task.map(|t| t.id.clone()).unwrap_or_default(),
            task_title: task.map(|t| t.title.clone()).unwrap_or_default(),
            task_description: task.map(|t| t.description.clone()).unwrap_or_default(),
            bundle_len: bundle.len() as u64,
            transcript_len: transcript.len() as u64,
        };
        let meta = serde_json::to_vec(&package)?;
        let mut body = Vec::with_capacity(8 + meta.len() + bundle.len() + transcript.len());
        body.extend_from_slice(&(meta.len() as u64).to_be_bytes());
        body.extend_from_slice(&meta);
        body.extend_from_slice(&bundle);
        body.extend_from_slice(&transcript);
        Ok((body, bundle.len(), transcript.len(), snap.commit))
    }

    /// The machine with the most room left on its account that could take this session.
    fn best_target(&self, view: &wh_core::api::FleetView, req: &SendRequest) -> Result<String> {
        let task = match &req.task {
            Some(t) => Some(self.task(t)?),
            None => None,
        };
        let session = view.sessions.iter().find(|v| match (&req.session, &task) {
            (Some(s), _) => v.session.id == *s || v.session.id.starts_with(&format!("{s}#")) || (s.len() >= 8 && v.session.id.contains(s.as_str())),
            (None, Some(t)) => t.owner.as_ref().is_some_and(|o| v.machine_id == o.machine && wh_tasks::same_session(&v.session.id, &o.session)),
            (None, None) => false,
        });
        let session = session.ok_or_else(|| anyhow!("that session is not running on any machine in the fleet"))?;
        let quota = self.fleet_quota()?;
        let mut best: Option<(f32, String)> = None;
        for m in view.machines.iter().filter(|m| m.id != session.machine_id && m.status != "offline") {
            let Some((hb, _)) = self.heartbeat_of(&m.id) else { continue };
            if hb.session_adapter.is_empty() || hb.session_adapter == "none" || !hb.agents.contains(&session.session.agent) || task.as_ref().is_some_and(|t| cannot_take(t, &hb).is_some()) {
                continue;
            }
            let q = quota.iter().find(|q| q.machine == m.id && q.agent == session.session.agent);
            if q.is_some_and(|q| q.exhausted() || q.login == "expired") {
                continue;
            }
            // A machine that reports nothing is taken as half used.
            let used = q.and_then(|q| q.used()).unwrap_or(50.0);
            if best.as_ref().is_none_or(|b| used < b.0) {
                best = Some((used, m.name.clone()));
            }
        }
        best.map(|b| b.1).ok_or_else(|| anyhow!("no other machine can take it right now: each is offline, lacks the agent or a tag, or is at its limit"))
    }

    /// A session delivers the note it was asked for.
    pub fn handoff_note(&self, session: &str, note: &str) -> Result<()> {
        if note.trim().is_empty() {
            bail!("the note is empty");
        }
        self.notes.lock().unwrap().insert(session.to_string(), note.trim().to_string());
        self.note_arrived.notify_waiters();
        Ok(())
    }

    /// A local clone of a repository, by its remote address or else by its name.
    pub(crate) async fn find_repo(&self, name: &str, remote: &str) -> Option<PathBuf> {
        let mut by_name = None;
        for e in std::fs::read_dir(&self.cfg.repos_dir).ok()?.flatten() {
            let p = e.path();
            if !p.join(".git").exists() {
                continue;
            }
            if !remote.is_empty() {
                if let Ok(r) = git(&p, &["config", "--get", "remote.origin.url"], &[]).await {
                    if same_remote(&r, remote) {
                        return Some(p);
                    }
                }
            }
            if p.file_name().is_some_and(|n| n.to_string_lossy() == name) {
                by_name = Some(p);
            }
        }
        by_name
    }

    pub(crate) async fn handoff_prepare(&self, req: Prepare) -> Result<Prepared> {
        let Some(repo) = self.find_repo(&req.repo, &req.remote).await else { return Ok(Prepared { has_repo: false, haves: vec![] }) };
        let refs = git(&repo, &["for-each-ref", "--format=%(objectname)", "--sort=-committerdate", "--count=200"], &[]).await.unwrap_or_default();
        let mut haves: Vec<String> = refs.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        haves.sort();
        haves.dedup();
        Ok(Prepared { has_repo: true, haves })
    }

    /// Target side: unpack, check out, add the note and transcript, start the agent.
    pub(crate) async fn handoff_receive(&self, body: &[u8]) -> Result<Received> {
        let bad = || anyhow!("malformed handoff package");
        let meta_len = u64::from_be_bytes(body.get(..8).ok_or_else(bad)?.try_into()?) as usize;
        let meta = body.get(8..8 + meta_len).ok_or_else(bad)?;
        let p: Package = serde_json::from_slice(meta)?;
        let rest = &body[8 + meta_len..];
        if rest.len() as u64 != p.bundle_len + p.transcript_len {
            return Err(bad());
        }
        let (bundle, transcript) = rest.split_at(p.bundle_len as usize);
        let safe = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) && !s.starts_with('.');
        if !safe(&p.repo) || !safe(&p.id) || !p.commit.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("handoff package has an unsafe name");
        }
        let program = self.agents.get(&p.agent).ok_or_else(|| anyhow!("{} is not installed on {}", p.agent, self.name))?.clone();

        std::fs::create_dir_all(&self.cfg.repos_dir)?;
        let repo = match self.find_repo(&p.repo, &p.remote).await {
            Some(r) => r,
            None => {
                // First time this repository comes here: the bundle carries all of it.
                let dir = self.cfg.repos_dir.join(&p.repo);
                std::fs::create_dir_all(&dir)?;
                git(&dir, &["init", "-q"], &[]).await?;
                if !p.remote.is_empty() {
                    git(&dir, &["remote", "add", "origin", &p.remote], &[]).await?;
                }
                dir
            }
        };
        let refname = format!("refs/wheelhouse/handoff/{}", p.id);
        if p.bundle_len > 0 {
            let file = std::env::temp_dir().join(format!("wheelhouse-in-{}.bundle", p.id));
            std::fs::write(&file, bundle)?;
            let fetched = git(&repo, &["fetch", "-q", &file.to_string_lossy(), &format!("{refname}:{refname}")], &[]).await;
            let _ = std::fs::remove_file(&file);
            fetched.context("unpacking the work")?;
        } else {
            git(&repo, &["update-ref", &refname, &p.commit], &[]).await.context("the target was expected to have this commit already")?;
        }
        // A repository that just arrived gets a normal checkout of the branch it came from.
        if git(&repo, &["rev-parse", "--verify", "-q", "HEAD"], &[]).await.is_err() {
            let b = if p.branch.is_empty() { "main" } else { &p.branch };
            let _ = git(&repo, &["update-ref", &format!("refs/heads/{b}"), &p.head], &[]).await;
            let _ = git(&repo, &["symbolic-ref", "HEAD", &format!("refs/heads/{b}")], &[]).await;
            let _ = git(&repo, &["reset", "-q", "--hard"], &[]).await;
        }

        let worktree = self.cfg.repos_dir.join(".worktrees").join(format!("{}-{}", p.repo, p.id));
        let branch = format!("handoff/{}-{}", if p.branch.is_empty() { "work" } else { &p.branch }, p.id);
        let wt = worktree.to_string_lossy().into_owned();
        git(&repo, &["worktree", "add", "-q", "-b", &branch, &wt, &p.commit], &[]).await?;
        let finish = async {
            if p.dirty {
                // Turn the snapshot commit back into uncommitted changes, as they were on the source.
                git(&worktree, &["reset", "-q", "--mixed", "HEAD~1"], &[]).await?;
            }
            let dir = worktree.join(".wheelhouse/handoff");
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join("note.md"), format!("# Handoff note from {}\n\n{}\n", p.from_name, if p.note.is_empty() { "(no note was written)" } else { &p.note }))?;
            if !p.task_id.is_empty() {
                std::fs::write(dir.join("task.md"), format!("# {} {}\n\n{}\n", p.task_id, p.task_title, p.task_description))?;
            }
            if !transcript.is_empty() {
                std::fs::write(dir.join("transcript.jsonl"), transcript)?;
            }
            // Keep our files out of the repository without changing it.
            let common = PathBuf::from(git(&worktree, &["rev-parse", "--path-format=absolute", "--git-common-dir"], &[]).await?);
            let exclude = common.join("info/exclude");
            let current = std::fs::read_to_string(&exclude).unwrap_or_default();
            if !current.lines().any(|l| l.trim() == ".wheelhouse/") {
                std::fs::create_dir_all(common.join("info"))?;
                std::fs::write(&exclude, format!("{current}{}.wheelhouse/\n", if current.is_empty() || current.ends_with('\n') { "" } else { "\n" }))?;
            }
            let mut prompt = format!("This work was handed to you from {} by Wheelhouse. Read .wheelhouse/handoff/note.md first: it says what is done and what is left.", p.from_name);
            if !p.task_id.is_empty() {
                prompt.push_str(&format!(" The task is {} ({}); its details are in .wheelhouse/handoff/task.md and you already hold it.", p.task_id, p.task_title));
            }
            if !transcript.is_empty() {
                prompt.push_str(" The earlier session's transcript is at .wheelhouse/handoff/transcript.jsonl if you need more context.");
            }
            prompt.push_str(" The working tree is exactly as the previous session left it, uncommitted changes included. Continue the work.");
            let block = self.sessions.start(&worktree, &[program, prompt], &format!("{} handoff", p.repo)).await.context("starting the agent")?;
            anyhow::Ok(block)
        }
        .await;
        match finish {
            Ok(block) => Ok(Received { block, worktree: wt }),
            Err(e) => {
                // Leave nothing half-made behind.
                let _ = git(&repo, &["worktree", "remove", "--force", &wt], &[]).await;
                let _ = git(&repo, &["branch", "-D", &branch], &[]).await;
                Err(e)
            }
        }
    }
}

fn size(bytes: usize) -> String {
    match bytes {
        0 => "nothing".into(),
        b if b < 1024 * 1024 => format!("{} KB", b.div_ceil(1024)),
        b => format!("{:.1} MB", b as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_match_across_url_styles() {
        assert!(same_remote("git@github.com:acme/app.git", "https://github.com/acme/app"));
        assert!(!same_remote("git@github.com:acme/app.git", "https://github.com/acme/other"));
        assert!(!same_remote("", ""));
        assert_eq!(repo_name(Path::new("/x/local-name"), "git@github.com:acme/app.git"), "app");
        assert_eq!(repo_name(Path::new("/x/local-name"), ""), "local-name");
    }
}
