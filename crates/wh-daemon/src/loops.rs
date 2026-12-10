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
        let now: BTreeMap<String, Session> = list.iter().map(|s| (s.id.clone(), s.clone())).collect();
        let step = async {
            let changes = diff(&prev, &now);
            for (kind, payload) in &changes {
                d.append(Author::daemon(), kind, payload)?;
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
