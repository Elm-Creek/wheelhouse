//! The daemon's background jobs.

use crate::Daemon;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;
use wh_core::api::{Heartbeat, Session};
use wh_core::Author;

const DAY_MS: u64 = 24 * 3600 * 1000;

pub(crate) async fn heartbeat(d: Arc<Daemon>) {
    loop {
        if d.initialized() {
            let hb = Heartbeat {
                ts_ms: wh_core::now_ms(),
                name: d.name.clone(),
                os: std::env::consts::OS.to_string(),
                arch: std::env::consts::ARCH.to_string(),
                hardware: d.hardware.clone(),
                version: crate::VERSION.to_string(),
                addrs: d.addrs(),
                tags: d.tags(),
                session_adapter: d.sessions.name().to_string(),
                agents: d.agents.keys().cloned().collect(),
                providers: d.providers.lock().unwrap().clone(),
                apps: d.cfg.apps.clone(),
            };
            if let Err(e) = d.publish("hb", &hb) {
                tracing::warn!("heartbeat: {e}");
            }
        }
        tokio::time::sleep(d.cfg.timing.heartbeat).await;
    }
}

pub(crate) async fn metrics(d: Arc<Daemon>) {
    let mut sampler = match wh_adapters::metrics::Sampler::new() {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("metrics disabled: {e}");
            return;
        }
    };
    let window = d.cfg.timing.rollup.as_millis().max(1) as u64;
    let mut last_window = wh_core::now_ms() / window;
    let mut published_day = false;
    // Let the first CPU measurement cover a real interval.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    loop {
        let m = sampler.sample().await;
        let step = async {
            d.store.metrics_add(&m, DAY_MS)?;
            let w = m.ts_ms / window;
            let mut rolled = false;
            if w != last_window {
                d.store.metrics_rollup(last_window * window, (last_window + 1) * window, 30 * DAY_MS)?;
                last_window = w;
                rolled = true;
            }
            if d.initialized() {
                d.publish("metrics", &m)?;
                if rolled || !published_day {
                    d.publish("day", &d.store.metrics_rollups_since(m.ts_ms.saturating_sub(DAY_MS))?)?;
                    published_day = true;
                }
            }
            anyhow::Ok(())
        };
        if let Err(e) = step.await {
            tracing::warn!("metrics: {e}");
        }
        tokio::time::sleep(d.cfg.timing.metrics).await;
    }
}

/// What changed between two looks at the session list, as durable events.
fn diff(prev: &BTreeMap<String, Session>, now: &BTreeMap<String, Session>) -> Vec<(&'static str, serde_json::Value)> {
    let mut out = Vec::new();
    for (id, s) in now {
        match prev.get(id) {
            None => out.push((
                "session.started",
                serde_json::json!({"id": id, "agent": s.agent, "state": s.state, "cwd": s.cwd, "repo": s.repo, "branch": s.branch}),
            )),
            Some(p) if p.state != s.state || p.waiting_on != s.waiting_on => {
                out.push(("session.state", serde_json::json!({"id": id, "state": s.state, "waiting_on": s.waiting_on})))
            }
            Some(_) => {}
        }
    }
    for id in prev.keys().filter(|id| !now.contains_key(*id)) {
        out.push(("session.ended", serde_json::json!({"id": id})));
    }
    out
}

pub(crate) async fn sessions(d: Arc<Daemon>) {
    // Sessions known before a restart, so a restart does not re-announce them.
    let mut prev: BTreeMap<String, Session> =
        d.store.meta_get("sessions").ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let mut last_publish: Option<Instant> = None;
    let mut last_list: Vec<Session> = Vec::new();
    loop {
        tokio::time::sleep(d.cfg.timing.sessions).await;
        if !d.initialized() {
            continue;
        }
        let mut list = match d.sessions.list().await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("listing sessions: {e}");
                continue;
            }
        };
        let now_ms = wh_core::now_ms();
        for s in &mut list {
            s.started_ms = prev.get(&s.id).map(|p| p.started_ms).filter(|t| *t > 0).unwrap_or(now_ms);
            if s.last_activity_ms == 0 {
                s.last_activity_ms = prev.get(&s.id).map(|p| p.last_activity_ms).filter(|t| *t > 0).unwrap_or(s.started_ms);
            }
        }
        {
            let usage = d.usage.lock().unwrap();
            for s in &mut list {
                if let Some((t, model)) = usage.live.get(&s.id) {
                    (s.tokens, s.model) = (*t, model.clone());
                }
            }
        }
        *d.sessions_now.lock().unwrap() = list.clone();
        let now: BTreeMap<String, Session> = list.iter().map(|s| (s.id.clone(), s.clone())).collect();
        let step = async {
            let changes = diff(&prev, &now);
            for (kind, payload) in &changes {
                d.append(Author::daemon(), kind, payload)?;
            }
            // A session that stops for the human says so in its room, where the human can answer it.
            for s in now.values().filter(|s| s.state == "waiting" && prev.get(&s.id).is_none_or(|p| p.state != "waiting" || p.waiting_on != s.waiting_on)) {
                let what = match s.waiting_on.as_str() {
                    "permission" => "permission",
                    "question" => "an answer",
                    "auth" => "a login",
                    _ => "input",
                };
                let detail = if s.msg.is_empty() { String::new() } else { format!(": {}", s.msg) };
                let body = format!("Waiting on you for {what}{detail}. A reply here is typed into its terminal.");
                let room = format!("dm:{}/{}", d.id, s.id.split('#').next().unwrap_or(&s.id));
                if let Err(e) = d.chat_post(&crate::tasks::Caller::human().as_daemon(), crate::chat::Post { room: Some(room), to: vec!["human".into()], body }) {
                    tracing::warn!("announcing a waiting session: {e}");
                }
            }
            let stale = last_publish.map_or(true, |t| t.elapsed() > d.cfg.timing.heartbeat * 2);
            if list != last_list || stale {
                d.publish("sessions", &list)?;
                last_publish = Some(Instant::now());
            }
            if !changes.is_empty() {
                d.store.meta_set("sessions", &serde_json::to_string(&now)?)?;
            }
            anyhow::Ok(())
        };
        if let Err(e) = step.await {
            tracing::warn!("sessions: {e}");
        }
        last_list = list;
        prev = now;
    }
}

