//! The API for this machine's own clients, on a Unix socket that only the
//! owning user can open.

use crate::{ApiErr, Daemon};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use wh_core::api::{FleetView, LogDigest, PairCode, Status};
use wh_core::Author;

type Res<T> = Result<Json<T>, ApiErr>;

pub(crate) fn router(d: Arc<Daemon>) -> Router {
    Router::new()
        .route("/v1/status", get(status))
        .route("/v1/setup", get(setup))
        .route("/v1/fleet", get(fleet))
        .route("/v1/init", post(init))
        .route("/v1/pair/code", post(pair_code))
        .route("/v1/join", post(join))
        .route("/v1/discover", get(discover))
        .route("/v1/network", get(network))
        .route("/v1/settings", get(settings).post(settings_set))
        .route("/v1/reset", post(reset))
        .route("/v1/search", get(search))
        .route("/v1/update", post(fleet_update))
        .route("/v1/backups", get(backups).post(backup))
        .route("/v1/backups/restore", post(restore))
        .route("/v1/sessions/start", post(session_start))
        .route("/v1/sessions/screen", get(session_screen))
        .route("/v1/sessions/stop", post(session_stop))
        .route("/v1/events", get(events))
        .route("/v1/log/digest", get(digest))
        .route("/v1/log/verify", get(verify))
        .route("/v1/machine/tags", post(tags))
        .route("/v1/machines/remove", post(remove))
        .route("/v1/machines/{id}/picture", get(picture).post(picture_set))
        .route("/v1/tasks", get(task_list).post(task_create))
        .route("/v1/tasks/{id}", get(task_get).delete(task_delete))
        .route("/v1/tasks/{id}/claim", post(task_claim))
        .route("/v1/tasks/{id}/update", post(task_update))
        .route("/v1/tasks/{id}/comment", post(task_comment))
        .route("/v1/tasks/{id}/release", post(task_release))
        .route("/v1/tasks/{id}/complete", post(task_complete))
        .route("/v1/tasks/{id}/links", post(task_link_add))
        .route("/v1/tasks/{id}/links/fetch", post(task_link_fetch))
        .route("/v1/send", post(send))
        .route("/v1/handoffs", get(handoffs))
        .route("/v1/handoffs/{id}", get(handoff))
        .route("/v1/handoff/note", post(handoff_note))
        .route("/v1/providers/{name}", post(provider_set))
        .route("/v1/jobs", get(jobs).post(job_add))
        .route("/v1/jobs/report", post(job_report))
        .route("/v1/jobs/{id}", axum::routing::delete(job_remove).post(job_edit))
        .route("/v1/jobs/{id}/run", post(job_run))
        .route("/v1/chat/rooms", get(chat_rooms))
        .route("/v1/chat/messages", get(chat_messages))
        .route("/v1/chat/post", post(chat_post))
        .route("/v1/chat/unread", get(chat_unread))
        .route("/v1/usage", get(usage))
        .route("/v1/usage/budget", post(budget_set))
        .route("/v1/alerts", get(alerts))
        .route("/v1/audit", get(audit))
        .route("/v1/approvals", get(approvals))
        .route("/v1/approvals/{id}", post(approve))
        .route("/v1/alerts/ack", post(alert_ack))
        .route("/v1/notify/test", post(notify_test))
        .route("/v1/notify/pushover", post(notify_set))
        .route("/v1/agent/report", post(agent_report))
        .route("/v1/log/scan", post(log_scan))
        .route("/v1/ports", get(ports))
        .route("/v1/previews", get(previews).post(preview_share))
        .route("/v1/previews/{id}/revoke", post(preview_revoke))
        .route("/v1/presence", get(presence_view).post(presence_route))
        .route("/v1/memory", get(memories).post(memory_propose))
        .route("/v1/memory/search", get(memory_search))
        .route("/v1/memory/context", get(memory_context))
        .route("/v1/memory/{id}", axum::routing::delete(memory_delete))
        .route("/v1/memory/{id}/approve", post(memory_approve))
        .route("/v1/memory/{id}/reject", post(memory_reject))
        .route("/v1/memory/{id}/edit", post(memory_edit))
        .route("/v1/keys", get(keys))
        .route("/v1/keys/copy", post(key_copy))
        .route("/v1/drift", get(drift))
        .route("/v1/drift/diff", get(drift_diff))
        .route("/v1/drift/copy", post(drift_copy))
        .route("/v1/drift/standard", post(drift_standard))
        .route("/v1/drift/profile", post(drift_profile))
        .layer(axum::middleware::from_fn_with_state(d.clone(), identify))
        .with_state(d)
}

