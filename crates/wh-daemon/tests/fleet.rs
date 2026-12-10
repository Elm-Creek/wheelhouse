//! Three real daemons on one machine: pairing, sync, a network partition, and
//! how quickly a session shows up across the fleet.

use std::sync::Arc;
use std::time::{Duration, Instant};
use wh_adapters::network::Fixed;
use wh_adapters::sessions::FakeSessions;
use wh_core::api::Session;
use wh_core::Author;
use wh_daemon::{Config, Handle, Overrides, Timing};

struct Node {
    handle: Handle,
    sessions: Arc<FakeSessions>,
    home: std::path::PathBuf,
}

impl Node {
    fn d(&self) -> &wh_daemon::Daemon {
        &self.handle.daemon
    }
    fn addr(&self) -> String {
        self.d().listen.to_string()
    }
}

async fn node(name: &str) -> Node {
    // Short path: Unix socket paths are limited to about 100 bytes.
    let home = std::path::PathBuf::from(format!("/tmp/wh-{}-{}", name, hex::encode(wh_core::random_bytes::<4>())));
    let mut cfg = Config::defaults(&home);
    cfg.name = Some(name.to_string());
    cfg.listen = Some("127.0.0.1:0".parse().unwrap());
    cfg.keystore = "file".into();
    cfg.timing = Timing {
        heartbeat: Duration::from_millis(300),
        sync: Duration::from_millis(300),
        metrics: Duration::from_millis(500),
        sessions: Duration::from_millis(200),
        rollup: Duration::from_secs(300),
        late_after: Duration::from_millis(1200),
        offline_after: Duration::from_millis(2500),
    };
    let sessions = Arc::new(FakeSessions::default());
    let over = Overrides { sessions: Some(sessions.clone()), network: Some(Arc::new(Fixed("127.0.0.1".parse().unwrap()))) };
    Node { handle: wh_daemon::start(cfg, over).await.unwrap(), sessions, home }
}

async fn stop(nodes: Vec<Node>) {
    for n in nodes {
        n.handle.shutdown().await;
        let _ = std::fs::remove_dir_all(&n.home);
    }
}

/// Wait until `check` holds, or fail after `limit`. Returns how long it took.
async fn until(what: &str, limit: Duration, mut check: impl FnMut() -> bool) -> Duration {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < limit, "timed out after {limit:?} waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    start.elapsed()
}

fn converged(nodes: &[&Node]) -> bool {
    let first = nodes[0].d().store.digest().unwrap();
    nodes.iter().all(|n| n.d().store.digest().unwrap() == first)
}

