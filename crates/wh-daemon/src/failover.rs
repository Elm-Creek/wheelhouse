//! Failover. While a session works on a task marked auto-reassign, its
//! daemon copies the work in progress to one peer every fifteen minutes.
//! If the machine then goes dark and the claim lapses, one other machine
//! that can take the task starts a new session from the last copy.

use crate::handoff::{git, Package};
use crate::Daemon;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use wh_core::api::Task;
use wh_core::Author;

pub const WIP: &str = "task.wip";
pub const REASSIGN: &str = "task.reassign";
/// A machine that said it would take a task over could not. Its word no
/// longer stands, and the next machine in line may take the task.
pub const REASSIGN_FAILED: &str = "task.reassign_failed";

/// How much longer a machine without the latest copy of the work waits for
/// the machine that holds it, counted in turns.
const TURNS_FOR_THE_HOLDER: u64 = 10;

/// A copy of a task's work in progress now sits on `holder`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Wip {
    task: String,
    holder: String,
    commit: String,
}

/// A machine says it will take over a task whose claim lapsed. The earliest for a claim stands.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Reassign {
    task: String,
    claim: String,
}

fn safe(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

impl Daemon {
    fn wip_path(&self, task: &str) -> PathBuf {
        self.cfg.home.join("wip").join(format!("{task}.pkg"))
    }

    /// Peer side: keep a copy of another machine's work on a task.
    pub(crate) fn wip_store(&self, task: &str, body: &[u8]) -> Result<()> {
        if !safe(task) {
            bail!("unsafe task id");
        }
        let path = self.wip_path(task);
        std::fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Machines that could take `t` now, best first: online, with the agent, the tags and
    /// room on the account. `holder` (a machine that has the work) goes to the front.
    fn takers(&self, t: &Task, agent: &str, holder: Option<&str>, except: &str) -> Result<Vec<String>> {
        let view = self.fleet_view()?;
        let quota = self.fleet_quota()?;
        let mut out = Vec::new();
        for m in view.machines.iter().filter(|m| m.status != "offline" && m.id != except) {
            let Some((hb, _)) = self.heartbeat_of(&m.id) else { continue };
            let hb = if m.is_self { self.self_heartbeat() } else { hb };
            if hb.session_adapter.is_empty() || hb.session_adapter == "none" || !hb.agents.iter().any(|a| a == agent) || crate::tasks::cannot_take(t, &hb).is_some() {
                continue;
            }
            if quota.iter().any(|q| q.machine == m.id && q.agent == agent && (q.exhausted() || q.login == "expired")) {
                continue;
            }
            out.push(m.id.clone());
        }
        if let Some(h) = holder {
            if let Some(i) = out.iter().position(|m| m == h) {
                let m = out.remove(i);
                out.insert(0, m);
            }
        }
        Ok(out)
    }

    /// Copy the work of each auto-reassign task held here to a peer, if it changed.
    async fn wip_round(&self, pushed: &mut HashMap<String, String>, all: bool) -> Result<()> {
        let board = self.board()?;
        let sessions = self.sessions_now.lock().unwrap().clone();
        for t in board.tasks.values().filter(|t| t.auto_reassign) {
            let Some(o) = t.owner.as_ref().filter(|o| o.kind == "session" && o.machine == self.id) else { continue };
            let Some(s) = sessions.iter().find(|s| wh_tasks::same_session(&s.id, &o.session)) else { continue };
            // Between the regular rounds, only a task that has no copy anywhere yet.
            if s.cwd.is_empty() || (!all && pushed.contains_key(&t.id)) {
                continue;
            }
            let Some(to) = self.takers(t, &s.agent, None, &self.id)?.into_iter().next() else { continue };
            let id = format!("wip-{}", t.id.to_lowercase());
            let note = format!("This is a copy of the work on {} taken automatically at {}, while a session on {} was still working. That machine has since gone offline, so there is no handoff note from the agent.", t.id, chrono::Local::now().format("%H:%M on %Y-%m-%d"), self.name);
            let (body, _, _, commit) = match self.pack(std::path::Path::new(&s.cwd), &id, &to, &s.agent, &note, Some(t)).await {
                Ok(p) => p,
                Err(e) => {
                    tracing::debug!(task = %t.id, "no work-in-progress copy: {e:#}");
                    continue;
                }
            };
            let key = format!("{commit}@{to}");
            if pushed.get(&t.id) == Some(&key) {
                continue;
            }
            let _: serde_json::Value = crate::peer::call_machine_raw(self, &to, &format!("/peer/v1/wip/{}", t.id), body, Duration::from_secs(600)).await?;
            self.append(Author::daemon(), WIP, &Wip { task: t.id.clone(), holder: to.clone(), commit })?;
            pushed.insert(t.id.clone(), key);
        }
        Ok(())
    }

    /// Take over tasks whose owner's machine went dark, when it is this machine's turn.
    async fn reassign_round(&self) -> Result<()> {
        let board = self.board()?;
        let view = self.fleet_view()?;
        let now = wh_core::now_ms();
        for t in board.tasks.values().filter(|t| t.auto_reassign && t.status == "ready" && t.owner.is_none() && !t.lapsed_from.is_empty() && t.lapsed_from != self.id) {
            // Only when the machine is really gone: one that came back can be asked to carry on.
            if !view.machines.iter().any(|m| m.id == t.lapsed_from && m.status == "offline") {
                continue;
            }
            let agent = if t.lapsed_agent.is_empty() { "claude-code" } else { t.lapsed_agent.as_str() };
            let latest = self.store.events_by_kind(WIP)?.into_iter().filter_map(|e| e.payload_as::<Wip>().ok()).filter(|w| w.task == t.id).last();
            let holder = latest.as_ref().map(|w| w.holder.clone());
            let order = self.takers(t, agent, holder.as_deref(), &t.lapsed_from)?;
            let Some(place) = order.iter().position(|m| *m == self.id) else { continue };
            // The first in line goes at once; the others step in only if it has not.
            // A machine without the latest copy of the work gives the one that
            // has it much longer: starting from the right work matters more
            // than starting a little sooner.
            let behind = latest.as_ref().is_some_and(|w| self.wip_commit(&t.id).as_deref() != Some(w.commit.as_str()));
            let turns = if behind && place > 0 { place as u64 * TURNS_FOR_THE_HOLDER } else { place as u64 };
            let waited = now.saturating_sub(t.updated_ms);
            if waited < turns * 4 * self.cfg.timing.lease_check.as_millis() as u64 {
                continue;
            }
            // Who has said it will take this over, leaving out any that then could not.
            let claims = |d: &Daemon| -> Result<Option<String>> {
                let mine = |e: &wh_core::Event| e.payload_as::<Reassign>().is_ok_and(|r| r.task == t.id && r.claim == t.lapsed_claim);
                let failed: Vec<String> = d.store.events_by_kind(REASSIGN_FAILED)?.into_iter().filter(|e| mine(e)).map(|e| e.origin).collect();
                Ok(d.store.events_by_kind(REASSIGN)?.into_iter().filter(|e| mine(e)).map(|e| e.origin).find(|o| !failed.contains(o)))
            };
            let tried = |d: &Daemon| -> Result<bool> { Ok(d.store.events_by_kind(REASSIGN)?.into_iter().any(|e| e.origin == d.id && e.payload_as::<Reassign>().is_ok_and(|r| r.task == t.id && r.claim == t.lapsed_claim))) };
            let mut standing = claims(self)?;
            if standing.is_none() {
                // Having tried and failed, this machine does not try again.
                if tried(self)? {
                    continue;
                }
                self.append(Author::daemon(), REASSIGN, &Reassign { task: t.id.clone(), claim: t.lapsed_claim.clone() })?;
                self.sync_now(Duration::from_millis(1500)).await;
                standing = claims(self)?;
            }
            // Its own word may also come to stand later, when the machine ahead of it could not.
            if standing.as_deref() != Some(self.id.as_str()) {
                continue;
            }
            let from = view.machines.iter().find(|m| m.id == t.lapsed_from).map(|m| m.name.clone()).unwrap_or_default();
            match self.resume(t, agent, &from).await {
                Ok((block, had_copy)) => {
                    let elsewhere = latest.as_ref().filter(|_| behind).map(|w| view.machines.iter().find(|m| m.id == w.holder).map(|m| m.name.clone()).unwrap_or_else(|| "another machine".into()));
                    let note = match (had_copy, elsewhere) {
                        (true, None) => format!("Resumed automatically on {} after {from} went offline, from the last copy of its work.", self.name),
                        (true, Some(h)) => format!("Resumed automatically on {} after {from} went offline, from an earlier copy of its work. The latest copy is on {h}, which did not take the task over.", self.name),
                        (false, Some(h)) => format!("Resumed automatically on {} after {from} went offline, from the last commit here. A copy of its uncommitted work is on {h}, which did not take the task over.", self.name),
                        (false, None) => format!("Resumed automatically on {} after {from} went offline. No copy of its uncommitted work had reached another machine, so this starts from the last commit here.", self.name),
                    };
                    self.append(Author::daemon(), wh_tasks::HANDED_OFF, &wh_tasks::HandedOff { task: t.id.clone(), to_machine: self.id.clone(), to_session: block.clone(), agent: agent.to_string(), note: note.clone() })?;
                    self.alert_raise(&crate::alerts::Raise { key: format!("once:reassigned:{}:{}", t.id, t.lapsed_claim), kind: "reassigned".into(), title: format!("Task {} resumed on {}", t.id, self.name), detail: format!("{}. {note}", t.title), machine: self.id.clone(), session: block, task: t.id.clone(), ..Default::default() })?;
                    tracing::info!(task = %t.id, "took over a task from {from}");
                }
                Err(e) => {
                    tracing::warn!(task = %t.id, "could not take over the task: {e:#}");
                    // Say so, so the next machine in line can try.
                    self.append(Author::daemon(), REASSIGN_FAILED, &Reassign { task: t.id.clone(), claim: t.lapsed_claim.clone() })?;
                    self.alert_raise(&crate::alerts::Raise { key: format!("once:reassign-failed:{}:{}", t.id, t.lapsed_claim), kind: "task_failed".into(), title: format!("Task {} could not be resumed on {}", t.id, self.name), detail: format!("{e:#}"), machine: self.id.clone(), task: t.id.clone(), ..Default::default() })?;
                }
            }
        }
        Ok(())
    }

    /// The snapshot in the copy of a task's work kept here, if there is one.
    fn wip_commit(&self, task: &str) -> Option<String> {
        let body = std::fs::read(self.wip_path(task)).ok()?;
        let meta_len = u64::from_be_bytes(body.get(..8)?.try_into().ok()?) as usize;
        let p: Package = serde_json::from_slice(body.get(8..8usize.checked_add(meta_len)?)?).ok()?;
        Some(p.commit)
    }

    /// Start a session on the task: from the copy of its work kept here, else from this machine's own clone.
    async fn resume(&self, t: &Task, agent: &str, from: &str) -> Result<(String, bool)> {
        let id = hex::encode(wh_core::random_bytes::<4>());
        let stored = std::fs::read(self.wip_path(&t.id)).ok();
        let had_copy = stored.is_some();
        let body = match stored {
            Some(body) => {
                // The package was made under a fixed name; give this resumption its own.
                let meta_len = u64::from_be_bytes(body.get(..8).ok_or_else(|| anyhow!("damaged copy"))?.try_into()?) as usize;
                let mut p: Package = serde_json::from_slice(body.get(8..8 + meta_len).ok_or_else(|| anyhow!("damaged copy"))?)?;
                let rest = &body[8 + meta_len..];
                let (bundle, transcript) = rest.split_at((p.bundle_len as usize).min(rest.len()));
                // Unpack under the name the bundle was made with, then carry on under the new one.
                let repo = self.find_repo(&p.repo, &p.remote).await;
                if let (Some(repo), true) = (&repo, p.bundle_len > 0) {
                    let file = std::env::temp_dir().join(format!("wheelhouse-wip-{id}.bundle"));
                    std::fs::write(&file, bundle)?;
                    let old = format!("refs/wheelhouse/handoff/{}", p.id);
                    let new = format!("refs/wheelhouse/handoff/{id}");
                    let fetched = git(repo, &["fetch", "-q", &file.to_string_lossy(), &format!("{old}:{new}")], &[]).await;
                    let _ = std::fs::remove_file(&file);
                    fetched?;
                    p.bundle_len = 0;
                    p.id = id.clone();
                    let meta = serde_json::to_vec(&p)?;
                    let mut out = Vec::new();
                    out.extend_from_slice(&(meta.len() as u64).to_be_bytes());
                    out.extend_from_slice(&meta);
                    out.extend_from_slice(transcript);
                    out
                } else {
                    // The repository is not here yet, or nothing new was in the copy: unpack as it came.
                    body
                }
            }
            None => {
                let repo = self.find_repo(&t.repo, "").await.ok_or_else(|| anyhow!("no copy of the work reached this machine and it has no clone of {}", if t.repo.is_empty() { "the task's repository" } else { &t.repo }))?;
                let head = git(&repo, &["rev-parse", "--verify", "HEAD"], &[]).await?;
                let branch = git(&repo, &["symbolic-ref", "--short", "-q", "HEAD"], &[]).await.unwrap_or_default();
                let p = Package {
                    id: id.clone(),
                    repo: repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    remote: git(&repo, &["config", "--get", "remote.origin.url"], &[]).await.unwrap_or_default(),
                    commit: head.clone(),
                    head,
                    branch,
                    dirty: false,
                    agent: agent.to_string(),
                    note: format!("{from} went offline while working on {}. No copy of its uncommitted work reached this machine; this checkout is the last commit this machine has.", t.id),
                    from_name: from.to_string(),
                    task_id: t.id.clone(),
                    task_title: t.title.clone(),
                    task_description: t.description.clone(),
                    bundle_len: 0,
                    transcript_len: 0,
                };
                let meta = serde_json::to_vec(&p)?;
                let mut out = Vec::new();
                out.extend_from_slice(&(meta.len() as u64).to_be_bytes());
                out.extend_from_slice(&meta);
                out
            }
        };
        let received = self.handoff_receive(&body).await?;
        let _ = std::fs::remove_file(self.wip_path(&t.id));
        Ok((received.block, had_copy))
    }
}

pub(crate) async fn watch(d: Arc<Daemon>) {
    let mut pushed = HashMap::new();
    let mut last_push: Option<tokio::time::Instant> = None;
    loop {
        tokio::time::sleep(d.cfg.timing.lease_check).await;
        if !d.initialized() {
            continue;
        }
        let all = last_push.is_none_or(|t| t.elapsed() >= d.cfg.timing.wip_push);
        if all {
            last_push = Some(tokio::time::Instant::now());
        }
        // A newly claimed task gets its first copy at once, not at the next round.
        if let Err(e) = d.wip_round(&mut pushed, all).await {
            tracing::warn!("copying work in progress to a peer: {e:#}");
        }
        if let Err(e) = d.reassign_round().await {
            tracing::warn!("failover: {e:#}");
        }
    }
}