fn bad(msg: impl Into<String>) -> ApiErr {
    ApiErr(StatusCode::BAD_REQUEST, msg.into())
}

async fn status(State(d): State<Arc<Daemon>>) -> Res<Status> {
    Ok(Json(crate::view::status(&d)?))
}

async fn setup(State(d): State<Arc<Daemon>>) -> Res<Value> {
    let checks = tokio::task::spawn_blocking(move || d.setup_checks()).await.map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({"checks": checks})))
}

async fn fleet(State(d): State<Arc<Daemon>>) -> Res<FleetView> {
    Ok(Json(d.fleet_view()?))
}

#[derive(Deserialize)]
struct Init {
    fleet_name: Option<String>,
}

async fn init(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(req): Json<Init>) -> Res<Status> {
    d.human(&caller(&h), "start a new fleet on this machine", true).map_err(|e| bad(e.to_string()))?;
    d.init_fleet(req.fleet_name.as_deref().unwrap_or("fleet")).map_err(|e| bad(e.to_string()))?;
    Ok(Json(crate::view::status(&d)?))
}

async fn pair_code(State(d): State<Arc<Daemon>>, h: HeaderMap) -> Res<PairCode> {
    d.human(&caller(&h), "make a code that lets another machine join this fleet", true).map_err(|e| bad(e.to_string()))?;
    Ok(Json(d.pair_code().map_err(|e| bad(e.to_string()))?))
}

#[derive(Deserialize)]
struct Join {
    addr: String,
    code: String,
}

async fn join(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(req): Json<Join>) -> Res<Value> {
    d.human(&caller(&h), &format!("join this machine to the fleet at {}", req.addr), true).map_err(|e| bad(e.to_string()))?;
    let resp = d.join(&req.addr, &req.code).await.map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({"fleet_id": resp.fleet_id, "fleet_name": resp.fleet_name, "sponsor": resp.sponsor_name})))
}

/// Hosts on the private network that answer as Wheelhouse daemons.
async fn discover(State(d): State<Arc<Daemon>>) -> Res<Value> {
    let hosts = d.network.hosts().await.map_err(|e| bad(e.to_string()))?;
    let probes = hosts.into_iter().filter(|h| h.online).map(|h| {
        let d = d.clone();
        async move {
            let addr = format!("{}:{}", h.ip, h.port.unwrap_or(d.cfg.port));
            let fut = d.http.get(format!("http://{addr}/peer/v1/hello")).timeout(Duration::from_millis(1500)).send();
            let hello: wh_sync::Hello = fut.await.ok()?.json().await.ok()?;
            (hello.product == "wheelhouse").then(|| json!({"host": h.name, "addr": addr, "name": hello.name, "version": hello.version, "in_fleet": hello.initialized}))
        }
    });
    let found: Vec<Value> = futures::future::join_all(probes).await.into_iter().flatten().collect();
    Ok(Json(json!({"network": d.network.name(), "daemons": found})))
}

async fn budget_set(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<wh_core::api::Budget>) -> Res<wh_core::api::Budget> {
    user(d.budget_set(&caller(&h), &b).map(|_| d.budget()))
}

#[derive(Deserialize)]
struct UpdateBody {
    #[serde(default)]
    machines: Vec<String>,
}

async fn fleet_update(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<UpdateBody>) -> Res<Vec<crate::update::Updated>> {
    user(d.fleet_update(&caller(&h), &b.machines).await)
}

#[derive(Deserialize)]
struct PathBody {
    #[serde(default)]
    path: String,
}

async fn backups(State(d): State<Arc<Daemon>>) -> Res<Value> {
    Ok(Json(json!({"folder": d.backup_dir().display().to_string(), "backups": d.backups()})))
}

async fn backup(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<PathBody>) -> Res<crate::control::BackupInfo> {
    let c = caller(&h);
    user(tokio::task::spawn_blocking(move || d.backup(&c, &b.path)).await.map_err(|e| bad(e.to_string()))?)
}

