//! The API daemons use with each other, on the private network: pairing and
//! sync. Every request is signed by the sending machine's key.

use crate::{ApiErr, Daemon};
use anyhow::{bail, Result};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::Arc;
use wh_core::api::Heartbeat;
use wh_core::Author;
use wh_sync::{Hello, PairRequest, PairResponse, PushRequest, PushResponse, SyncRequest, SyncResponse, BATCH};

/// Requests older or newer than this are refused, which bounds replay.
const MAX_SKEW_MS: u64 = 5 * 60 * 1000;

pub(crate) fn router(d: Arc<Daemon>) -> Router {
    Router::new()
        .route("/peer/v1/hello", get(hello))
        .route("/peer/v1/pair", post(pair))
        .route("/peer/v1/sync", post(sync))
        .route("/peer/v1/push", post(push))
        .route("/peer/v1/send", post(send))
        .route("/peer/v1/handoff/prepare", post(handoff_prepare))
        // A handoff carries a repository's missing history in one request.
        .route("/peer/v1/handoff/receive", post(handoff_receive).layer(DefaultBodyLimit::max(1024 * 1024 * 1024)))
        .route("/peer/v1/approve", post(approve))
        .route("/peer/v1/config/read", post(config_read).layer(DefaultBodyLimit::max(64 * 1024 * 1024)))
        .route("/peer/v1/config/pull", post(config_pull))
        .route("/peer/v1/preview/share", post(preview_share))
        .route("/peer/v1/update/file", post(update_file))
        .route("/peer/v1/update/apply", post(update_apply))
        .route("/peer/v1/session/start", post(session_start))
        .route("/peer/v1/session/screen", post(session_screen))
        .route("/peer/v1/session/stop", post(session_stop))
        .route("/peer/v1/preview/revoke", post(preview_revoke))
        .route("/peer/v1/keys/fingerprint-key", post(fingerprint_key))
        .route("/peer/v1/presence/ask", post(presence_ask))
        .route("/peer/v1/keys/send", post(key_send))
        .route("/peer/v1/keys/receive", post(key_receive))
        .route("/peer/v1/wip/{task}", post(wip_store).layer(DefaultBodyLimit::max(1024 * 1024 * 1024)))
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(d)
}

fn message(method: &str, path: &str, ts: &str, body: &[u8]) -> Vec<u8> {
    format!("WH-REQ-1\n{method}\n{path}\n{ts}\n{}", wh_core::sha256_hex(body)).into_bytes()
}

/// Identify the sender from its signature. Membership is the caller's check.
fn sender(headers: &HeaderMap, method: &str, path: &str, body: &[u8]) -> Result<String, ApiErr> {
    let h = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("");
    let (machine, ts, sig) = (h("x-wh-machine"), h("x-wh-time"), h("x-wh-sig"));
    let t: u64 = ts.parse().map_err(|_| ApiErr(StatusCode::UNAUTHORIZED, "unsigned request".into()))?;
    if t.abs_diff(wh_core::now_ms()) > MAX_SKEW_MS {
        return Err(ApiErr(StatusCode::UNAUTHORIZED, "request time is too far from this machine's clock".into()));
    }
    if !wh_core::keys::verify(machine, &message(method, path, ts, body), sig) {
        return Err(ApiErr(StatusCode::UNAUTHORIZED, "bad request signature".into()));
    }
    Ok(machine.to_string())
}

/// A signed request from a current member of this daemon's fleet.
const REMOVED: &str = "this machine was removed from the fleet";

fn member(d: &Daemon, headers: &HeaderMap, path: &str, body: &[u8], fleet_id: &str) -> Result<String, ApiErr> {
    let from = sender(headers, "POST", path, body)?;
    let members = d.members().ok_or(ApiErr(StatusCode::CONFLICT, "this machine is not in a fleet".into()))?;
    if members.fleet_id != fleet_id {
        return Err(ApiErr(StatusCode::FORBIDDEN, "different fleet".into()));
    }
    if members.all.get(&from).is_some_and(|m| m.final_seq.is_some()) {
        // Said plainly, so the machine can tell its person what happened.
        return Err(ApiErr(StatusCode::GONE, REMOVED.into()));
    }
    if !members.is_active(&from) {
        return Err(ApiErr(StatusCode::FORBIDDEN, "not a member of this fleet".into()));
    }
    if d.is_blocked(&from) {
        return Err(ApiErr(StatusCode::SERVICE_UNAVAILABLE, "blocked".into()));
    }
    Ok(from)
}

