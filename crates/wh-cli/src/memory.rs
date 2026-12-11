//! `wheelhouse memory`: the shared notes agents on every machine are shown,
//! and the queue of notes agents have proposed.

use crate::fmt::ago;
use crate::tasks::enc;
use anyhow::Result;
use serde_json::{json, Value};
use wh_client::Client;
use wh_core::api::Memory;

fn about(m: &Memory) -> String {
    match m.scope.as_str() {
        "repo" => format!("repo {}", m.repo),
        "machine" => format!("machine {}", m.machine_name),
        _ => "global".into(),
    }
}

fn from(m: &Memory) -> String {
    let who = if m.from_kind == "human" { "you".to_string() } else { format!("{} on {}", if m.from_agent.is_empty() { "an agent" } else { &m.from_agent }, m.from_machine_name) };
    format!("{who}, {} ago{}", ago(wh_core::now_ms().saturating_sub(m.created_ms)), if m.task.is_empty() { String::new() } else { format!(", task {}", m.task) })
}

pub fn line(m: &Memory) -> String {
    format!("{}  [{}]  {}\n          from {}{}", m.id, about(m), m.text, from(m), if m.edited { ", words changed by you" } else { "" })
}

pub async fn list(c: &Client, status: &str, json: bool) -> Result<()> {
    let all: Vec<Memory> = c.get(&format!("/v1/memory?status={}", enc(status))).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    let held: Vec<_> = all.iter().filter(|m| m.status == "held").collect();
    let approved: Vec<_> = all.iter().filter(|m| m.status == "approved").collect();
    if !held.is_empty() {
        println!("Waiting for your review ({}). No agent is shown these.", held.len());
        for m in &held {
            println!("{}", line(m));
        }
        println!("\n  wheelhouse memory approve <id> [--text \"better words\"]\n  wheelhouse memory reject <id>\n");
    }
    if status != "held" {
        println!("Shared with every agent ({}).", approved.len());
        for m in &approved {
            println!("{}", line(m));
        }
    }
    if held.is_empty() && status == "held" {
        println!("Nothing is waiting for review.");
    }
    Ok(())
}

pub async fn add(c: &Client, text: &str, repo: Option<String>, machine: Option<String>) -> Result<()> {
    let m: Memory = c.post("/v1/memory", &json!({"text": text, "repo": repo.unwrap_or_default(), "machine": machine.unwrap_or_default()})).await?;
    println!("{}", line(&m));
    println!("{}", if m.status == "held" { "Held for the human's review; no agent sees it until it is approved." } else { "Shared with every agent it applies to." });
    Ok(())
}

pub async fn approve(c: &Client, id: &str, text: Option<String>) -> Result<()> {
    let m: Memory = c.post(&format!("/v1/memory/{}/approve", enc(id)), &json!({"text": text.unwrap_or_default()})).await?;
    println!("approved {}", line(&m));
    Ok(())
}

pub async fn reject(c: &Client, id: &str) -> Result<()> {
    let m: Memory = c.post(&format!("/v1/memory/{}/reject", enc(id)), &json!({})).await?;
    println!("rejected {}", m.id);
    Ok(())
}

pub async fn edit(c: &Client, id: &str, text: Option<String>, repo: Option<String>, machine: Option<String>, global: bool) -> Result<()> {
    let body = json!({"text": text.unwrap_or_default(), "scope": if global { "global" } else { "" }, "repo": repo.unwrap_or_default(), "machine": machine.unwrap_or_default()});
    let m: Memory = c.post(&format!("/v1/memory/{}/edit", enc(id)), &body).await?;
    println!("{}", line(&m));
    Ok(())
}

pub async fn delete(c: &Client, id: &str) -> Result<()> {
    let _: Value = c.delete(&format!("/v1/memory/{}", enc(id))).await?;
    println!("deleted {id}; no machine serves it any more");
    Ok(())
}

/// The notes that fit the caller, as `(text for an agent, the notes)`.
pub async fn search(c: &Client, q: &str, limit: usize) -> Result<(String, Vec<Memory>)> {
    let v: Value = c.get(&format!("/v1/memory/search?q={}&repo={}&limit={limit}", enc(q), enc(&crate::tasks::current_repo()))).await?;
    Ok((v["text"].as_str().unwrap_or_default().to_string(), serde_json::from_value(v["memories"].clone()).unwrap_or_default()))
}

/// What a session is given when it starts. Empty when there is nothing.
pub async fn context(c: &Client) -> String {
    let got: Result<Value, _> = c.get(&format!("/v1/memory/context?repo={}", enc(&crate::tasks::current_repo()))).await;
    got.ok().and_then(|v| v["text"].as_str().map(|s| s.to_string())).unwrap_or_default()
}