/// batman creates the fleet; alfred joins through batman, robin through alfred.
async fn fleet() -> (Node, Node, Node) {
    let (batman, alfred, robin) = (node("batman").await, node("alfred").await, node("robin").await);
    batman.d().init_fleet("test").unwrap();
    let code = batman.d().pair_code().unwrap().code;
    alfred.d().join(&batman.addr(), &code).await.unwrap();
    until("alfred to learn it is a member", Duration::from_secs(5), || alfred.d().members().is_some_and(|m| m.is_active(&alfred.d().id))).await;
    let code = alfred.d().pair_code().unwrap().code;
    robin.d().join(&alfred.addr(), &code).await.unwrap();
    until("all three to see three members", Duration::from_secs(10), || {
        [&batman, &alfred, &robin].iter().all(|n| n.d().members().is_some_and(|m| m.active().count() == 3))
    })
    .await;
    (batman, alfred, robin)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pairing_rejects_wrong_and_reused_codes() {
    let (a, b, c) = (node("a").await, node("b").await, node("c").await);
    a.d().init_fleet("test").unwrap();
    let code = a.d().pair_code().unwrap().code;
    assert!(b.d().join(&a.addr(), "AAAA-AAAA").await.is_err(), "a wrong code must not admit a machine");
    assert!(!b.d().initialized());
    b.d().join(&a.addr(), &code).await.unwrap();
    assert!(c.d().join(&a.addr(), &code).await.is_err(), "a code admits one machine only");
    assert_eq!(a.d().members().unwrap().active().count(), 2);
    stop(vec![a, b, c]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn partitioned_machine_catches_up_without_help() {
    let (batman, alfred, robin) = fleet().await;
    let all = [&batman, &alfred, &robin];
    until("initial convergence", Duration::from_secs(10), || converged(&all)).await;

    // Unplug alfred: it and the other two refuse each other in both directions.
    for other in [&batman, &robin] {
        alfred.d().set_blocked(&other.d().id, true);
        other.d().set_blocked(&alfred.d().id, true);
    }
    for i in 0..300 {
        for n in all {
            n.d().append(Author::daemon(), "test.work", &serde_json::json!({"n": i, "by": n.d().name})).unwrap();
        }
    }
    until("batman and robin to agree while alfred is away", Duration::from_secs(10), || converged(&[&batman, &robin])).await;
    assert!(!converged(&all), "alfred must have diverged while cut off");
    let ids = (batman.d().id.clone(), alfred.d().id.clone());
    assert!(alfred.d().store.vector().unwrap().get(&ids.0).copied().unwrap_or(0) < batman.d().store.vector().unwrap()[&ids.0]);
    until("alfred to show offline on batman", Duration::from_secs(10), || {
        batman.d().fleet_view().unwrap().machines.iter().any(|m| m.id == ids.1 && m.status == "offline")
    })
    .await;

    // Plug it back in and touch nothing else.
    for other in [&batman, &robin] {
        alfred.d().set_blocked(&other.d().id, false);
        other.d().set_blocked(&alfred.d().id, false);
    }
    let took = until("all three logs to be identical", Duration::from_secs(20), || converged(&all)).await;
    let digest = batman.d().store.digest().unwrap();
    assert!(digest.events >= 900);
    for n in all {
        assert_eq!(n.d().store.verify_all().unwrap(), Ok(digest.events), "{} holds a log that fails verification", n.d().name);
    }
    // "degraded" is allowed: the machine running the test may itself be short of disk.
    until("alfred to be seen again on batman", Duration::from_secs(10), || {
        batman.d().fleet_view().unwrap().machines.iter().any(|m| m.id == ids.1 && m.status != "offline" && m.last_seen_ago_ms.is_some_and(|a| a < 1200))
    })
    .await;
    eprintln!("reconnect to identical logs: {took:?}, {} events", digest.events);
    stop(vec![batman, alfred, robin]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_reaches_every_dashboard_within_five_seconds() {
    let (batman, alfred, robin) = fleet().await;
    let session = |state: &str| Session { id: "block:1#42".into(), agent: "claude-code".into(), state: state.into(), repo: "wheelhouse".into(), ..Default::default() };
    let seen = |n: &Node, state: &str| n.d().fleet_view().unwrap().sessions.iter().any(|s| s.session.id == "block:1#42" && s.machine_name == "robin" && s.session.state == state);

    *robin.sessions.0.lock().unwrap() = vec![session("working")];
    let appear = until("the session to appear on batman and alfred", Duration::from_secs(5), || seen(&batman, "working") && seen(&alfred, "working")).await;

    *robin.sessions.0.lock().unwrap() = vec![session("waiting")];
    let change = until("the state change to follow", Duration::from_secs(5), || seen(&batman, "waiting") && seen(&alfred, "waiting")).await;

    let card = |n: &Node| n.d().fleet_view().unwrap().machines.into_iter().find(|m| m.name == "robin").unwrap();
    assert_eq!(card(&batman).session_counts.get("waiting"), Some(&1));
    until("robin's metrics to reach batman", Duration::from_secs(10), || card(&batman).metrics.is_some_and(|m| m.mem_total > 0)).await;

    *robin.sessions.0.lock().unwrap() = vec![];
    until("the session to leave", Duration::from_secs(5), || !seen(&batman, "waiting")).await;
    let kinds = |n: &Node| n.d().store.events_by_kind("session.").unwrap().into_iter().map(|e| e.kind).collect::<Vec<_>>();
    until("session events to replicate", Duration::from_secs(5), || kinds(&alfred).len() == 3).await;
    assert_eq!(kinds(&alfred), vec!["session.started", "session.state", "session.ended"]);
    eprintln!("session appeared in {appear:?}; state change followed in {change:?}");
    stop(vec![batman, alfred, robin]).await;
}
