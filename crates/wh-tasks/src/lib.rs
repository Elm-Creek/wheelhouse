//! The task board as a function of the event log.
//!
//! Every machine folds the same task events in the same order (by event id)
//! and so reaches the same board. Order is what settles a race: when two
//! sessions claim one task, the claim with the earlier id owns it and the
//! other is recorded as lost.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use wh_core::api::{LostClaim, Task, TaskComment, TaskLink, TaskOwner, TASK_STATUSES};
use wh_core::{clock, Event};

pub const CREATED: &str = "task.created";
pub const UPDATED: &str = "task.updated";
pub const CLAIMED: &str = "task.claimed";
pub const RELEASED: &str = "task.released";
pub const LAPSED: &str = "task.lapsed";
pub const COMPLETED: &str = "task.completed";
pub const COMMENTED: &str = "task.commented";
pub const LINKED: &str = "task.linked";
pub const UNLINKED: &str = "task.unlinked";
pub const HANDED_OFF: &str = "task.handed_off";
pub const DELETED: &str = "task.deleted";

/// How long a claim stands without its owner's machine renewing it.
pub const LEASE_MS: u64 = 10 * 60 * 1000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Fields {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_reassign: Option<bool>,
    /// YYYY-MM-DD; empty clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    /// Ids of tasks to finish first; empty clears them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Created {
    pub task: String,
    #[serde(flatten)]
    pub fields: Fields,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Claimed {
    pub task: String,
    #[serde(default)]
    pub agent: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Lapsed {
    pub task: String,
    /// The claim that lapsed. A lapse of any other claim is ignored.
    pub claim: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Completed {
    pub task: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub failed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HandedOff {
    pub task: String,
    pub to_machine: String,
    pub to_session: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Deserialize)]
struct Ref {
    task: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    link: Option<TaskLink>,
    #[serde(default)]
    fields: Option<Fields>,
}

/// A new task id: "T-" and six characters. Short, so agents spend few tokens on it.
pub fn new_id() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let s: String = wh_core::random_bytes::<6>().iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect();
    format!("T-{s}")
}

fn who(ev: &Event) -> String {
    match ev.author.kind.as_str() {
        "session" => ev.author.id.clone(),
        other => other.to_string(),
    }
}

/// Whether a session id names the owner. A task handed to a new session is
/// owned by its terminal block until the agent inside has a process id, so
/// either id may be a prefix of the other.
pub fn same_session(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a == b || a.starts_with(&format!("{b}#")) || b.starts_with(&format!("{a}#")))
}

#[derive(Default)]
pub struct Board {
    pub tasks: BTreeMap<String, Task>,
}

impl Board {
    /// Build the board from task events in id order.
    pub fn fold<'a>(events: impl IntoIterator<Item = &'a Event>) -> Self {
        let mut b = Board::default();
        for ev in events {
            b.apply(ev);
        }
        b
    }

    /// The event's author may act for the task's owner: the owning session,
    /// the daemon on the owner's machine, or the human.
    fn acts_for_owner(task: &Task, ev: &Event) -> bool {
        match (&task.owner, ev.author.kind.as_str()) {
            (_, "human") => true,
            (Some(o), "daemon") => o.machine == ev.origin,
            (Some(o), "session") => o.kind == "session" && o.machine == ev.origin && same_session(&o.session, &ev.author.id),
            _ => false,
        }
    }

    fn set_fields(task: &mut Task, f: Fields) {
        if let Some(v) = f.title {
            task.title = v;
        }
        if let Some(v) = f.description {
            task.description = v;
        }
        if let Some(v) = f.repo {
            task.repo = v;
        }
        if let Some(v) = f.priority {
            task.priority = v.min(3);
        }
        if let Some(v) = f.tags {
            task.tags = v;
        }
        if let Some(v) = f.parent {
            task.parent = v;
        }
        if let Some(v) = f.auto_reassign {
            task.auto_reassign = v;
        }
        if let Some(v) = f.due {
            task.due = v;
        }
        if let Some(v) = f.after {
            task.after = v;
        }
        if let Some(s) = f.status {
            if TASK_STATUSES.contains(&s.as_str()) && s != "claimed" {
                // Moving a task out of the working states gives it up.
                if matches!(s.as_str(), "backlog" | "ready" | "done" | "failed") {
                    task.owner = None;
                }
                // The working states need an owner; without one the task stays where it is.
                if !(matches!(s.as_str(), "in_progress" | "needs_review") && task.owner.is_none()) {
                    task.status = s;
                }
            }
        }
    }

    pub fn apply(&mut self, ev: &Event) {
        let ts = clock::id_ms(&ev.id).unwrap_or(0);
        if ev.kind == CREATED {
            let Ok(c) = ev.payload_as::<Created>() else { return };
            if self.tasks.contains_key(&c.task) || c.task.is_empty() {
                return;
            }
            let mut task = Task { id: c.task.clone(), status: "ready".into(), priority: 2, created_by: who(ev), created_ms: ts, updated_ms: ts, ..Default::default() };
            Self::set_fields(&mut task, c.fields);
            self.tasks.insert(c.task, task);
            return;
        }
        let Ok(r) = ev.payload_as::<Ref>() else { return };
        if ev.kind == DELETED {
            // Only the human deletes tasks.
            if ev.author.kind == "human" {
                self.tasks.remove(&r.task);
            }
            return;
        }
        let Some(task) = self.tasks.get_mut(&r.task) else { return };
        match ev.kind.as_str() {
            UPDATED => {
                let Some(f) = r.fields else { return };
                // While a session holds the task, only it and the human change its status.
                let mut f = f;
                if f.status.is_some() && task.owner.is_some() && !Self::acts_for_owner(task, ev) {
                    f.status = None;
                }
                Self::set_fields(task, f);
            }
            CLAIMED => {
                let agent = ev.payload_as::<Claimed>().map(|c| c.agent).unwrap_or_default();
                let claimant = who(ev);
                match &task.owner {
                    Some(o) if o.machine == ev.origin && (o.kind == ev.author.kind) && (o.kind == "human" || same_session(&o.session, &ev.author.id)) => return,
                    Some(o) => {
                        task.lost_claims.push(LostClaim { session: claimant, machine: ev.origin.clone(), ts_ms: ts, won_by: if o.kind == "human" { "human".into() } else { o.session.clone() } });
                    }
                    None if matches!(task.status.as_str(), "backlog" | "ready") => {
                        task.owner = Some(TaskOwner {
                            kind: if ev.author.kind == "session" { "session".into() } else { "human".into() },
                            session: if ev.author.kind == "session" { ev.author.id.clone() } else { String::new() },
                            agent,
                            machine: ev.origin.clone(),
                            claim: ev.id.clone(),
                            since_ms: ts,
                        });
                        task.machine = ev.origin.clone();
                        if ev.author.kind == "session" && !task.sessions.contains(&ev.author.id) {
                            task.sessions.push(ev.author.id.clone());
                        }
                        task.status = "claimed".into();
                    }
                    // Finished tasks are not claimable.
                    None => return,
                }
            }
            RELEASED => {
                if !Self::acts_for_owner(task, ev) || task.owner.is_none() {
                    return;
                }
                task.owner = None;
                task.status = "ready".into();
            }
            LAPSED => {
                let Ok(l) = ev.payload_as::<Lapsed>() else { return };
                if let Some(o) = task.owner.as_ref().filter(|o| o.claim == l.claim) {
                    (task.lapsed_from, task.lapsed_agent, task.lapsed_claim) = (o.machine.clone(), o.agent.clone(), o.claim.clone());
                    task.owner = None;
                    task.status = "ready".into();
                } else {
                    return;
                }
            }
            COMPLETED => {
                let Ok(c) = ev.payload_as::<Completed>() else { return };
                if !Self::acts_for_owner(task, ev) {
                    return;
                }
                task.owner = None;
                task.status = if c.failed { "failed".into() } else { "done".into() };
                task.summary = c.summary;
            }
            COMMENTED => {
                task.comments.push(TaskComment { by: who(ev), machine: ev.origin.clone(), ts_ms: ts, body: r.body });
            }
            LINKED => {
                let Some(link) = r.link else { return };
                match task.links.iter_mut().find(|l| l.url == link.url) {
                    Some(existing) => *existing = link,
                    None => task.links.push(link),
                }
            }
            UNLINKED => task.links.retain(|l| l.url != r.url),
            HANDED_OFF => {
                let Ok(h) = ev.payload_as::<HandedOff>() else { return };
                if !Self::acts_for_owner(task, ev) && task.owner.is_some() {
                    return;
                }
                task.owner = Some(TaskOwner { kind: "session".into(), session: h.to_session.clone(), agent: h.agent, machine: h.to_machine.clone(), claim: ev.id.clone(), since_ms: ts });
                task.machine = h.to_machine;
                task.sessions.push(h.to_session);
                task.handoff_note = h.note;
                if matches!(task.status.as_str(), "backlog" | "ready") {
                    task.status = "claimed".into();
                }
            }
            _ => return,
        }
        if task.owner.is_some() || task.status != "ready" {
            (task.lapsed_from, task.lapsed_agent, task.lapsed_claim) = Default::default();
        }
        task.updated_ms = ts;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wh_core::{Author, Clock, MachineKey, GENESIS_PREV};

    struct M {
        key: MachineKey,
        clock: Clock,
        seq: u64,
    }

    impl M {
        fn new() -> Self {
            let key = MachineKey::generate();
            Self { clock: Clock::new(&key.machine_id()), key, seq: 0 }
        }
        fn ev(&mut self, author: Author, kind: &str, payload: serde_json::Value) -> Event {
            self.seq += 1;
            Event::create(&self.key, &self.clock, self.seq, GENESIS_PREV, author, kind, &payload).unwrap()
        }
    }

    fn board(mut evs: Vec<Event>) -> Board {
        evs.sort_by(|a, b| a.id.cmp(&b.id));
        Board::fold(&evs)
    }

    #[test]
    fn earlier_claim_wins_whatever_order_events_arrive_in() {
        let (mut a, mut b) = (M::new(), M::new());
        let create = a.ev(Author::human(), CREATED, json!({"task": "T-1", "title": "fix it"}));
        b.clock.observe(&create.id);
        let first = a.ev(Author::session("blk:1#10"), CLAIMED, json!({"task": "T-1", "agent": "claude-code"}));
        // b claims without having seen a's claim, a moment later.
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = b.ev(Author::session("blk:9#77"), CLAIMED, json!({"task": "T-1", "agent": "codex"}));
        assert!(first.id < second.id);

        for order in [vec![create.clone(), first.clone(), second.clone()], vec![second.clone(), create.clone(), first.clone()]] {
            let t = board(order).tasks.remove("T-1").unwrap();
            let owner = t.owner.unwrap();
            assert_eq!((owner.session.as_str(), owner.machine.as_str()), ("blk:1#10", a.key.machine_id().as_str()));
            assert_eq!(t.status, "claimed");
            assert_eq!(t.lost_claims.len(), 1);
            assert_eq!(t.lost_claims[0].session, "blk:9#77");
        }
    }

    #[test]
    fn only_the_owner_or_the_human_gives_a_task_up() {
        let (mut a, mut b) = (M::new(), M::new());
        let mut evs = vec![a.ev(Author::human(), CREATED, json!({"task": "T-1", "title": "x"}))];
        evs.push(a.ev(Author::session("s1"), CLAIMED, json!({"task": "T-1"})));
        b.clock.observe(&evs[1].id);
        // Another session cannot release, complete, or move it.
        evs.push(b.ev(Author::session("s2"), RELEASED, json!({"task": "T-1"})));
        evs.push(b.ev(Author::session("s2"), COMPLETED, json!({"task": "T-1", "summary": "mine"})));
        evs.push(b.ev(Author::session("s2"), UPDATED, json!({"task": "T-1", "fields": {"status": "done", "title": "renamed"}})));
        let t = board(evs.clone()).tasks.remove("T-1").unwrap();
        assert_eq!(t.status, "claimed");
        assert_eq!(t.owner.as_ref().unwrap().session, "s1");
        assert_eq!(t.title, "renamed", "fields other than status are open to everyone");

        a.clock.observe(&evs.last().unwrap().id);
        evs.push(a.ev(Author::session("s1"), UPDATED, json!({"task": "T-1", "fields": {"status": "in_progress"}})));
        evs.push(a.ev(Author::session("s1"), COMPLETED, json!({"task": "T-1", "summary": "done it"})));
        let t = board(evs).tasks.remove("T-1").unwrap();
        assert_eq!((t.status.as_str(), t.summary.as_str(), t.owner), ("done", "done it", None));
    }

    #[test]
    fn a_lapse_frees_only_the_claim_it_names() {
        let (mut a, mut b) = (M::new(), M::new());
        let mut evs = vec![a.ev(Author::human(), CREATED, json!({"task": "T-1", "title": "x"}))];
        let claim = a.ev(Author::session("s1"), CLAIMED, json!({"task": "T-1"}));
        evs.push(claim.clone());
        b.clock.observe(&claim.id);
        evs.push(b.ev(Author::daemon(), LAPSED, json!({"task": "T-1", "claim": "not-this-one"})));
        assert_eq!(board(evs.clone()).tasks["T-1"].status, "claimed");
        evs.push(b.ev(Author::daemon(), LAPSED, json!({"task": "T-1", "claim": claim.id})));
        evs.push(b.ev(Author::session("s2"), CLAIMED, json!({"task": "T-1"})));
        let t = board(evs).tasks.remove("T-1").unwrap();
        assert_eq!(t.owner.unwrap().session, "s2");
    }

    #[test]
    fn handoff_moves_ownership_and_agents_cannot_delete() {
        let (mut a, b) = (M::new(), M::new());
        let mut evs = vec![a.ev(Author::human(), CREATED, json!({"task": "T-1", "title": "x"}))];
        evs.push(a.ev(Author::session("blk:1#5"), CLAIMED, json!({"task": "T-1"})));
        evs.push(a.ev(Author::daemon(), HANDED_OFF, json!({"task": "T-1", "to_machine": b.key.machine_id(), "to_session": "blk:2", "note": "half done"})));
        evs.push(a.ev(Author::session("blk:1#5"), DELETED, json!({"task": "T-1"})));
        let t = board(evs.clone()).tasks.remove("T-1").expect("an agent's delete is ignored");
        let o = t.owner.unwrap();
        assert_eq!((o.machine, o.session.as_str()), (b.key.machine_id(), "blk:2"));
        assert!(same_session("blk:2", "blk:2#991"), "the block owns the task until the agent's pid is known");
        assert_eq!(t.handoff_note, "half done");
        evs.push(a.ev(Author::human(), DELETED, json!({"task": "T-1"})));
        assert!(board(evs).tasks.is_empty());
    }
}
