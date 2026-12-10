//! Three real daemons on one machine: pairing, sync, a network partition, and
//! how quickly a session shows up across the fleet.

use std::sync::Arc;
use std::time::{Duration, Instant};
use wh_adapters::network::Fixed;
use wh_adapters::sessions::FakeSessions;
use wh_core::api::Session;
use wh_core::Author;
use wh_daemon::tasks::{Caller, Filter, NewTask};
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
        lease: Duration::from_millis(2000),
        lease_check: Duration::from_millis(300),
        note_wait: Duration::from_secs(5),
    };
    cfg.repos_dir = home.join("repos");
    cfg.agents = Some(vec!["claude-code".into()]);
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

    *robin.sessions.list.lock().unwrap() = vec![session("working")];
    let appear = until("the session to appear on batman and alfred", Duration::from_secs(5), || seen(&batman, "working") && seen(&alfred, "working")).await;

    *robin.sessions.list.lock().unwrap() = vec![session("waiting")];
    let change = until("the state change to follow", Duration::from_secs(5), || seen(&batman, "waiting") && seen(&alfred, "waiting")).await;

    let card = |n: &Node| n.d().fleet_view().unwrap().machines.into_iter().find(|m| m.name == "robin").unwrap();
    assert_eq!(card(&batman).session_counts.get("waiting"), Some(&1));
    until("robin's metrics to reach batman", Duration::from_secs(10), || card(&batman).metrics.is_some_and(|m| m.mem_total > 0)).await;

    *robin.sessions.list.lock().unwrap() = vec![];
    until("the session to leave", Duration::from_secs(5), || !seen(&batman, "waiting")).await;
    let kinds = |n: &Node| n.d().store.events_by_kind("session.").unwrap().into_iter().map(|e| e.kind).collect::<Vec<_>>();
    until("session events to replicate", Duration::from_secs(5), || kinds(&alfred).len() == 3).await;
    assert_eq!(kinds(&alfred), vec!["session.started", "session.state", "session.ended"]);
    eprintln!("session appeared in {appear:?}; state change followed in {change:?}");
    stop(vec![batman, alfred, robin]).await;
}

fn new_task(title: &str) -> NewTask {
    NewTask { title: title.into(), ..Default::default() }
}

