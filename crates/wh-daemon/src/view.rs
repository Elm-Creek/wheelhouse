//! Current state as clients see it, computed from the log and the
//! latest-state table.

use crate::Daemon;
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};
use wh_core::api::{FleetView, Heartbeat, MachineView, Metrics, Rollup, Session, SessionView, Status};

fn state_rank(s: &str) -> u8 {
    match s {
        "waiting" => 0,
        "failed" => 1,
        "working" => 2,
        "idle" => 3,
        _ => 4,
    }
}

pub(crate) fn status(d: &Daemon) -> Result<Status> {
    let members = d.members();
    Ok(Status {
        initialized: members.is_some(),
        machine_id: d.id.clone(),
        name: d.name.clone(),
        version: crate::VERSION.into(),
        fleet_id: members.as_ref().map(|m| m.fleet_id.clone()).unwrap_or_default(),
        fleet_name: members.as_ref().map(|m| m.fleet_name.clone()).unwrap_or_default(),
        listen: d.listen.to_string(),
        members: members.as_ref().map(|m| m.active().count() as u32).unwrap_or(0),
        events: d.store.count()?,
        keystore: d.keystore_name.into(),
        apps: d.cfg.apps.clone(),
    })
}

pub(crate) fn fleet(d: &Daemon) -> Result<FleetView> {
    let now = wh_core::now_ms();
    let Some(members) = d.members() else {
        return Ok(FleetView { self_id: d.id.clone(), now_ms: now, ..Default::default() });
    };
    let mut state: HashMap<(String, String), (wh_core::EphEntry, u64)> = HashMap::new();
    for (e, received) in d.store.state_all()? {
        state.insert((e.origin.clone(), e.key.clone()), (e, received));
    }
    let vector = d.store.vector()?;
    let board = d.board()?;
    let t = &d.cfg.timing;
    let pictures = d.pictures()?;
    let mut machines = Vec::new();
    let mut sessions = Vec::new();
    for id in members.by_arrival() {
        let m = &members.all[id];
        if m.final_seq.is_some() {
            continue;
        }
        let get = |key: &str| state.get(&(id.clone(), key.to_string()));
        let is_self = *id == d.id;
        let hb: Option<Heartbeat> = get("hb").and_then(|(e, _)| e.value_as().ok());
        let ago = if is_self { Some(0) } else { get("hb").map(|(_, r)| now.saturating_sub(*r)) };
        let metrics: Option<Metrics> = get("metrics").and_then(|(e, _)| e.value_as().ok());
        let (mut status, mut reason) = match ago {
            None => ("offline", "never heard from".to_string()),
            Some(a) if a > t.offline_after.as_millis() as u64 => ("offline", String::new()),
            Some(a) if a > t.late_after.as_millis() as u64 => ("degraded", format!("no heartbeat for {}s", a / 1000)),
            Some(_) => ("online", String::new()),
        };
        if status == "online" {
            if let Some(mx) = &metrics {
                if mx.thermal == "throttled" {
                    (status, reason) = ("degraded", "throttling for heat".into());
                } else if mx.disk_total > 0 && mx.disk_used * 100 / mx.disk_total >= 95 {
                    (status, reason) = ("degraded", format!("disk {}% full", mx.disk_used * 100 / mx.disk_total));
                }
            }
        }
        let name = hb.as_ref().map(|h| h.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| m.name.clone());
        let mut counts: BTreeMap<String, u32> = BTreeMap::new();
        // An offline machine's last report says nothing about now.
        if status != "offline" {
            let list: Vec<Session> = get("sessions").and_then(|(e, _)| e.value_as().ok()).unwrap_or_default();
            for s in list {
                *counts.entry(s.state.clone()).or_default() += 1;
                let task = board.tasks.values().find(|t| t.owner.as_ref().is_some_and(|o| o.kind == "session" && o.machine == *id && wh_tasks::same_session(&s.id, &o.session)));
                sessions.push(SessionView {
                    task_id: task.map(|t| t.id.clone()).unwrap_or_default(),
                    task_title: task.map(|t| t.title.clone()).unwrap_or_default(),
                    session: s,
                    machine_id: id.clone(),
                    machine_name: name.clone(),
                });
            }
        }
        let hb = hb.unwrap_or_default();
        machines.push(MachineView {
            picture: pictures.get(id).map(|(rev, _)| rev.clone()).unwrap_or_default(),
            id: id.clone(),
            name,
            is_self,
            status: status.into(),
            status_reason: reason,
            last_seen_ago_ms: ago,
            os: hb.os,
            arch: hb.arch,
            hardware: hb.hardware,
            version: hb.version,
            addrs: if hb.addrs.is_empty() { m.addrs.clone() } else { hb.addrs },
            tags: hb.tags,
            agents: hb.agents,
            providers: hb.providers,
            session_adapter: hb.session_adapter,
            metrics: if status == "offline" { None } else { metrics },
            day: get("day").and_then(|(e, _)| e.value_as::<Vec<Rollup>>().ok()).unwrap_or_default(),
            session_counts: counts,
            events: vector.get(id).copied().unwrap_or(0),
        });
    }
    sessions.sort_by(|a, b| {
        (state_rank(&a.session.state), std::cmp::Reverse(a.session.last_activity_ms))
            .cmp(&(state_rank(&b.session.state), std::cmp::Reverse(b.session.last_activity_ms)))
    });
    let removed = !members.is_active(&d.id) || d.store.meta_get("removed")?.is_some();
    Ok(FleetView { fleet_id: members.fleet_id, fleet_name: members.fleet_name, self_id: d.id.clone(), now_ms: now, machines, sessions, removed })
}