pub(crate) async fn sync(d: Arc<Daemon>) {
    loop {
        tokio::select! {
            _ = d.wake.notified() => {}
            _ = tokio::time::sleep(d.cfg.timing.sync) => {}
        }
        let Some(members) = d.members() else { continue };
        let peers: Vec<String> = members.active().map(|(id, _)| id.clone()).filter(|id| *id != d.id && !d.is_blocked(id)).collect();
        futures::future::join_all(peers.iter().map(|p| {
            let d = d.clone();
            async move {
                if let Err(e) = crate::peer::sync_with(&d, p).await {
                    tracing::debug!(peer = %&p[..8], "sync: {e}");
                }
            }
        }))
        .await;
        // Local changes arrive in bursts; one round carries them all.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Which outside trackers this machine holds credentials for. Checked
/// rarely: it runs `gh` and reads the keystore.
pub(crate) async fn providers(d: Arc<Daemon>) {
    loop {
        let links = wh_adapters::links::Links { keystore: d.keystore.as_ref(), http: d.http.clone() };
        let found = links.available().await;
        *d.providers.lock().unwrap() = found;
        tokio::time::sleep(std::time::Duration::from_secs(300)).await;
    }
}

fn pid_alive(session: &str) -> bool {
    let Some(pid) = session.strip_prefix("pid:") else { return false };
    std::process::Command::new("/bin/kill").args(["-0", pid]).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// Renew the leases of claims held on this machine, give back claims whose
/// session is gone, and declare other machines' claims lapsed when their
/// leases run out.
pub(crate) async fn leases(d: Arc<Daemon>) {
    // Claim -> consecutive checks in which its session was not found.
    let mut gone: std::collections::HashMap<String, u32> = Default::default();
    loop {
        tokio::time::sleep(d.cfg.timing.lease_check).await;
        if !d.initialized() {
            continue;
        }
        let mut step = || -> anyhow::Result<()> {
            let board = d.board()?;
            let sessions = d.sessions_now.lock().unwrap().clone();
            let now = wh_core::now_ms();
            let lease = d.cfg.timing.lease.as_millis() as u64;
            let state = d.store.state_all()?;
            let mut mine: BTreeMap<String, String> = BTreeMap::new();
            for task in board.tasks.values() {
                let Some(o) = task.owner.as_ref().filter(|o| o.kind == "session") else { continue };
                if o.machine == d.id {
                    let alive = sessions.iter().any(|s| wh_tasks::same_session(&s.id, &o.session)) || pid_alive(&o.session);
                    // A session just handed over may not have appeared yet.
                    let young = now.saturating_sub(o.since_ms) < lease / 4;
                    let misses = if alive || young { 0 } else { gone.get(&o.claim).copied().unwrap_or(0) + 1 };
                    if misses >= 2 {
                        gone.remove(&o.claim);
                        d.append(Author::daemon(), wh_tasks::RELEASED, &serde_json::json!({"task": task.id, "reason": "its session ended"}))?;
                    } else {
                        gone.insert(o.claim.clone(), misses);
                        mine.insert(task.id.clone(), o.claim.clone());
                    }
                } else {
                    let renewed = state.iter().any(|(e, received)| {
                        e.origin == o.machine
                            && e.key == "leases"
                            && now.saturating_sub(*received) < lease
                            && e.value_as::<BTreeMap<String, String>>().is_ok_and(|m| m.get(&task.id) == Some(&o.claim))
                    });
                    if !renewed && now.saturating_sub(o.since_ms) > lease && d.hears_the_fleet(&o.machine, &state) {
                        tracing::info!(task = %task.id, "claim lapsed: its machine stopped renewing the lease");
                        d.append(Author::daemon(), wh_tasks::LAPSED, &wh_tasks::Lapsed { task: task.id.clone(), claim: o.claim.clone() })?;
                    }
                }
            }
            d.publish("leases", &mine)?;
            Ok(())
        };
        if let Err(e) = step() {
            tracing::warn!("leases: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_reports_start_change_and_end() {
        let s = |id: &str, state: &str| Session { id: id.into(), agent: "codex".into(), state: state.into(), ..Default::default() };
        let prev: BTreeMap<_, _> = [("a".to_string(), s("a", "working")), ("b".to_string(), s("b", "idle"))].into();
        let now: BTreeMap<_, _> = [("a".to_string(), s("a", "waiting")), ("c".to_string(), s("c", "working"))].into();
        let kinds: Vec<_> = diff(&prev, &now).into_iter().map(|(k, _)| k).collect();
        assert_eq!(kinds, vec!["session.state", "session.started", "session.ended"]);
        assert!(diff(&now, &now).is_empty());
    }
}