/// A signed request from a current member, for calls that carry no fleet id.
fn fellow(d: &Daemon, headers: &HeaderMap, path: &str, body: &[u8]) -> Result<String, ApiErr> {
    let fleet = d.members().map(|m| m.fleet_id).unwrap_or_default();
    member(d, headers, path, body, &fleet)
}

/// Another daemon relays the human's "Send to" for a session that lives here.
async fn send(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/send", &body)?;
    let req: crate::handoff::SendRequest = serde_json::from_slice(&body)?;
    let id = d.send(req).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({"id": id})))
}

async fn handoff_prepare(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<crate::handoff::Prepared>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/handoff/prepare", &body)?;
    Ok(Json(d.handoff_prepare(serde_json::from_slice(&body)?).await?))
}

async fn handoff_receive(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<crate::handoff::Received>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/handoff/receive", &body)?;
    let got = d.handoff_receive(&body).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(got))
}

async fn wip_store(State(d): State<Arc<Daemon>>, axum::extract::Path(task): axum::extract::Path<String>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, &format!("/peer/v1/wip/{task}"), &body)?;
    d.wip_store(&task, &body).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({})))
}

/// The human answered, on another machine, a permission request that belongs to a session here.
async fn approve(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/approve", &body)?;
    let ans: crate::approvals::Answer = serde_json::from_slice(&body).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, e.to_string()))?;
    d.approve_from_peer(&ans).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({})))
}

/// A fellow machine asks for this machine's copy of a configuration item.
async fn config_read(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<crate::drift::Content>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/config/read", &body)?;
    let req: crate::drift::ReadReq = serde_json::from_slice(&body).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(d.config_read(&req.key).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?))
}

/// The human, on another machine, asked for an item to be copied to this one.
async fn config_pull(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/config/pull", &body)?;
    let req: crate::drift::PullReq = serde_json::from_slice(&body).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, e.to_string()))?;
    let hash = d.config_pull(&req).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({"hash": hash})))
}

/// A machine without a screen in use has its question put to the person here.
async fn presence_ask(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    let from = fellow(&d, &headers, "/peer/v1/presence/ask", &body)?;
    let v: serde_json::Value = serde_json::from_slice(&body).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, e.to_string()))?;
    let ok = d.presence_asked(&from, v["reason"].as_str().unwrap_or("")).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({ "confirmed": ok })))
}

/// A fellow machine asks for the key that fingerprints are made with.
async fn fingerprint_key(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/keys/fingerprint-key", &body)?;
    Ok(Json(serde_json::json!({"key": d.fingerprint_key_share()})))
}

/// The human, on another machine, asked for a credential here to be copied to a third.
async fn key_send(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/keys/send", &body)?;
    let req: crate::keys::SendReq = serde_json::from_slice(&body).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, e.to_string()))?;
    d.key_send(&req).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({})))
}

/// A fellow machine hands over a credential the human asked to copy here.
async fn key_receive(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/keys/receive", &body)?;
    let parcel: crate::keys::Parcel = serde_json::from_slice(&body).map_err(|_| ApiErr(StatusCode::BAD_REQUEST, "damaged parcel".into()))?;
    d.key_receive(&parcel).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({})))
}

/// Someone on another machine shares a port that a session here listens on.
async fn preview_share(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/preview/share", &body)?;
    let relay: crate::preview::Relay = serde_json::from_slice(&body).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, e.to_string()))?;
    let id = d.preview_host(relay).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({"id": id})))
}

async fn preview_revoke(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/preview/revoke", &body)?;
    let relay: crate::preview::RevokeRelay = serde_json::from_slice(&body).map_err(|e| ApiErr(StatusCode::BAD_REQUEST, e.to_string()))?;
    d.preview_end(&relay, "revoked").await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({})))
}

/// A member sends one of its programs, ahead of asking this machine to install them.
async fn update_file(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/update/file", &body)?;
    d.update_file(serde_json::from_slice(&body)?).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({})))
}