fn agent_on(n: &Node, id: &str, cwd: &str) -> Caller {
    n.sessions.list.lock().unwrap().push(Session { id: id.into(), agent: "claude-code".into(), state: "working".into(), cwd: cwd.into(), ..Default::default() });
    Caller::session(id, "claude-code")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn racing_claims_leave_exactly_one_owner() {
    let (batman, alfred, robin) = fleet().await;
    let all = [&batman, &alfred, &robin];
    let a = agent_on(&alfred, "block:a#1", "/tmp");
    let r = agent_on(&robin, "block:r#1", "/tmp");

    for round in 0..5 {
        let task = batman.d().task_create(&Caller::human(), new_task(&format!("race {round}"))).await.unwrap();
        until("the task to reach both claimants", Duration::from_secs(5), || alfred.d().task(&task.id).is_ok() && robin.d().task(&task.id).is_ok()).await;
        // Both claim at once, before either can have seen the other's claim.
        let (ra, rr) = tokio::join!(alfred.d().task_claim(&a, &task.id), robin.d().task_claim(&r, &task.id));
        until("the fleet to agree", Duration::from_secs(5), || converged(&all)).await;

        let owners: Vec<_> = all.iter().map(|n| n.d().task(&task.id).unwrap().owner.expect("someone owns it")).collect();
        assert!(owners.iter().all(|o| *o == owners[0]), "every machine must name the same owner");
        let seen = batman.d().task(&task.id).unwrap();
        assert_eq!(seen.status, "claimed");
        assert_eq!(seen.lost_claims.len(), 1, "the other claim is recorded as lost");
        // At most one claimant was told it won, and never the loser.
        let winner_is_alfred = owners[0].machine == alfred.d().id;
        assert!(!(ra.is_ok() && rr.is_ok()), "both sessions were told they hold the task");
        assert!(if winner_is_alfred { rr.is_err() } else { ra.is_err() }, "the loser was told it won");
        // The loser cannot act on it.
        let (loser, loser_caller) = if winner_is_alfred { (&robin, &r) } else { (&alfred, &a) };
        assert!(loser.d().task_complete(loser_caller, &task.id, "mine", false).await.is_err());
        assert!(loser.d().task_claim(loser_caller, &task.id).await.is_err());
    }
    stop(vec![batman, alfred, robin]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claim_returns_to_ready_when_its_session_ends_or_its_machine_goes_dark() {
    let (batman, alfred, robin) = fleet().await;
    let a = agent_on(&alfred, "block:a#1", "/tmp");
    let t1 = batman.d().task_create(&Caller::human(), new_task("session ends")).await.unwrap();
    let t2 = batman.d().task_create(&Caller::human(), new_task("machine goes dark")).await.unwrap();
    until("tasks to reach alfred", Duration::from_secs(5), || alfred.d().task(&t2.id).is_ok()).await;
    alfred.d().task_claim(&a, &t1.id).await.unwrap();

    // The session exits: its own daemon gives the task back.
    alfred.sessions.list.lock().unwrap().clear();
    until("the task to return to ready", Duration::from_secs(8), || batman.d().task(&t1.id).unwrap().status == "ready").await;

    // A second session claims, then the whole machine is cut off.
    let a2 = agent_on(&alfred, "block:a#2", "/tmp");
    alfred.d().task_claim(&a2, &t2.id).await.unwrap();
    until("batman to see the claim", Duration::from_secs(5), || batman.d().task(&t2.id).unwrap().status == "claimed").await;
    for other in [&batman, &robin] {
        alfred.d().set_blocked(&other.d().id, true);
        other.d().set_blocked(&alfred.d().id, true);
    }
    until("the lease to lapse on the rest of the fleet", Duration::from_secs(10), || batman.d().task(&t2.id).unwrap().status == "ready" && robin.d().task(&t2.id).unwrap().status == "ready").await;
    // Cut off, alfred hears nobody, so it must not declare anyone else's claims lapsed, and it keeps its own.
    assert_eq!(alfred.d().task(&t2.id).unwrap().status, "claimed");
    let r = agent_on(&robin, "block:r#1", "/tmp");
    robin.d().task_claim(&r, &t2.id).await.unwrap();

    // Back in contact, alfred learns it lost the task.
    for other in [&batman, &robin] {
        alfred.d().set_blocked(&other.d().id, false);
        other.d().set_blocked(&alfred.d().id, false);
    }
    until("alfred to see robin as owner", Duration::from_secs(10), || alfred.d().task(&t2.id).unwrap().owner.is_some_and(|o| o.machine == robin.d().id)).await;
    assert!(alfred.d().task_complete(&a2, &t2.id, "too late", false).await.is_err());
    stop(vec![batman, alfred, robin]).await;
}

fn sh(dir: &std::path::Path, cmd: &str) -> String {
    let out = std::process::Command::new("sh").arg("-c").arg(cmd).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{cmd}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn send_to_moves_uncommitted_work_and_the_task() {
    let (batman, alfred, robin) = fleet().await;
    // A repository on batman only, with committed, modified, new and ignored files.
    let repo = batman.home.join("repos/demo");
    std::fs::create_dir_all(&repo).unwrap();
    sh(&repo, "git init -q -b main && git config user.email t@example.com && git config user.name T && printf 'one\n' > kept.txt && printf '.env\n' > .gitignore && git add -A && git commit -q -m first");
    sh(&repo, "printf 'one\ntwo\n' > kept.txt && mkdir -p src && printf 'fn new() {}\n' > src/new.rs && printf 'SECRET=hunter2\n' > .env");
    let before = sh(&repo, "git status --porcelain");

    let agent = agent_on(&batman, "block:src#7", &repo.to_string_lossy());
    let task = batman.d().task_create(&Caller::human(), new_task("finish the demo")).await.unwrap();
    batman.d().task_claim(&agent, &task.id).await.unwrap();
    until("robin to know batman's session", Duration::from_secs(5), || robin.d().fleet_view().unwrap().sessions.iter().any(|s| s.session.id == "block:src#7" && s.task_id == task.id)).await;

    // The human presses "Send to robin" on alfred, which has neither the session nor the target.
    let id = alfred.d().send(wh_daemon::SendRequest { task: Some(task.id.clone()), to: "robin".into(), ..Default::default() }).await.unwrap();
    // The agent is asked for a note, and writes one.
    until("the agent to be asked for a note", Duration::from_secs(5), || batman.sessions.sent.lock().unwrap().iter().any(|(s, text)| s == "block:src#7" && text.contains("handoff note"))).await;
    batman.d().handoff_note("block:src#7", "kept.txt has line two; src/new.rs is a stub").unwrap();

    until("the handoff to finish", Duration::from_secs(20), || alfred.d().handoff(&id).is_ok_and(|h| h.state != "running")).await;
    let h = alfred.d().handoff(&id).unwrap();
    assert_eq!(h.state, "done", "handoff failed: {}", h.error);

    // Same files on robin, uncommitted as they were; the ignored secret stayed behind.
    let wt = std::path::PathBuf::from(&h.worktree);
    assert!(wt.starts_with(robin.home.join("repos")));
    assert_eq!(std::fs::read_to_string(wt.join("kept.txt")).unwrap(), "one\ntwo\n");
    assert_eq!(std::fs::read_to_string(wt.join("src/new.rs")).unwrap(), "fn new() {}\n");
    assert!(!wt.join(".env").exists(), "ignored files must not travel");
    assert_eq!(sh(&wt, "git status --porcelain"), before, "the same changes are uncommitted on the target");
    assert_eq!(sh(&wt, "git rev-parse HEAD"), sh(&repo, "git rev-parse HEAD"));
    assert!(std::fs::read_to_string(wt.join(".wheelhouse/handoff/note.md")).unwrap().contains("kept.txt has line two"));
    assert!(std::fs::read_to_string(wt.join(".wheelhouse/handoff/task.md")).unwrap().contains("finish the demo"));
    // The source repository is untouched.
    assert_eq!(sh(&repo, "git status --porcelain"), before);
    assert_eq!(sh(&repo, "git for-each-ref refs/wheelhouse"), "");

    // A session was started on robin in the worktree, and the old one was closed.
    let started = robin.sessions.started.lock().unwrap().clone();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].0, wt);
    assert!(started[0].1[1].contains("note.md"));
    assert_eq!(*batman.sessions.stopped.lock().unwrap(), vec!["block:src#7".to_string()]);

    // The task moved with it, and stays claimed while the new session lives.
    until("every machine to see robin as owner", Duration::from_secs(5), || {
        [&batman, &alfred, &robin].iter().all(|n| n.d().task(&task.id).unwrap().owner.is_some_and(|o| o.machine == robin.d().id && o.session == h.new_session))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(batman.d().task(&task.id).unwrap().status, "claimed", "the new session's lease must hold");
    assert!(robin.d().fleet_view().unwrap().sessions.iter().any(|s| s.task_id == task.id && s.machine_name == "robin"));

    // A second send, back to a machine that already has the history, also works.
    let new_session = robin.sessions.list.lock().unwrap()[0].id.clone();
    sh(&wt, "printf 'three\n' >> kept.txt");
    let id2 = robin.d().send(wh_daemon::SendRequest { session: Some(new_session), to: "batman".into(), note: Some("added line three".into()), ..Default::default() }).await.unwrap();
    until("the return handoff to finish", Duration::from_secs(20), || robin.d().handoff(&id2).is_ok_and(|h| h.state != "running")).await;
    let back = robin.d().handoff(&id2).unwrap();
    assert_eq!(back.state, "done", "return handoff failed: {}", back.error);
    assert_eq!(std::fs::read_to_string(std::path::Path::new(&back.worktree).join("kept.txt")).unwrap(), "one\ntwo\nthree\n");
    stop(vec![batman, alfred, robin]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn send_is_refused_with_a_reason_and_failure_leaves_the_task_alone() {
    let (batman, alfred, robin) = fleet().await;
    let dir = batman.home.join("not-a-repo");
    std::fs::create_dir_all(&dir).unwrap();
    let agent = agent_on(&batman, "block:src#7", &dir.to_string_lossy());
    let mut req = new_task("needs a gpu");
    req.fields.tags = Some(vec!["local-llm".into()]);
    let gpu = batman.d().task_create(&Caller::human(), req).await.unwrap();
    // Refused up front: batman's session cannot even claim it, and robin lacks the tag.
    assert!(batman.d().task_claim(&agent, &gpu.id).await.unwrap_err().to_string().contains("local-llm"));
    assert!(batman.d().tasks(&agent, &Filter { available: true, ..Default::default() }).unwrap().is_empty());

    let plain = batman.d().task_create(&Caller::human(), new_task("plain")).await.unwrap();
    batman.d().task_claim(&agent, &plain.id).await.unwrap();
    until("robin's heartbeat to reach batman", Duration::from_secs(5), || batman.d().fleet_view().unwrap().machines.iter().all(|m| !m.agents.is_empty())).await;
    let err = batman.d().send(wh_daemon::SendRequest { task: Some(plain.id.clone()), to: "batman".into(), ..Default::default() }).await.unwrap_err();
    assert!(err.to_string().contains("already on batman"), "{err}");
    let err = batman.d().send(wh_daemon::SendRequest { task: Some(plain.id.clone()), to: "nobody".into(), ..Default::default() }).await.unwrap_err();
    assert!(err.to_string().contains("no machine named"), "{err}");

    // Accepted, but fails in flight (the session is not in a repository): the task stays put and an alert is raised.
    let id = batman.d().send(wh_daemon::SendRequest { task: Some(plain.id.clone()), to: "robin".into(), note: Some("n".into()), ..Default::default() }).await.unwrap();
    until("the handoff to fail", Duration::from_secs(10), || batman.d().handoff(&id).is_ok_and(|h| h.state == "failed")).await;
    assert!(batman.d().handoff(&id).unwrap().error.contains("not inside a git repository"));
    let t = batman.d().task(&plain.id).unwrap();
    assert_eq!(t.owner.unwrap().machine, batman.d().id);
    assert!(batman.sessions.stopped.lock().unwrap().is_empty(), "the source session must keep running");
    assert_eq!(batman.d().store.events_by_kind("alert.raised").unwrap().len(), 1);
    assert!(robin.sessions.started.lock().unwrap().is_empty());
    stop(vec![batman, alfred, robin]).await;
}
