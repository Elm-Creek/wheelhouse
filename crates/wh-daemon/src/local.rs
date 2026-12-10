//! The API for this machine's own clients, on a Unix socket that only the
//! owning user can open.

use crate::{ApiErr, Daemon};
use axum::extract::{Query, State};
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
        .route("/v1/fleet", get(fleet))
        .route("/v1/init", post(init))
        .route("/v1/pair/code", post(pair_code))
        .route("/v1/join", post(join))
        .route("/v1/discover", get(discover))
        .route("/v1/events", get(events))
        .route("/v1/log/digest", get(digest))
        .route("/v1/log/verify", get(verify))
        .route("/v1/machine/tags", post(tags))
        .route("/v1/machines/remove", post(remove))
        .with_state(d)
}

fn bad(msg: impl Into<String>) -> ApiErr {
    ApiErr(StatusCode::BAD_REQUEST, msg.into())
}

async fn status(State(d): State<Arc<Daemon>>) -> Res<Status> {
    Ok(Json(crate::view::status(&d)?))
}

async fn fleet(State(d): State<Arc<Daemon>>) -> Res<FleetView> {
    Ok(Json(d.fleet_view()?))
}

#[derive(Deserialize)]
struct Init {
    fleet_name: Option<String>,
}

async fn init(State(d): State<Arc<Daemon>>, Json(req): Json<Init>) -> Res<Status> {
    d.init_fleet(req.fleet_name.as_deref().unwrap_or("fleet")).map_err(|e| bad(e.to_string()))?;
    Ok(Json(crate::view::status(&d)?))
}

async fn pair_code(State(d): State<Arc<Daemon>>) -> Res<PairCode> {
    Ok(Json(d.pair_code().map_err(|e| bad(e.to_string()))?))
}

#[derive(Deserialize)]
struct Join {
    addr: String,
    code: String,
}

async fn join(State(d): State<Arc<Daemon>>, Json(req): Json<Join>) -> Res<Value> {
    let resp = d.join(&req.addr, &req.code).await.map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({"fleet_id": resp.fleet_id, "fleet_name": resp.fleet_name, "sponsor": resp.sponsor_name})))
}

/// Hosts on the private network that answer as Wheelhouse daemons.
async fn discover(State(d): State<Arc<Daemon>>) -> Res<Value> {
    let hosts = d.network.hosts().await.map_err(|e| bad(e.to_string()))?;
    let probes = hosts.into_iter().filter(|h| h.online).map(|h| {
        let d = d.clone();
        async move {
            let addr = format!("{}:{}", h.ip, d.cfg.port);
            let fut = d.http.get(format!("http://{addr}/peer/v1/hello")).timeout(Duration::from_millis(1500)).send();
            let hello: wh_sync::Hello = fut.await.ok()?.json().await.ok()?;
            (hello.product == "wheelhouse").then(|| json!({"host": h.name, "addr": addr, "name": hello.name, "version": hello.version, "in_fleet": hello.initialized}))
        }
    });
    let found: Vec<Value> = futures::future::join_all(probes).await.into_iter().flatten().collect();
    Ok(Json(json!({"network": d.network.name(), "daemons": found})))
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

async fn tags(State(d): State<Arc<Daemon>>, Json(req): Json<Tags>) -> Res<Value> {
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

async fn remove(State(d): State<Arc<Daemon>>, Json(req): Json<Remove>) -> Res<Value> {
    let view = crate::view::fleet(&d)?;
    let want = req.machine.trim().to_lowercase();
    let hits: Vec<_> = view.machines.iter().filter(|m| m.name.to_lowercase() == want || (want.len() >= 6 && m.id.starts_with(&want))).collect();
    let target = match hits.as_slice() {
        [one] => *one,
        [] => return Err(bad(format!("no machine named \"{}\" in this fleet", req.machine))),
        _ => return Err(bad(format!("\"{}\" matches more than one machine; use its id", req.machine))),
    };
    if target.is_self {
        return Err(bad("a machine cannot remove itself; remove it from another machine"));
    }
    let final_seq = d.store.head(&target.id)?.map(|h| h.0).unwrap_or(0);
    d.append(Author::human(), wh_sync::KIND_MACHINE_REMOVED, &wh_sync::MachineRemoved { machine: target.id.clone(), final_seq })?;
    d.store.state_forget(&target.id)?;
    Ok(Json(json!({"removed": target.name, "id": target.id, "final_seq": final_seq})))
}