async fn update_apply(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    let from = fellow(&d, &headers, "/peer/v1/update/apply", &body)?;
    d.update_apply(&from, serde_json::from_slice(&body)?).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    if d.cfg.update_dir.is_none() {
        // The service manager starts the daemon again, now the new one.
        tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            std::process::exit(0);
        });
    }
    Ok(Json(serde_json::json!({})))
}

/// The human, at another machine, starts an agent here.
async fn session_start(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/session/start", &body)?;
    let req: crate::control::StartReq = serde_json::from_slice(&body)?;
    let block = d.session_start_here(&req).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({"block": block})))
}

async fn session_screen(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/session/screen", &body)?;
    let r: crate::control::SessionRef = serde_json::from_slice(&body)?;
    let text = d.session_screen_here(&r).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({"text": text})))
}

async fn session_stop(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<serde_json::Value>, ApiErr> {
    fellow(&d, &headers, "/peer/v1/session/stop", &body)?;
    let r: crate::control::SessionRef = serde_json::from_slice(&body)?;
    d.sessions.stop(&r.session).await.map_err(|e| ApiErr(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(serde_json::json!({})))
}

async fn hello(State(d): State<Arc<Daemon>>) -> Json<Hello> {
    let m = d.members();
    Json(Hello {
        product: "wheelhouse".into(),
        version: crate::VERSION.into(),
        name: d.name.clone(),
        initialized: m.is_some(),
        machine_id: d.id.clone(),
        fleet_id: m.as_ref().map(|m| m.fleet_id.clone()),
        fleet_name: m.map(|m| m.fleet_name),
    })
}

async fn sync(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<SyncResponse>, ApiErr> {
    let req: SyncRequest = serde_json::from_slice(&body)?;
    member(&d, &headers, "/peer/v1/sync", &body, &req.fleet_id)?;
    let members = d.members().expect("checked by member()");
    let (events, more) = wh_sync::events_for(&d.store, &members, &req.vector, BATCH)?;
    Ok(Json(SyncResponse {
        vector: d.store.vector()?,
        state_vector: d.store.state_vector()?,
        events,
        state: d.store.state_newer_than(&req.state_vector)?,
        more,
    }))
}

async fn push(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<PushResponse>, ApiErr> {
    let req: PushRequest = serde_json::from_slice(&body)?;
    member(&d, &headers, "/peer/v1/push", &body, &req.fleet_id)?;
    Ok(Json(PushResponse { added: apply(&d, req.events, req.state)? }))
}

fn apply(d: &Daemon, events: Vec<wh_core::Event>, state: Vec<wh_core::EphEntry>) -> Result<u64> {
    let Some(members) = d.members() else { bail!("this machine is not in a fleet") };
    let (members, report) = wh_sync::apply(&d.store, &d.clock, members, events, state)?;
    for r in &report.rejected {
        tracing::warn!("refused event: {r}");
    }
    if report.membership_changed {
        *d.members.write().unwrap() = Some(members);
    }
    Ok(report.added)
}

async fn pair(State(d): State<Arc<Daemon>>, headers: HeaderMap, body: Bytes) -> Result<Json<PairResponse>, ApiErr> {
    let req: PairRequest = serde_json::from_slice(&body)?;
    let from = sender(&headers, "POST", "/peer/v1/pair", &body)?;
    if from != req.machine_id {
        return Err(ApiErr(StatusCode::UNAUTHORIZED, "request is not signed by the joining machine".into()));
    }
    let members = d.members().ok_or(ApiErr(StatusCode::CONFLICT, "this machine is not in a fleet".into()))?;
    let refuse = || ApiErr(StatusCode::FORBIDDEN, "pairing code is wrong or has expired".into());
    let code = {
        let mut slot = d.offer.lock().unwrap();
        let offer = slot.as_mut().ok_or_else(refuse)?;
        if offer.expires < std::time::Instant::now() || offer.attempts_left == 0 {
            *slot = None;
            return Err(refuse());
        }
        let want = wh_sync::pair_proof(&offer.code, "join", &[&req.machine_id, &req.nonce, &req.name]);
        if !wh_sync::proof_eq(&want, &req.proof) {
            offer.attempts_left -= 1;
            return Err(refuse());
        }
        // One code admits one machine.
        slot.take().expect("offer present").code
    };
    match members.all.get(&req.machine_id) {
        Some(m) if m.final_seq.is_some() => {
            return Err(ApiErr(StatusCode::FORBIDDEN, "this machine was removed from the fleet; reset it before pairing again".into()));
        }
        Some(_) => {}
        None => {
            d.append(
                Author::human(),
                wh_sync::KIND_MACHINE_JOINED,
                &wh_sync::MachineJoined { machine: req.machine_id.clone(), name: req.name.clone(), addrs: req.addrs.clone() },
            )?;
            tracing::info!(machine = %&req.machine_id[..8], name = %req.name, "machine joined the fleet");
        }
    }
    Ok(Json(PairResponse {
        proof: wh_sync::pair_proof(&code, "welcome", &[&members.fleet_id, &d.id, &req.nonce]),
        fleet_id: members.fleet_id,
        fleet_name: members.fleet_name,
        sponsor_id: d.id.clone(),
        sponsor_name: d.name.clone(),
    }))
}

// ---- client side ----

async fn call<B: Serialize, T: DeserializeOwned>(d: &Daemon, addr: &str, path: &str, body: &B) -> Result<T> {
    call_raw(d, addr, path, serde_json::to_vec(body)?, std::time::Duration::from_secs(20)).await
}

/// Call a member machine by id, trying each address known for it.
pub(crate) async fn call_machine<B: Serialize, T: DeserializeOwned>(d: &Daemon, machine: &str, path: &str, body: &B) -> Result<T> {
    call_machine_raw(d, machine, path, serde_json::to_vec(body)?, std::time::Duration::from_secs(30)).await
}

pub(crate) async fn call_machine_raw<T: DeserializeOwned>(d: &Daemon, machine: &str, path: &str, body: Vec<u8>, limit: std::time::Duration) -> Result<T> {
    if d.is_blocked(machine) {
        bail!("cannot reach that machine");
    }
    let addrs = candidates(d, machine);
    let mut last = anyhow::anyhow!("no known address for that machine");
    for addr in addrs {
        match call_raw(d, &addr, path, body.clone(), limit).await {
            Ok(v) => return Ok(v),
            // An answer from the machine is final; only a failure to reach it tries the next address.
            Err(e) if e.to_string().contains(" answered ") => return Err(e),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn call_raw<T: DeserializeOwned>(d: &Daemon, addr: &str, path: &str, bytes: Vec<u8>, limit: std::time::Duration) -> Result<T> {
    let ts = wh_core::now_ms().to_string();
    let sig = d.key.sign(&message("POST", path, &ts, &bytes));
    let resp = d
        .http
        .post(format!("http://{addr}{path}"))
        .header("content-type", "application/json")
        .header("x-wh-machine", &d.id)
        .header("x-wh-time", &ts)
        .header("x-wh-sig", sig)
        .timeout(limit)
        .body(bytes)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<wh_core::api::ApiError>(&text).map(|e| e.error).unwrap_or(text);
        bail!("{addr} answered {}: {msg}", status.as_u16());
    }
    Ok(resp.json().await?)
}

/// Addresses worth trying for a peer, best first.
fn candidates(d: &Daemon, peer: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |a: String| {
        if !a.is_empty() && !out.contains(&a) {
            out.push(a);
        }
    };
    if let Some(a) = d.good_addr.lock().unwrap().get(peer) {
        add(a.clone());
    }
    if let Ok(all) = d.store.state_all() {
        for (e, _) in all.iter().filter(|(e, _)| e.origin == peer && e.key == "hb") {
            if let Ok(hb) = e.value_as::<Heartbeat>() {
                hb.addrs.into_iter().for_each(&mut add);
            }
        }
    }
    if let Some(m) = d.members().and_then(|m| m.all.get(peer).cloned()) {
        m.addrs.into_iter().for_each(&mut add);
    }
    if let Ok(Some(b)) = d.store.meta_get("bootstrap") {
        if let Some((id, addr)) = b.split_once(' ') {
            if id == peer {
                add(addr.to_string());
            }
        }
    }
    out
}

/// Bring this daemon and one peer to the same log.
pub(crate) async fn sync_with(d: &Daemon, peer: &str) -> Result<()> {
    let addrs = candidates(d, peer);
    if addrs.is_empty() {
        bail!("no known address");
    }
    let mut last = None;
    for addr in addrs {
        match exchange(d, &addr).await {
            Ok(()) => {
                d.good_addr.lock().unwrap().insert(peer.to_string(), addr);
                return Ok(());
            }
            Err(e) => {
                if e.to_string().contains(REMOVED) {
                    let _ = d.store.meta_set("removed", "1");
                }
                last = Some(e)
            }
        }
    }
    d.good_addr.lock().unwrap().remove(peer);
    Err(last.expect("at least one address was tried"))
}

async fn exchange(d: &Daemon, addr: &str) -> Result<()> {
    for _ in 0..200 {
        let Some(members) = d.members() else { bail!("not in a fleet") };
        let req = SyncRequest { fleet_id: members.fleet_id.clone(), vector: d.store.vector()?, state_vector: d.store.state_vector()? };
        let resp: SyncResponse = call(d, addr, "/peer/v1/sync", &req).await?;
        apply(d, resp.events, resp.state)?;
        let members = d.members().expect("still in a fleet");
        let (events, more_out) = wh_sync::events_for(&d.store, &members, &resp.vector, BATCH)?;
        let state: Vec<_> = d.store.state_newer_than(&resp.state_vector)?.into_iter().filter(|e| members.is_active(&e.origin)).collect();
        if !events.is_empty() || !state.is_empty() {
            let _: PushResponse = call(d, addr, "/peer/v1/push", &PushRequest { fleet_id: members.fleet_id.clone(), events, state }).await?;
        }
        if !resp.more && !more_out {
            return Ok(());
        }
    }
    Ok(())
}

pub(crate) fn with_port(addr: &str) -> String {
    let addr = addr.trim().trim_start_matches("http://").trim_end_matches('/');
    if addr.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) {
        addr.to_string()
    } else {
        format!("{addr}:{}", wh_core::paths::DEFAULT_PORT)
    }
}

/// Join the fleet of the daemon at `addr` using its one-time code.
pub(crate) async fn join(d: &Daemon, addr: &str, code: &str) -> Result<PairResponse> {
    if d.initialized() {
        bail!("this machine already belongs to a fleet");
    }
    if d.store.head(&d.id)?.is_some() {
        bail!("this machine has a log from an earlier fleet; reset it before joining another");
    }
    let addr = with_port(addr);
    let nonce = hex::encode(wh_core::random_bytes::<16>());
    let req = PairRequest {
        proof: wh_sync::pair_proof(code, "join", &[&d.id, &nonce, &d.name]),
        machine_id: d.id.clone(),
        name: d.name.clone(),
        addrs: d.addrs(),
        nonce: nonce.clone(),
    };
    let resp: PairResponse = call(d, &addr, "/peer/v1/pair", &req).await?;
    // The same code proves the answer came from the machine that issued it.
    let want = wh_sync::pair_proof(code, "welcome", &[&resp.fleet_id, &resp.sponsor_id, &nonce]);
    if !wh_sync::proof_eq(&want, &resp.proof) {
        bail!("{addr} did not prove it knows the pairing code; not joining");
    }
    d.store.meta_set("bootstrap", &format!("{} {addr}", resp.sponsor_id))?;
    d.store.meta_set("name", &d.name)?;
    d.store.meta_set("fleet", &resp.fleet_id)?;
    d.reload_members()?;
    // The sponsor is not yet a member in our empty log unless it created the
    // fleet, so talk to its address directly for the first exchange.
    exchange(d, &addr).await?;
    d.good_addr.lock().unwrap().insert(resp.sponsor_id.clone(), addr);
    d.wake.notify_one();
    Ok(resp)
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_port_is_added_only_when_missing() {
        assert_eq!(super::with_port("alfred"), "alfred:47600");
        assert_eq!(super::with_port("100.1.2.3:9000"), "100.1.2.3:9000");
        assert_eq!(super::with_port("http://alfred.ts.net/"), "alfred.ts.net:47600");
    }
}
