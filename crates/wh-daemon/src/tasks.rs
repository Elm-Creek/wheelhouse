//! Task operations. Each one checks what it can, appends an event, and
//! answers from the board as it then stands.

use crate::Daemon;
use anyhow::{anyhow, bail, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use wh_adapters::links::{self, Links};
use wh_core::api::{Heartbeat, Task, TaskLink};
use wh_core::{Author, EphEntry};
use wh_tasks::{Board, Fields};

/// Who is asking: the human, or an agent session identified by the client.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    pub session: Option<String>,
    pub agent: String,
    pub(crate) daemon: bool,
    /// The local program that asked, when the request came over the socket.
    pub(crate) peer: Option<crate::presence::Peer>,
}

impl Caller {
    pub fn human() -> Self {
        Self::default()
    }

    pub fn session(id: &str, agent: &str) -> Self {
        Self { session: Some(id.to_string()), agent: agent.to_string(), daemon: false, peer: None }
    }

    pub fn author(&self) -> Author {
        match &self.session {
            Some(id) => Author::session(id),
            None if self.daemon => Author::daemon(),
            None => Author::human(),
        }
    }

    /// The daemon itself speaking, as when it announces a job's result.
    pub(crate) fn as_daemon(mut self) -> Self {
        self.daemon = true;
        self
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct NewTask {
    #[serde(default)]
    pub title: String,
    #[serde(flatten)]
    pub fields: Fields,
    /// A ticket or page to create the task from, or just to attach.
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Filter {
    pub status: Option<String>,
    pub repo: Option<String>,
    /// Machine name or id.
    pub machine: Option<String>,
    /// Only tasks the calling session holds.
    #[serde(default)]
    pub mine: bool,
    /// Only unowned tasks this machine is able to take.
    #[serde(default)]
    pub available: bool,
    /// Include finished tasks.
    #[serde(default)]
    pub all: bool,
}

impl Daemon {
    /// The board as of the newest event held.
    pub fn board(&self) -> Result<Arc<Board>> {
        let count = self.store.count()?;
        let mut cache = self.board.lock().unwrap();
        if let Some((n, b)) = cache.as_ref() {
            if *n == count {
                return Ok(b.clone());
            }
        }
        let board = Arc::new(Board::fold(&self.store.events_by_kind("task.")?));
        *cache = Some((count, board.clone()));
        Ok(board)
    }

    /// Find a task by id or by an unambiguous start of its id.
    pub fn task(&self, id: &str) -> Result<Task> {
        let board = self.board()?;
        let want = id.trim().to_lowercase();
        let want = if want.starts_with("t-") { format!("T-{}", &want[2..]) } else { format!("T-{want}") };
        if let Some(t) = board.tasks.get(&want) {
            return Ok(self.decorate(t.clone(), &board));
        }
        let mut hits = board.tasks.values().filter(|t| t.id.starts_with(&want));
        match (hits.next(), hits.next()) {
            (Some(t), None) => Ok(self.decorate(t.clone(), &board)),
            (None, _) => bail!("no task {id}"),
            _ => bail!("{id} matches more than one task; give more of the id"),
        }
    }

    /// Fill in what is computed at read time.
    fn decorate(&self, mut t: Task, board: &wh_tasks::Board) -> Task {
        if !matches!(t.status.as_str(), "done" | "failed") {
            if let Some(l) = t.links.iter().find(|l| links::is_closed(&l.status)) {
                t.mismatch = format!("{} is {} outside, but this task is still {}", if l.reference.is_empty() { &l.url } else { &l.reference }, l.status, t.status.replace('_', " "));
            }
            // A task waits only on tasks that still exist and are not done.
            t.blocked_by = t.after.iter().filter(|a| board.tasks.get(*a).is_some_and(|x| x.status != "done")).cloned().collect();
            t.overdue = !t.due.is_empty() && t.due.as_str() < chrono::Local::now().format("%Y-%m-%d").to_string().as_str();
        }
        t
    }

    /// Check the due day and the tasks to wait for, as a person or agent wrote them.
    fn settle_fields(&self, id: &str, f: &mut Fields) -> Result<()> {
        if let Some(d) = f.due.as_mut() {
            *d = d.trim().to_string();
            if !d.is_empty() && chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_err() {
                bail!("write the due day as YYYY-MM-DD, for example 2026-12-24");
            }
        }
        if let Some(after) = f.after.as_mut() {
            let board = self.board()?;
            let mut ids = Vec::new();
            for a in after.iter().map(|a| a.trim()).filter(|a| !a.is_empty()) {
                let t = board.tasks.get(a).or_else(|| board.tasks.values().find(|t| t.id.eq_ignore_ascii_case(a))).ok_or_else(|| anyhow!("no task {a} to wait for"))?;
                if t.id == id {
                    bail!("a task cannot wait for itself");
                }
                // Following what that task waits for must never lead back here.
                let (mut seen, mut todo) = (std::collections::HashSet::new(), vec![t.id.clone()]);
                while let Some(x) = todo.pop() {
                    if x == id {
                        bail!("{} already waits for {id}, so {id} cannot wait for it", t.id);
                    }
                    if seen.insert(x.clone()) {
                        todo.extend(board.tasks.get(&x).map(|t| t.after.clone()).unwrap_or_default());
                    }
                }
                if !ids.contains(&t.id) {
                    ids.push(t.id.clone());
                }
            }
            *after = ids;
        }
        Ok(())
    }

    pub fn tasks(&self, caller: &Caller, f: &Filter) -> Result<Vec<Task>> {
        let board = self.board()?;
        let machine = match &f.machine {
            Some(m) => Some(self.machine_id(m)?),
            None => None,
        };
        let me = self.self_heartbeat();
        let mut out: Vec<Task> = board
            .tasks
            .values()
            .filter(|t| f.all || f.status.is_some() || !matches!(t.status.as_str(), "done" | "failed"))
            .filter(|t| f.status.as_ref().is_none_or(|s| s.replace(['-', ' '], "_") == t.status))
            .filter(|t| f.repo.as_ref().is_none_or(|r| r.eq_ignore_ascii_case(&t.repo)))
            .filter(|t| machine.as_ref().is_none_or(|m| &t.machine == m))
            .filter(|t| !f.mine || t.owner.as_ref().is_some_and(|o| o.machine == self.id && caller.session.as_ref().is_some_and(|s| wh_tasks::same_session(s, &o.session))))
            .cloned()
            .map(|t| self.decorate(t, &board))
            .filter(|t| !f.available || (t.status == "ready" && t.blocked_by.is_empty() && cannot_take(t, &me).is_none()))
            .collect();
        out.sort_by(|a, b| (a.priority, a.created_ms).cmp(&(b.priority, b.created_ms)));
        Ok(out)
    }

    fn links(&self) -> Links<'_> {
        Links { keystore: self.keystore.as_ref(), http: self.http.clone() }
    }

    /// What this machine currently says about itself.
    pub(crate) fn self_heartbeat(&self) -> Heartbeat {
        Heartbeat { tags: self.tags(), providers: self.providers.lock().unwrap().clone(), agents: self.agents.keys().cloned().collect(), session_adapter: self.sessions.name().into(), name: self.name.clone(), ..Default::default() }
    }

    pub(crate) fn heartbeat_of(&self, machine: &str) -> Option<(Heartbeat, u64)> {
        if machine == self.id {
            return Some((self.self_heartbeat(), wh_core::now_ms()));
        }
        let all = self.store.state_all().ok()?;
        let (e, received) = all.iter().find(|(e, _)| e.origin == machine && e.key == "hb")?;
        Some((e.value_as().ok()?, *received))
    }

    /// Resolve a machine name or id prefix to an id.
    pub fn machine_id(&self, name: &str) -> Result<String> {
        let view = self.fleet_view()?;
        let want = name.trim().to_lowercase();
        let hits: Vec<_> = view.machines.iter().filter(|m| m.name.to_lowercase() == want || (want.len() >= 6 && m.id.starts_with(&want))).collect();
        match hits.as_slice() {
            [one] => Ok(one.id.clone()),
            [] => bail!("no machine named \"{name}\" in this fleet"),
            _ => bail!("\"{name}\" matches more than one machine; use its id"),
        }
    }

    /// Whether this daemon is in touch with enough of the fleet to judge that
    /// `owner` has gone quiet, rather than being the one that is cut off. It
    /// must hear from most of the other machines. With only two machines
    /// there is nobody else to ask, so silence is taken at face value.
    pub(crate) fn hears_the_fleet(&self, owner: &str, state: &[(EphEntry, u64)]) -> bool {
        let Some(members) = self.members() else { return false };
        let others: Vec<_> = members.active().map(|(id, _)| id.clone()).filter(|id| *id != self.id && id != owner).collect();
        let now = wh_core::now_ms();
        let fresh = self.cfg.timing.offline_after.as_millis() as u64;
        let heard = others.iter().filter(|id| state.iter().any(|(e, r)| &e.origin == *id && e.key == "hb" && now.saturating_sub(*r) < fresh)).count();
        others.is_empty() || heard * 2 > others.len()
    }

    /// One quick exchange with every peer, so an answer reflects what the
    /// fleet knows and not only this machine.
    pub(crate) async fn sync_now(&self, limit: Duration) {
        let Some(members) = self.members() else { return };
        let peers: Vec<String> = members.active().map(|(id, _)| id.clone()).filter(|id| *id != self.id && !self.is_blocked(id)).collect();
        let all = futures::future::join_all(peers.iter().map(|p| crate::peer::sync_with(self, p)));
        let _ = tokio::time::timeout(limit, all).await;
    }

    fn need_fleet(&self) -> Result<()> {
        if !self.initialized() {
            bail!("this machine is not in a fleet yet");
        }
        Ok(())
    }

    pub async fn task_create(&self, caller: &Caller, mut req: NewTask) -> Result<Task> {
        self.need_fleet()?;
        let mut link: Option<TaskLink> = None;
        if let Some(url) = req.url.as_deref().filter(|u| !u.trim().is_empty()) {
            let parsed = links::parse(url);
            if parsed.provider == "url" {
                link = Some(parsed);
            } else {
                match self.links().fetch(&parsed).await {
                    Ok(f) => {
                        if req.title.trim().is_empty() {
                            req.title = f.link.title.clone();
                        }
                        if req.fields.description.as_deref().unwrap_or("").is_empty() && !f.summary.is_empty() {
                            req.fields.description = Some(f.summary);
                        }
                        link = Some(f.link);
                    }
                    // Without a credential the task can still point at the ticket.
                    Err(e) if !req.title.trim().is_empty() => {
                        tracing::info!("could not read {url}: {e}");
                        link = Some(parsed);
                    }
                    Err(e) => bail!("could not read {url}: {e}. Give a title to create the task anyway."),
                }
            }
        }
        if req.title.trim().is_empty() {
            bail!("a task needs a title");
        }
        self.settle_fields("", &mut req.fields)?;
        if let Some(s) = &req.fields.status {
            if !matches!(s.as_str(), "backlog" | "ready") {
                bail!("a new task starts as backlog or ready");
            }
        }
        req.fields.title = Some(req.title.trim().to_string());
        let id = wh_tasks::new_id();
        self.append(caller.author(), wh_tasks::CREATED, &wh_tasks::Created { task: id.clone(), fields: req.fields })?;
        if let Some(link) = link {
            self.append(caller.author(), wh_tasks::LINKED, &serde_json::json!({"task": id, "link": link}))?;
        }
        self.task(&id)
    }

    pub async fn task_claim(&self, caller: &Caller, id: &str) -> Result<Task> {
        self.need_fleet()?;
        let t = self.task(id)?;
        let is_me = |t: &Task| match (&t.owner, &caller.session) {
            (Some(o), Some(s)) => o.machine == self.id && wh_tasks::same_session(s, &o.session),
            (Some(o), None) => o.kind == "human",
            _ => false,
        };
        if is_me(&t) {
            return Ok(t);
        }
        if let Some(o) = &t.owner {
            bail!("{} is already claimed by {}", t.id, self.describe_owner(o));
        }
        if !matches!(t.status.as_str(), "backlog" | "ready") {
            bail!("{} is {} and cannot be claimed", t.id, t.status.replace('_', " "));
        }
        if caller.session.is_some() {
            if !t.blocked_by.is_empty() {
                bail!("{} waits for {} to be done first", t.id, t.blocked_by.join(", "));
            }
            if let Some(why) = cannot_take(&t, &self.self_heartbeat()) {
                bail!("this machine cannot take {}: {why}", t.id);
            }
        }
        self.append(caller.author(), wh_tasks::CLAIMED, &wh_tasks::Claimed { task: t.id.clone(), agent: caller.agent.clone() })?;
        // Another machine may have claimed it a moment earlier; look before answering.
        self.sync_now(Duration::from_millis(1500)).await;
        let now = self.task(&t.id)?;
        if !is_me(&now) {
            match &now.owner {
                Some(o) => bail!("lost the claim on {}: {} got there first. Stop work on it.", t.id, self.describe_owner(o)),
                None => bail!("{} could not be claimed", t.id),
            }
        }
        self.refresh_links(&now);
        Ok(now)
    }

    pub(crate) fn describe_owner(&self, o: &wh_core::api::TaskOwner) -> String {
        let machine = self.heartbeat_of(&o.machine).map(|(h, _)| h.name).filter(|n| !n.is_empty()).unwrap_or_else(|| o.machine[..8].to_string());
        if o.kind == "human" {
            "the human".into()
        } else {
            format!("{} on {machine}", if o.agent.is_empty() { "a session" } else { &o.agent })
        }
    }

    /// The caller holds the task, or is the human.
    fn must_hold(&self, caller: &Caller, t: &Task) -> Result<()> {
        let Some(s) = &caller.session else { return Ok(()) };
        match &t.owner {
            Some(o) if o.kind == "session" && o.machine == self.id && wh_tasks::same_session(s, &o.session) => Ok(()),
            Some(o) => Err(anyhow!("{} is held by {}, not by this session", t.id, self.describe_owner(o))),
            None => Err(anyhow!("{} is not claimed; claim it first", t.id)),
        }
    }

    pub fn task_update(&self, caller: &Caller, id: &str, mut fields: Fields) -> Result<Task> {
        let t = self.task(id)?;
        self.settle_fields(&t.id, &mut fields)?;
        if let Some(s) = fields.status.take() {
            let s = s.trim().to_lowercase().replace(['-', ' '], "_");
            if !wh_core::api::TASK_STATUSES.contains(&s.as_str()) {
                bail!("unknown status \"{s}\"; use one of: {}", wh_core::api::TASK_STATUSES.join(", "));
            }
            if s == "claimed" {
                bail!("claim the task instead of setting its status to claimed");
            }
            if matches!(s.as_str(), "in_progress" | "needs_review") && t.owner.is_none() {
                bail!("{} has no owner; claim it before marking it {}", t.id, s.replace('_', " "));
            }
            if t.owner.is_some() {
                self.must_hold(caller, &t)?;
            }
            fields.status = Some(s);
        }
        self.append(caller.author(), wh_tasks::UPDATED, &serde_json::json!({"task": t.id, "fields": fields}))?;
        self.task(&t.id)
    }

    pub fn task_comment(&self, caller: &Caller, id: &str, body: &str) -> Result<Task> {
        let t = self.task(id)?;
        if body.trim().is_empty() {
            bail!("the comment is empty");
        }
        self.append(caller.author(), wh_tasks::COMMENTED, &serde_json::json!({"task": t.id, "body": body.trim()}))?;
        self.task(&t.id)
    }

    pub fn task_release(&self, caller: &Caller, id: &str) -> Result<Task> {
        let t = self.task(id)?;
        if t.owner.is_none() {
            bail!("{} is not claimed", t.id);
        }
        self.must_hold(caller, &t)?;
        self.append(caller.author(), wh_tasks::RELEASED, &serde_json::json!({"task": t.id}))?;
        self.task(&t.id)
    }

    pub async fn task_complete(&self, caller: &Caller, id: &str, summary: &str, failed: bool) -> Result<Task> {
        let t = self.task(id)?;
        self.must_hold(caller, &t)?;
        self.append(caller.author(), wh_tasks::COMPLETED, &wh_tasks::Completed { task: t.id.clone(), summary: summary.trim().to_string(), failed })?;
        let done = self.task(&t.id)?;
        // Write-back is off unless the repository is listed, and only ever comments.
        if !failed && self.cfg.writeback.iter().any(|r| r.eq_ignore_ascii_case(&done.repo)) {
            let body = format!("Wheelhouse task {} is done.\n\n{}", done.id, done.summary);
            for l in done.links.iter().filter(|l| l.provider != "url") {
                if let Err(e) = self.links().comment(l, &body).await {
                    tracing::warn!("write-back to {}: {e}", l.url);
                }
            }
        }
        Ok(done)
    }

    pub fn task_delete(&self, caller: &Caller, id: &str) -> Result<()> {
        self.human(caller, &format!("delete task {id}"), false)?;
        let t = self.task(id)?;
        self.append(Author::human(), wh_tasks::DELETED, &serde_json::json!({"task": t.id}))?;
        Ok(())
    }

    pub async fn task_link_add(&self, caller: &Caller, id: &str, url: &str) -> Result<Task> {
        let t = self.task(id)?;
        let parsed = links::parse(url);
        let link = if parsed.provider == "url" { parsed } else { self.links().fetch(&parsed).await.map(|f| f.link).unwrap_or(parsed) };
        self.append(caller.author(), wh_tasks::LINKED, &serde_json::json!({"task": t.id, "link": link}))?;
        self.task(&t.id)
    }

    /// The full text of a task's outside tickets, read with this machine's
    /// credentials. Also refreshes the stored snapshot.
    pub async fn task_link_fetch(&self, id: &str, which: Option<&str>) -> Result<String> {
        let t = self.task(id)?;
        let wanted: Vec<&TaskLink> = t.links.iter().filter(|l| l.provider != "url").filter(|l| which.is_none_or(|w| l.url == w || l.reference.eq_ignore_ascii_case(w))).collect();
        if wanted.is_empty() {
            bail!("{} has no outside ticket to read", t.id);
        }
        let mut out = Vec::new();
        for l in wanted {
            match self.links().fetch(l).await {
                Ok(f) => {
                    self.store_snapshot(&t.id, l, &f.link)?;
                    out.push(f.detail);
                }
                Err(e) => out.push(format!("{} could not be read: {e}. Last known: {} ({})", l.url, l.title, l.status)),
            }
        }
        Ok(out.join("\n\n=====\n\n"))
    }

    fn store_snapshot(&self, task: &str, old: &TaskLink, new: &TaskLink) -> Result<()> {
        let same = |a: &TaskLink, b: &TaskLink| a.title == b.title && a.status == b.status && a.assignee == b.assignee && a.updated == b.updated;
        if !same(old, new) {
            self.append(Author::daemon(), wh_tasks::LINKED, &serde_json::json!({"task": task, "link": new}))?;
        }
        Ok(())
    }

    /// Refresh a task's snapshots in the background if they are stale.
    pub(crate) fn refresh_links(self: &Self, t: &Task) {
        let stale: Vec<TaskLink> = t.links.iter().filter(|l| l.provider != "url" && wh_core::now_ms().saturating_sub(l.fetched_ms) > 5 * 60 * 1000).cloned().collect();
        if stale.is_empty() {
            return;
        }
        let Some(d) = self.me.upgrade() else { return };
        let task = t.id.clone();
        tokio::spawn(async move {
            for l in stale {
                if !d.providers.lock().unwrap().contains(&l.provider) {
                    continue;
                }
                if let Ok(f) = d.links().fetch(&l).await {
                    let _ = d.store_snapshot(&task, &l, &f.link);
                }
            }
        });
    }

    /// Store a provider credential in this machine's keystore.
    pub fn provider_set(&self, provider: &str, secret: &str) -> Result<()> {
        if !links::PROVIDERS[1..].contains(&provider) {
            bail!("unknown provider \"{provider}\"; use one of: {}. GitHub uses the gh login.", links::PROVIDERS[1..].join(", "));
        }
        self.keystore.set(&format!("provider-{provider}"), secret.trim())?;
        let mut p = self.providers.lock().unwrap();
        if !p.iter().any(|x| x == provider) {
            p.push(provider.to_string());
        }
        Ok(())
    }
}

/// Why a machine cannot work on a task, or None if it can.
pub fn cannot_take(t: &Task, hb: &Heartbeat) -> Option<String> {
    let missing: Vec<&String> = t.tags.iter().filter(|tag| !hb.tags.contains(tag)).collect();
    if !missing.is_empty() {
        return Some(format!("it lacks the tag {}", missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
    }
    let need: BTreeMap<&str, ()> = t.links.iter().filter(|l| l.provider != "url").map(|l| (l.provider.as_str(), ())).collect();
    let lacking: Vec<&str> = need.keys().filter(|p| !hb.providers.iter().any(|x| x == *p)).copied().collect();
    if !lacking.is_empty() {
        return Some(format!("it has no {} credential", lacking.join(" or ")));
    }
    None
}