async fn restore(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<PathBody>) -> Res<crate::control::Restored> {
    let c = caller(&h);
    user(tokio::task::spawn_blocking(move || d.restore(&c, &b.path)).await.map_err(|e| bad(e.to_string()))?)
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    limit: usize,
}

async fn search(State(d): State<Arc<Daemon>>, Query(q): Query<SearchQuery>) -> Res<Vec<crate::control::Hit>> {
    user(d.search(&q.q, q.limit))
}

async fn reset(State(d): State<Arc<Daemon>>, h: HeaderMap) -> Res<Value> {
    d.reset_request(&caller(&h)).map_err(|e| bad(format!("{e:#}")))?;
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        std::process::exit(0);
    });
    Ok(Json(json!({"restarting": true})))
}

async fn settings(State(d): State<Arc<Daemon>>) -> Res<crate::control::Settings> {
    Ok(Json(d.settings()))
}

async fn settings_set(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(s): Json<crate::control::Settings>) -> Res<Value> {
    d.settings_set(&caller(&h), &s).map_err(|e| bad(format!("{e:#}")))?;
    // The service manager starts the daemon again, which reads the new file.
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        std::process::exit(0);
    });
    Ok(Json(json!({"restarting": true})))
}

async fn session_start(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(req): Json<crate::control::StartReq>) -> Res<Value> {
    user(d.session_start(&caller(&h), req).await.map(|block| json!({"block": block})))
}

async fn session_screen(State(d): State<Arc<Daemon>>, h: HeaderMap, Query(r): Query<crate::control::SessionRef>) -> Res<Value> {
    user(d.session_screen(&caller(&h), &r).await.map(|text| json!({"text": text})))
}

async fn session_stop(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(r): Json<crate::control::SessionRef>) -> Res<Value> {
    user(d.session_stop(&caller(&h), &r).await.map(|_| json!({})))
}

#[derive(Deserialize)]
struct NetworkQuery {
    #[serde(default)]
    fresh: bool,
}

/// Every computer of this person's on the private network, and where each stands.
async fn network(State(d): State<Arc<Daemon>>, Query(q): Query<NetworkQuery>) -> Res<wh_core::api::NetworkView> {
    Ok(Json(d.network_view(q.fresh).await))
}

async fn picture(State(d): State<Arc<Daemon>>, Path(id): Path<String>) -> Res<Value> {
    let image = d.pictures()?.remove(&id).map(|(_, image)| image).unwrap_or_default();
    Ok(Json(json!({"image": image})))
}

#[derive(Deserialize)]
struct Picture {
    #[serde(default)]
    image: String,
}

