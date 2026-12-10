//! Task commands and the compact text both the CLI and the agent tools print.

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use wh_client::Client;
use wh_core::api::{Handoff, Task};

pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Machine id -> name, for showing owners.
pub async fn machine_names(c: &Client) -> HashMap<String, String> {
    c.fleet().await.map(|f| f.machines.into_iter().map(|m| (m.id, m.name)).collect()).unwrap_or_default()
}

fn owner(t: &Task, names: &HashMap<String, String>) -> String {
    match &t.owner {
        Some(o) if o.kind == "human" => "you".into(),
        Some(o) => format!("{} on {}", if o.agent.is_empty() { "session" } else { &o.agent }, names.get(&o.machine).map(|s| s.as_str()).unwrap_or(&o.machine[..8])),
        None => String::new(),
    }
}

/// One line per task: id, status, priority, title, repository, owner.
pub fn line(t: &Task, names: &HashMap<String, String>) -> String {
    let mut s = format!("{} [{}] p{} {}", t.id, t.status, t.priority, t.title);
    if !t.repo.is_empty() {
        s.push_str(&format!(" ({})", t.repo));
    }
    let o = owner(t, names);
    if !o.is_empty() {
        s.push_str(&format!(" · {o}"));
    }
    if !t.tags.is_empty() {
        s.push_str(&format!(" · needs {}", t.tags.join(",")));
    }
    if !t.mismatch.is_empty() {
        s.push_str(" · ! outside ticket closed");
    }
    s
}

pub fn detail(t: &Task, names: &HashMap<String, String>) -> String {
    let mut out = vec![line(t, names)];
    if !t.parent.is_empty() {
        out.push(format!("parent: {}", t.parent));
    }
    if !t.description.is_empty() {
        out.push(t.description.clone());
    }
    if !t.mismatch.is_empty() {
        out.push(format!("! {}", t.mismatch));
    }
    for l in &t.links {
        let what = if l.provider == "url" { String::new() } else { format!("{} {}: {} [{}] ", l.provider, l.reference, l.title, l.status) };
        out.push(format!("link: {what}{}", l.url));
    }
    if !t.handoff_note.is_empty() {
        out.push(format!("handoff note: {}", t.handoff_note));
    }
    if !t.summary.is_empty() {
        out.push(format!("summary: {}", t.summary));
    }
    for l in &t.lost_claims {
        out.push(format!("lost claim: {} on {}", l.session, names.get(&l.machine).map(|s| s.as_str()).unwrap_or("another machine")));
    }
    let skip = t.comments.len().saturating_sub(10);
    if skip > 0 {
        out.push(format!("({skip} earlier comments not shown)"));
    }
    for c in t.comments.iter().skip(skip) {
        out.push(format!("comment by {} on {}: {}", c.by, names.get(&c.machine).map(|s| s.as_str()).unwrap_or("?"), c.body));
    }
    out.join("\n")
}

pub fn handoff_line(h: &Handoff) -> String {
    let what = if h.task.is_empty() { h.session.clone() } else { h.task.clone() };
    match h.state.as_str() {
        "done" => format!("{} {what}: {} -> {} done, new session in {}", h.id, h.from, h.to, h.worktree),
        "failed" => format!("{} {what}: {} -> {} FAILED: {}", h.id, h.from, h.to, h.error),
        _ => format!("{} {what}: {} -> {} {}", h.id, h.from, h.to, h.steps.last().map(|s| s.as_str()).unwrap_or("starting")),
    }
}

/// The repository the current directory belongs to, by name.
pub fn current_repo() -> String {
    let out = std::process::Command::new("git").args(["rev-parse", "--show-toplevel"]).stderr(std::process::Stdio::null()).output();
    out.ok().filter(|o| o.status.success()).and_then(|o| String::from_utf8_lossy(&o.stdout).trim().rsplit('/').next().map(|s| s.to_string())).unwrap_or_default()
}

pub async fn list(c: &Client, query: &[(&str, String)]) -> Result<Vec<Task>> {
    let q: Vec<String> = query.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", enc(v))).collect();
    Ok(c.get(&format!("/v1/tasks{}{}", if q.is_empty() { "" } else { "?" }, q.join("&"))).await?)
}

pub async fn act(c: &Client, id: &str, verb: &str, body: Value) -> Result<Task> {
    Ok(c.post(&format!("/v1/tasks/{}/{verb}", enc(id)), &body).await?)
}

/// Start a handoff and follow it to its end, reporting each step.
pub async fn send(c: &Client, what: &str, to: &str, note: Option<String>, mut progress: impl FnMut(&str)) -> Result<Handoff> {
    let mut body = json!({"to": to, "note": note});
    let key = if what.to_lowercase().starts_with("t-") { "task" } else { "session" };
    body[key] = json!(what);
    let started: Value = c.post("/v1/send", &body).await?;
    let id = started["id"].as_str().unwrap_or_default().to_string();
    let mut seen = 0;
    let begun = std::time::Instant::now();
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        // The record arrives by sync when another machine runs the handoff.
        let Ok(h) = c.get::<Handoff>(&format!("/v1/handoffs/{id}")).await else {
            if begun.elapsed().as_secs() > 30 {
                bail!("handoff {id} was accepted but its record has not arrived; check `wheelhouse handoff list`");
            }
            continue;
        };
        for s in h.steps.iter().skip(seen) {
            progress(s);
        }
        seen = h.steps.len();
        match h.state.as_str() {
            "done" => return Ok(h),
            "failed" => bail!("the handoff failed and the work stays where it was: {}", h.error),
            _ => {}
        }
    }
}
