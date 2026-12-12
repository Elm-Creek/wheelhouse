//! Fleet membership and the sync protocol, independent of any transport.
//!
//! Each machine appends only to its own signed log. Two peers compare, per
//! machine, how far they hold its log, and send each other the difference.
//! Nothing is ever edited, so there is nothing to merge.

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use wh_core::{Clock, EphEntry, Event, MachineId};
use wh_eventlog::{Insert, Store, StoreError};

pub const KIND_FLEET_CREATED: &str = "fleet.created";
pub const KIND_MACHINE_JOINED: &str = "machine.joined";
pub const KIND_MACHINE_REMOVED: &str = "machine.removed";

/// Most events sent in one message.
pub const BATCH: usize = 2000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FleetCreated {
    pub fleet_name: String,
    pub machine_name: String,
    #[serde(default)]
    pub addrs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MachineJoined {
    pub machine: MachineId,
    pub name: String,
    #[serde(default)]
    pub addrs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MachineRemoved {
    pub machine: MachineId,
    /// The last entry of the removed machine's log that the fleet keeps.
    pub final_seq: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Member {
    pub name: String,
    pub addrs: Vec<String>,
    /// Id of the event that admitted this machine; orders machines by arrival.
    pub joined_at: String,
    /// Set once the machine has been removed.
    pub final_seq: Option<u64>,
}

/// Who belongs to the fleet, computed from the log. The fleet id is the
/// machine id of the machine that created the fleet; every other member is
/// admitted by an event signed by an existing member.
#[derive(Clone, Debug, Default)]
pub struct Members {
    pub fleet_id: MachineId,
    pub fleet_name: String,
    pub all: BTreeMap<MachineId, Member>,
}

impl Members {
    pub fn compute(store: &Store, fleet_id: &str) -> Result<Self, StoreError> {
        let mut m = Members { fleet_id: fleet_id.to_string(), ..Default::default() };
        m.all.insert(fleet_id.to_string(), Member::default());
        for ev in store.events_by_kind(KIND_FLEET_CREATED)? {
            if ev.origin == fleet_id && ev.seq == 1 {
                if let Ok(p) = ev.payload_as::<FleetCreated>() {
                    m.fleet_name = p.fleet_name;
                    let root = m.all.get_mut(fleet_id).unwrap();
                    root.name = p.machine_name;
                    root.addrs = p.addrs;
                    root.joined_at = ev.id.clone();
                }
            }
        }
        let events = store.events_by_kind("machine.")?;
        // Removals first: they bound which of a removed machine's events count.
        // A removal counts only if its author is itself a member, so iterate
        // joins and removals together until nothing changes.
        loop {
            let mut changed = false;
            for ev in &events {
                if !m.accepts(&ev.origin, ev.seq) {
                    continue;
                }
                if ev.kind == KIND_MACHINE_JOINED {
                    if let Ok(p) = ev.payload_as::<MachineJoined>() {
                        if p.machine.len() == 64 && !m.all.contains_key(&p.machine) {
                            m.all.insert(p.machine, Member { name: p.name, addrs: p.addrs, joined_at: ev.id.clone(), final_seq: None });
                            changed = true;
                        }
                    }
                } else if ev.kind == KIND_MACHINE_REMOVED {
                    if let Ok(p) = ev.payload_as::<MachineRemoved>() {
                        if let Some(t) = m.all.get_mut(&p.machine) {
                            if t.final_seq.map_or(true, |f| p.final_seq < f) {
                                t.final_seq = Some(p.final_seq);
                                changed = true;
                            }
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        Ok(m)
    }

    /// Whether entry `seq` of `origin`'s log belongs in the fleet's log.
    pub fn accepts(&self, origin: &str, seq: u64) -> bool {
        match self.all.get(origin) {
            Some(m) => m.final_seq.map_or(true, |f| seq <= f),
            None => false,
        }
    }

    pub fn is_active(&self, machine: &str) -> bool {
        self.all.get(machine).is_some_and(|m| m.final_seq.is_none())
    }

    pub fn active(&self) -> impl Iterator<Item = (&MachineId, &Member)> {
        self.all.iter().filter(|(_, m)| m.final_seq.is_none())
    }

    /// Machines in the order they joined, creator first.
    pub fn by_arrival(&self) -> Vec<&MachineId> {
        let mut v: Vec<_> = self.all.iter().collect();
        v.sort_by(|a, b| (a.0 != &self.fleet_id, &a.1.joined_at).cmp(&(b.0 != &self.fleet_id, &b.1.joined_at)));
        v.into_iter().map(|(id, _)| id).collect()
    }
}

// ---- wire messages ----

#[derive(Debug, Serialize, Deserialize)]
pub struct SyncRequest {
    pub fleet_id: String,
    pub vector: BTreeMap<String, u64>,
    pub state_vector: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SyncResponse {
    pub vector: BTreeMap<String, u64>,
    pub state_vector: BTreeMap<String, String>,
    pub events: Vec<Event>,
    pub state: Vec<EphEntry>,
    pub more: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PushRequest {
    pub fleet_id: String,
    pub events: Vec<Event>,
    pub state: Vec<EphEntry>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PushResponse {
    pub added: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairRequest {
    pub machine_id: String,
    pub name: String,
    pub addrs: Vec<String>,
    pub nonce: String,
    pub proof: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairResponse {
    pub fleet_id: String,
    pub fleet_name: String,
    pub sponsor_id: String,
    pub sponsor_name: String,
    pub proof: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Hello {
    pub product: String,
    pub version: String,
    pub name: String,
    pub initialized: bool,
    /// Absent from daemons older than the network view.
    #[serde(default)]
    pub machine_id: String,
    #[serde(default)]
    pub fleet_id: Option<String>,
    #[serde(default)]
    pub fleet_name: Option<String>,
}

/// Proof that the sender knows the one-time pairing code.
pub fn pair_proof(code: &str, role: &str, parts: &[&str]) -> String {
    let normal: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(normal.as_bytes()).expect("hmac takes any key length");
    mac.update(b"WH-PAIR-1");
    mac.update(role.as_bytes());
    for p in parts {
        mac.update(&(p.len() as u32).to_be_bytes());
        mac.update(p.as_bytes());
    }
    hex::encode(mac.finalize().into_bytes())
}

pub fn proof_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---- sync logic ----

/// Events we hold that the owner of `theirs` lacks, at most `limit`. Logs are
/// sent in the order machines joined, so the event admitting a machine always
/// travels before that machine's own log.
pub fn events_for(store: &Store, members: &Members, theirs: &BTreeMap<String, u64>, limit: usize) -> Result<(Vec<Event>, bool), StoreError> {
    let mine = store.vector()?;
    let mut out = Vec::new();
    for origin in members.by_arrival() {
        let have = mine.get(origin).copied().unwrap_or(0);
        let they = theirs.get(origin).copied().unwrap_or(0);
        if have <= they {
            continue;
        }
        if out.len() >= limit {
            return Ok((out, true));
        }
        out.extend(store.events_after(origin, they, limit - out.len())?);
        if out.last().is_some_and(|e| &e.origin == origin && e.seq < have) {
            return Ok((out, true));
        }
    }
    Ok((out, false))
}

#[derive(Debug, Default)]
pub struct Applied {
    pub added: u64,
    pub membership_changed: bool,
    pub kinds: BTreeSet<String>,
    pub rejected: Vec<String>,
}

/// Add a batch received from a peer. Returns the membership as it stands
/// afterwards. Events from machines that are not members are dropped; if the
/// batch itself admits them, they are applied on a second pass.
pub fn apply(store: &Store, clock: &Clock, mut members: Members, events: Vec<Event>, state: Vec<EphEntry>) -> Result<(Members, Applied), StoreError> {
    let mut report = Applied::default();
    let mut pending = events;
    loop {
        let mut later = Vec::new();
        let mut membership_event = false;
        let mut stalled: BTreeSet<String> = BTreeSet::new();
        for ev in pending {
            if stalled.contains(&ev.origin) {
                continue;
            }
            if !members.accepts(&ev.origin, ev.seq) {
                later.push(ev);
                continue;
            }
            match store.insert_remote(&ev)? {
                Insert::Added => {
                    clock.observe(&ev.id);
                    report.added += 1;
                    if ev.kind.starts_with("machine.") || ev.kind.starts_with("fleet.") {
                        membership_event = true;
                    }
                    report.kinds.insert(ev.kind);
                }
                Insert::Duplicate => {}
                Insert::Gap => {
                    stalled.insert(ev.origin);
                }
                Insert::Rejected(why) => {
                    report.rejected.push(format!("{} seq {}: {why}", &ev.origin[..8], ev.seq));
                    stalled.insert(ev.origin);
                }
            }
        }
        if membership_event {
            members = Members::compute(store, &members.fleet_id)?;
            report.membership_changed = true;
        }
        if !membership_event || later.is_empty() {
            break;
        }
        pending = later;
    }
    for e in state {
        if members.is_active(&e.origin) && e.verify() && store.state_put(&e)? {
            clock.observe(&e.hlc);
        }
    }
    Ok((members, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wh_core::{Author, MachineKey};

    struct Node {
        key: MachineKey,
        clock: Clock,
        store: Store,
        path: std::path::PathBuf,
    }

    fn node(tag: &str) -> Node {
        let key = MachineKey::generate();
        let path = std::env::temp_dir().join(format!("wh-sync-{tag}-{}.db", hex::encode(wh_core::random_bytes::<8>())));
        let _ = std::fs::remove_file(&path);
        Node { clock: Clock::new(&key.machine_id()), store: Store::open(&path, None).unwrap(), key, path }
    }

    impl Drop for Node {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// One full exchange in both directions, as the daemon does over HTTP.
    fn sync(a: &Node, b: &Node, fleet: &str) {
        for (from, to) in [(a, b), (b, a)] {
            loop {
                let fm = Members::compute(&from.store, fleet).unwrap();
                let (evs, more) = events_for(&from.store, &fm, &to.store.vector().unwrap(), 3).unwrap();
                let st = from.store.state_newer_than(&to.store.state_vector().unwrap()).unwrap();
                let tm = Members::compute(&to.store, fleet).unwrap();
                let (_, rep) = apply(&to.store, &to.clock, tm, evs, st).unwrap();
                assert!(rep.rejected.is_empty(), "{:?}", rep.rejected);
                if !more {
                    break;
                }
            }
        }
    }

    #[test]
    fn three_machines_converge_and_strangers_are_refused() {
        let (a, b, c, stranger) = (node("a"), node("b"), node("c"), node("x"));
        let fleet = a.key.machine_id();
        a.store.append(&a.key, &a.clock, Author::human(), KIND_FLEET_CREATED, &FleetCreated { fleet_name: "t".into(), machine_name: "a".into(), addrs: vec![] }).unwrap();
        a.store.append(&a.key, &a.clock, Author::human(), KIND_MACHINE_JOINED, &MachineJoined { machine: b.key.machine_id(), name: "b".into(), addrs: vec![] }).unwrap();
        // b admits c: membership is transitive from the creator.
        sync(&a, &b, &fleet);
        b.store.append(&b.key, &b.clock, Author::human(), KIND_MACHINE_JOINED, &MachineJoined { machine: c.key.machine_id(), name: "c".into(), addrs: vec![] }).unwrap();
        for n in [&a, &b, &c] {
            for i in 0..7 {
                n.store.append(&n.key, &n.clock, Author::daemon(), "t.work", &i).unwrap();
            }
        }
        // c only ever talks to a; a learns of c through b.
        sync(&b, &c, &fleet);
        sync(&a, &b, &fleet);
        sync(&a, &c, &fleet);
        sync(&a, &b, &fleet);
        let d = a.store.digest().unwrap();
        assert_eq!(d.events, 2 + 1 + 21);
        assert_eq!(d, b.store.digest().unwrap());
        assert_eq!(d, c.store.digest().unwrap());

        // A machine nobody admitted cannot add to the log.
        let ev = stranger.store.append(&stranger.key, &stranger.clock, Author::daemon(), "t.evil", &0).unwrap();
        let m = Members::compute(&a.store, &fleet).unwrap();
        let (_, rep) = apply(&a.store, &a.clock, m, vec![ev], vec![]).unwrap();
        assert_eq!(rep.added, 0);
        assert_eq!(a.store.digest().unwrap(), d);
    }

    #[test]
    fn removed_machine_is_cut_off_at_final_seq() {
        let (a, b) = (node("a"), node("b"));
        let fleet = a.key.machine_id();
        a.store.append(&a.key, &a.clock, Author::human(), KIND_FLEET_CREATED, &FleetCreated { fleet_name: "t".into(), machine_name: "a".into(), addrs: vec![] }).unwrap();
        a.store.append(&a.key, &a.clock, Author::human(), KIND_MACHINE_JOINED, &MachineJoined { machine: b.key.machine_id(), name: "b".into(), addrs: vec![] }).unwrap();
        b.store.append(&b.key, &b.clock, Author::daemon(), "t.work", &1).unwrap();
        sync(&a, &b, &fleet);
        a.store.append(&a.key, &a.clock, Author::human(), KIND_MACHINE_REMOVED, &MachineRemoved { machine: b.key.machine_id(), final_seq: 1 }).unwrap();
        let late = b.store.append(&b.key, &b.clock, Author::daemon(), "t.work", &2).unwrap();
        let m = Members::compute(&a.store, &fleet).unwrap();
        assert!(!m.is_active(&b.key.machine_id()));
        let (_, rep) = apply(&a.store, &a.clock, m, vec![late], vec![]).unwrap();
        assert_eq!(rep.added, 0);
        assert_eq!(a.store.vector().unwrap()[&b.key.machine_id()], 1);
    }

    #[test]
    fn pair_proof_depends_on_code_and_ignores_formatting() {
        let p = pair_proof("K7QF-2M9X", "join", &["m", "n"]);
        assert!(proof_eq(&p, &pair_proof("k7qf2m9x", "join", &["m", "n"])));
        assert!(!proof_eq(&p, &pair_proof("K7QF-2M9Y", "join", &["m", "n"])));
        assert!(!proof_eq(&p, &pair_proof("K7QF-2M9X", "welcome", &["m", "n"])));
    }
}

/// A keyed hash of `data`, for fingerprints that mean nothing without the key.
pub fn keyed_hash(key: &[u8], data: &[u8]) -> String {
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key).expect("hmac takes any key length");
    mac.update(data);
    hex::encode(mac.finalize().into_bytes())
}