async fn picture_set(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(req): Json<Picture>) -> Res<Value> {
    d.picture_set(&caller(&h), &id, &req.image).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct EventsQuery {
    kind: Option<String>,
    limit: Option<usize>,
}

async fn events(State(d): State<Arc<Daemon>>, Query(q): Query<EventsQuery>) -> Res<Vec<wh_core::Event>> {
    Ok(Json(d.store.recent(q.kind.as_deref().unwrap_or(""), q.limit.unwrap_or(50).min(5000))?))
}

async fn digest(State(d): State<Arc<Daemon>>) -> Res<LogDigest> {
    Ok(Json(d.store.digest()?))
}

async fn verify(State(d): State<Arc<Daemon>>) -> Res<Value> {
    let d2 = d.clone();
    let out = tokio::task::spawn_blocking(move || d2.store.verify_all()).await.map_err(|e| anyhow::anyhow!(e))??;
    Ok(Json(match out {
        Ok(n) => json!({"ok": true, "events": n}),
        Err(why) => json!({"ok": false, "problem": why}),
    }))
}

#[derive(Deserialize)]
struct Tags {
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
}

async fn tags(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(req): Json<Tags>) -> Res<Value> {
    d.human(&caller(&h), "change this machine's tags", false).map_err(|e| bad(e.to_string()))?;
    if !d.initialized() {
        return Err(bad("this machine is not in a fleet yet"));
    }
    let mut tags = d.tags();
    for t in req.add {
        let t = t.trim().to_lowercase();
        if !t.is_empty() && !tags.contains(&t) {
            tags.push(t);
        }
    }
    tags.retain(|t| !req.remove.iter().any(|r| r.trim().eq_ignore_ascii_case(t)));
    tags.sort();
    if tags != d.tags() {
        d.store.meta_set("tags", &serde_json::to_string(&tags)?)?;
        d.append(Author::human(), "machine.tagged", &json!({"machine": d.id, "tags": tags}))?;
    }
    Ok(Json(json!({"tags": tags})))
}

#[derive(Deserialize)]
struct Remove {
    machine: String,
}

async fn remove(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(req): Json<Remove>) -> Res<Value> {
    Ok(Json(d.remove_machine(&caller(&h), &req.machine).map_err(|e| bad(e.to_string()))?))
}

// ---- tasks ----

use crate::tasks::{Caller, Filter, NewTask};
use wh_core::api::{Handoff, Task};

/// Who is asking. The daemon's own look at the calling process decides
/// (see `identify`); a client may name its session, which only ever lowers
/// what it may do.
fn caller(h: &HeaderMap) -> Caller {
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let mut c = match get("x-wh-session") {
        s if s.is_empty() => Caller::human(),
        s => Caller::session(&s, &get("x-wh-agent")),
    };
    // Without a known program on the other end nobody can be asked, so nothing is taken on trust.
    c.peer = Some(crate::presence::Peer::parse(&get(VIA)).unwrap_or(crate::presence::Peer { pid: 0, start: 0, name: "an unknown program".into() }));
    c
}

const VIA: &str = "x-wh-via";

/// The process id on the other end of a connection to the local socket.
#[derive(Clone, Copy)]
pub struct PeerPid(Option<u32>);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, tokio::net::UnixListener>> for PeerPid {
    fn connect_info(stream: axum::serve::IncomingStream<'_, tokio::net::UnixListener>) -> Self {
        Self(stream.io().peer_cred().ok().and_then(|c| c.pid()).map(|p| p as u32))
    }
}

/// Work out who is calling from the process itself, not from what it says.
async fn identify(State(d): State<Arc<Daemon>>, axum::extract::ConnectInfo(pid): axum::extract::ConnectInfo<PeerPid>, mut req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    req.headers_mut().remove(VIA);
    // Reading needs no identity beyond what the client offers, except reading
    // the shared memory: what waits for review is not for agents to read.
    if req.method() != axum::http::Method::GET || req.uri().path().starts_with("/v1/memory") || req.uri().path().starts_with("/v1/sessions/") {
        if let Some(pid) = pid.0 {
            let seen = tokio::task::spawn_blocking(move || crate::presence::see(pid)).await.unwrap_or_default();
            if let Some(v) = seen.peer.and_then(|p| axum::http::HeaderValue::from_str(&p.header()).ok()) {
                req.headers_mut().insert(VIA, v);
            }
            if let Some((agent, apid)) = seen.agent.filter(|_| !d.ignore_ancestors) {
                if !req.headers().contains_key("x-wh-session") {
                    if let (Ok(s), Ok(a)) = (axum::http::HeaderValue::from_str(&format!("pid:{apid}")), axum::http::HeaderValue::from_str(&agent)) {
                        req.headers_mut().insert("x-wh-session", s);
                        req.headers_mut().insert("x-wh-agent", a);
                    }
                }
            }
        }
    }
    next.run(req).await
}

fn user<T>(r: anyhow::Result<T>) -> Result<Json<T>, ApiErr> {
    r.map(Json).map_err(|e| bad(format!("{e:#}")))
}

async fn task_list(State(d): State<Arc<Daemon>>, h: HeaderMap, Query(f): Query<Filter>) -> Res<Vec<Task>> {
    user(d.tasks(&caller(&h), &f))
}

async fn task_get(State(d): State<Arc<Daemon>>, Path(id): Path<String>) -> Res<Task> {
    let t = d.task(&id).map_err(|e| bad(e.to_string()))?;
    d.refresh_links(&t);
    Ok(Json(t))
}

async fn task_create(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(req): Json<NewTask>) -> Res<Task> {
    user(d.task_create(&caller(&h), req).await)
}

async fn task_claim(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>) -> Res<Task> {
    user(d.task_claim(&caller(&h), &id).await)
}

async fn task_update(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(f): Json<wh_tasks::Fields>) -> Res<Task> {
    user(d.task_update(&caller(&h), &id, f))
}

#[derive(Deserialize)]
struct Body {
    #[serde(default)]
    body: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    failed: bool,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    secret: String,
}

async fn task_comment(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(b): Json<Body>) -> Res<Task> {
    user(d.task_comment(&caller(&h), &id, &b.body))
}

async fn task_release(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>) -> Res<Task> {
    user(d.task_release(&caller(&h), &id))
}

async fn task_complete(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(b): Json<Body>) -> Res<Task> {
    user(d.task_complete(&caller(&h), &id, &b.summary, b.failed).await)
}

async fn task_delete(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>) -> Res<Value> {
    user(d.task_delete(&caller(&h), &id).map(|_| json!({"deleted": id})))
}

async fn task_link_add(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(b): Json<Body>) -> Res<Task> {
    user(d.task_link_add(&caller(&h), &id, b.url.as_deref().unwrap_or("")).await)
}

async fn task_link_fetch(State(d): State<Arc<Daemon>>, Path(id): Path<String>, Json(b): Json<Body>) -> Res<Value> {
    user(d.task_link_fetch(&id, b.url.as_deref()).await.map(|text| json!({"text": text})))
}

async fn send(State(d): State<Arc<Daemon>>, Json(req): Json<crate::handoff::SendRequest>) -> Res<Value> {
    user(d.send(req).await.map(|id| json!({"id": id})))
}

async fn handoffs(State(d): State<Arc<Daemon>>) -> Res<Vec<Handoff>> {
    user(d.handoffs())
}

async fn handoff(State(d): State<Arc<Daemon>>, Path(id): Path<String>) -> Res<Handoff> {
    user(d.handoff(&id))
}

async fn handoff_note(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<Body>) -> Res<Value> {
    let c = caller(&h);
    let Some(session) = c.session else { return Err(bad("a handoff note comes from an agent session")) };
    user(d.handoff_note(&session, &b.note).map(|_| json!({"ok": true})))
}

async fn provider_set(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(name): Path<String>, Json(b): Json<Body>) -> Res<Value> {
    d.human(&caller(&h), &format!("store a credential for {name}"), true).map_err(|e| bad(e.to_string()))?;
    user(d.provider_set(&name, &b.secret).map(|_| json!({"provider": name})))
}

// ---- chat ----

use wh_core::api::{ChatMessage, ChatRoom};

#[derive(Deserialize)]
struct ChatQuery {
    #[serde(default)]
    room: String,
    limit: Option<usize>,
    /// Look without marking the messages as shown.
    #[serde(default)]
    peek: bool,
}

async fn chat_rooms(State(d): State<Arc<Daemon>>) -> Res<Vec<ChatRoom>> {
    user(d.chat_rooms())
}

async fn chat_messages(State(d): State<Arc<Daemon>>, Query(q): Query<ChatQuery>) -> Res<Vec<ChatMessage>> {
    user(d.chat_messages(&q.room, q.limit.unwrap_or(50)))
}

async fn chat_post(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(p): Json<crate::chat::Post>) -> Res<ChatMessage> {
    user(d.chat_post(&caller(&h), p))
}

/// What is waiting for the caller: `messages`, and `text` as an agent should be shown it.
async fn chat_unread(State(d): State<Arc<Daemon>>, h: HeaderMap, Query(q): Query<ChatQuery>) -> Res<Value> {
    let c = caller(&h);
    user(d.chat_unread_in(c.session.as_deref(), !q.peek, Some(q.room.as_str()).filter(|r| !r.is_empty())).map(|m| json!({"text": if m.is_empty() { String::new() } else { crate::chat::for_agent(&m) }, "messages": m})))
}

// ---- jobs ----

use wh_core::api::Job;

async fn jobs(State(d): State<Arc<Daemon>>) -> Res<Vec<Job>> {
    user(d.jobs())
}

async fn job_add(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(j): Json<crate::jobs::NewJob>) -> Res<Job> {
    user(d.job_add(&caller(&h), j))
}

async fn job_edit(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(j): Json<crate::jobs::NewJob>) -> Res<Job> {
    user(d.job_edit(&caller(&h), &id, j))
}

async fn job_remove(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>) -> Res<Value> {
    user(d.job_remove(&caller(&h), &id).map(|_| json!({"removed": id})))
}

#[derive(Deserialize)]
struct JobBody {
    #[serde(default)]
    machine: Option<String>,
    #[serde(default)]
    result: String,
}

async fn job_run(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(b): Json<JobBody>) -> Res<Job> {
    user(d.job_run(&caller(&h), &id, b.machine.as_deref()))
}

async fn job_report(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<JobBody>) -> Res<Value> {
    let Some(session) = caller(&h).session else { return Err(bad("a job report comes from the session running the job")) };
    user(d.job_report(&session, &b.result).map(|_| json!({"ok": true})))
}

async fn usage(State(d): State<Arc<Daemon>>) -> Res<wh_core::api::UsageView> {
    user(d.usage_view())
}

/// An agent's hook or status line passing on what the agent told it.
async fn agent_report(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(input): Json<Value>) -> Res<Value> {
    let c = caller(&h);
    user(d.agent_report(c.session.as_deref().unwrap_or(""), &c.agent, &input).map(|out| serde_json::json!({"output": out})))
}

#[derive(Deserialize, Default)]
struct AlertQuery {
    #[serde(default)]
    all: bool,
}

async fn alerts(State(d): State<Arc<Daemon>>, Query(q): Query<AlertQuery>) -> Res<Vec<wh_core::api::Alert>> {
    user(d.alerts(q.all))
}

#[derive(Deserialize)]
struct KeyBody {
    #[serde(default)]
    key: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    user: String,
}

async fn alert_ack(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<KeyBody>) -> Res<Value> {
    user(d.alert_ack(&caller(&h), &b.key).map(|n| serde_json::json!({"acknowledged": n})))
}

async fn notify_test(State(d): State<Arc<Daemon>>, h: HeaderMap) -> Res<Value> {
    d.human(&caller(&h), "send a test notification", false).map_err(|e| bad(e.to_string()))?;
    user(d.notify_phone("Wheelhouse test", &format!("A test message from {}.", d.name)).await.map(|sent| serde_json::json!({"sent": sent})))
}

async fn notify_set(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<KeyBody>) -> Res<Value> {
    user(d.notify_set(&caller(&h), &b.token, &b.user).map(|_| serde_json::json!({})))
}

async fn audit(State(d): State<Arc<Daemon>>, Query(q): Query<crate::audit::Query>) -> Res<Vec<wh_core::api::AuditEntry>> {
    user(d.audit(&q))
}

async fn approvals(State(d): State<Arc<Daemon>>, Query(q): Query<AlertQuery>) -> Res<Vec<wh_core::api::Approval>> {
    user(d.approvals(q.all))
}

#[derive(Deserialize)]
struct AnswerBody {
    answer: String,
}

async fn approve(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(b): Json<AnswerBody>) -> Res<wh_core::api::Approval> {
    user(d.approve(&caller(&h), &id, &b.answer).await)
}

async fn drift(State(d): State<Arc<Daemon>>) -> Res<wh_core::api::DriftView> {
    user(d.drift_view())
}

#[derive(Deserialize)]
struct DiffQuery {
    key: String,
    a: String,
    b: String,
}

async fn drift_diff(State(d): State<Arc<Daemon>>, Query(q): Query<DiffQuery>) -> Res<Vec<wh_core::api::FileDiff>> {
    user(d.drift_diff(&q.key, &q.a, &q.b).await)
}

async fn drift_copy(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<crate::drift::CopyReq>) -> Res<crate::drift::CopyResult> {
    user(d.drift_copy(&caller(&h), &b).await)
}

#[derive(Deserialize)]
struct MarkBody {
    key: String,
    #[serde(default)]
    machine: String,
    #[serde(default)]
    on: bool,
}

async fn drift_standard(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<MarkBody>) -> Res<serde_json::Value> {
    user(d.drift_standard(&caller(&h), &b.key, &b.machine).map(|_| serde_json::json!({})))
}

async fn drift_profile(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<MarkBody>) -> Res<serde_json::Value> {
    user(d.drift_profile(&caller(&h), &b.key, b.on).map(|_| serde_json::json!({})))
}

async fn presence_view(State(d): State<Arc<Daemon>>) -> Res<Vec<crate::presence::Asked>> {
    user(d.presence_view())
}

#[derive(Deserialize)]
struct RouteBody {
    machine: String,
    here: bool,
}

async fn presence_route(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<RouteBody>) -> Res<Vec<crate::presence::Asked>> {
    user(d.presence_route_set(&caller(&h), &b.machine, b.here).and_then(|_| d.presence_view()))
}

async fn keys(State(d): State<Arc<Daemon>>) -> Res<wh_core::api::KeysView> {
    user(d.keys_view())
}

async fn key_copy(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<crate::keys::CopyReq>) -> Res<serde_json::Value> {
    user(d.key_copy(&caller(&h), &b).await.map(|_| serde_json::json!({})))
}

#[derive(Deserialize)]
struct ScanBody {
    needles: Vec<String>,
}

async fn log_scan(State(d): State<Arc<Daemon>>, Json(b): Json<ScanBody>) -> Res<serde_json::Value> {
    user(d.log_scan(&b.needles).map(|(events, state, found)| serde_json::json!({"events": events, "state": state, "found": found})))
}

async fn ports(State(d): State<Arc<Daemon>>) -> Res<Vec<wh_core::api::Port>> {
    user(d.ports())
}

async fn previews(State(d): State<Arc<Daemon>>, Query(q): Query<AlertQuery>) -> Res<Vec<wh_core::api::Preview>> {
    user(d.previews(q.all))
}

async fn preview_share(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<crate::preview::ShareReq>) -> Res<wh_core::api::Preview> {
    user(d.preview_share(&caller(&h), b).await)
}

async fn preview_revoke(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>) -> Res<serde_json::Value> {
    user(d.preview_revoke(&caller(&h), &id).await.map(|_| serde_json::json!({})))
}

// ---- shared memory ----

use wh_core::api::Memory;

#[derive(Deserialize, Default)]
struct MemoryQuery {
    /// "held", "approved", "rejected", or "all" (everything but deleted).
    #[serde(default)]
    status: String,
}

async fn memories(State(d): State<Arc<Daemon>>, h: HeaderMap, Query(q): Query<MemoryQuery>) -> Res<Vec<Memory>> {
    let c = caller(&h);
    // An agent sees what is approved, and its own proposals; never another agent's unreviewed words.
    let own = |m: &Memory| c.session.as_deref().is_none_or(|sid| m.status == "approved" || (m.from_machine == d.id && wh_tasks::same_session(&m.from_session, sid)));
    user(d.memories().map(|all| all.into_iter().filter(|m| own(m) && if q.status.is_empty() || q.status == "all" { m.status != "deleted" } else { m.status == q.status }).collect()))
}

async fn memory_propose(State(d): State<Arc<Daemon>>, h: HeaderMap, Json(b): Json<crate::memory::NewMemory>) -> Res<Memory> {
    user(d.memory_propose(&caller(&h), b))
}

/// The approved notes that fit the caller: `memories`, and `text` as an agent should be shown them.
async fn memory_search(State(d): State<Arc<Daemon>>, h: HeaderMap, Query(q): Query<crate::memory::Reader>) -> Res<Value> {
    user(d.memory_search(&caller(&h), &q).map(|m| json!({"text": if m.is_empty() { String::new() } else { crate::memory::for_agent(&m) }, "memories": m})))
}

async fn memory_context(State(d): State<Arc<Daemon>>, h: HeaderMap, Query(q): Query<crate::memory::Reader>) -> Res<Value> {
    user(d.memory_context(&caller(&h), &q.repo).map(|text| json!({"text": text})))
}

#[derive(Deserialize, Default)]
struct MemoryText {
    #[serde(default)]
    text: String,
}

async fn memory_approve(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(b): Json<MemoryText>) -> Res<Memory> {
    user(d.memory_approve(&caller(&h), &id, Some(b.text.as_str())))
}

async fn memory_reject(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>) -> Res<Memory> {
    user(d.memory_reject(&caller(&h), &id))
}

async fn memory_edit(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>, Json(b): Json<crate::memory::NewMemory>) -> Res<Memory> {
    user(d.memory_edit(&caller(&h), &id, b))
}

async fn memory_delete(State(d): State<Arc<Daemon>>, h: HeaderMap, Path(id): Path<String>) -> Res<Value> {
    user(d.memory_delete(&caller(&h), &id).map(|_| json!({"deleted": id})))
}
