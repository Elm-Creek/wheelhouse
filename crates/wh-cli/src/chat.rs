//! Chat, the idle queue and schedules: text for the CLI and the agent tools,
//! and the hook that shows a working agent its messages.

use crate::fmt::{ago, clock_time};
use crate::tasks::enc;
use anyhow::Result;
use serde_json::{json, Value};
use wh_client::Client;
use wh_core::api::{ChatMessage, ChatRoom, Job};

/// The short name of a session: the end of its terminal id.
pub fn handle(session: &str) -> String {
    let block = session.split('#').next().unwrap_or(session);
    block.chars().skip(block.chars().count().saturating_sub(6)).collect()
}

pub fn who(m: &ChatMessage) -> String {
    match m.from_kind.as_str() {
        "human" => "human".into(),
        "session" => format!("{} {} on {}", if m.from_agent.is_empty() { "agent" } else { &m.from_agent }, handle(&m.from_session), m.from_machine_name),
        _ => format!("wheelhouse on {}", m.from_machine_name),
    }
}

pub fn line(m: &ChatMessage) -> String {
    let to = if m.to_names.is_empty() { String::new() } else { format!(" -> {}", m.to_names.join(", ")) };
    format!("{} {}{to}: {}", clock_time(m.ts_ms), who(m), m.body)
}

pub fn room_line(r: &ChatRoom, now: u64) -> String {
    let last = if r.messages == 0 { "no messages".to_string() } else { format!("{} messages, last {} ago", r.messages, ago(now.saturating_sub(r.last_ms))) };
    // A session's room is read by the session's short name.
    let key = match r.id.strip_prefix("dm:") {
        Some(rest) => handle(rest.split_once('/').map(|x| x.1).unwrap_or(rest)),
        None => r.id.trim_start_matches("task:").to_string(),
    };
    format!("{}{} · {last} · read with: wheelhouse chat read {key}", r.name, if r.unread > 0 { format!(" · {} unread", r.unread) } else { String::new() })
}

pub async fn post(c: &Client, to: Vec<String>, room: Option<String>, body: &str) -> Result<ChatMessage> {
    Ok(c.post("/v1/chat/post", &json!({"to": to, "room": room, "body": body})).await?)
}

pub async fn read(c: &Client, room: &str, limit: usize) -> Result<Vec<ChatMessage>> {
    Ok(c.get(&format!("/v1/chat/messages?room={}&limit={limit}", enc(room))).await?)
}

/// Messages waiting for the caller, as text. Empty when there are none.
pub async fn unread(c: &Client, peek: bool) -> Result<(String, Vec<ChatMessage>)> {
    let v: Value = c.get(&format!("/v1/chat/unread{}", if peek { "?peek=true" } else { "" })).await?;
    Ok((v["text"].as_str().unwrap_or_default().to_string(), serde_json::from_value(v["messages"].clone())?))
}

pub fn job_line(j: &Job, now: u64) -> String {
    let wher = if j.machine_names.is_empty() { "any machine".to_string() } else { j.machine_names.join(",") };
    let timing = if j.kind == "schedule" {
        format!("{} on {wher}, next in {}", j.when, ago(j.next_ms.saturating_sub(now)))
    } else {
        format!("when idle on {wher}, at most every {}", ago(j.min_interval_s * 1000))
    };
    let last = match j.runs.first() {
        None => "never run".to_string(),
        Some(r) if r.ended_ms == 0 => format!("{} on {} for {}", r.state, r.machine_name, ago(now.saturating_sub(r.started_ms))),
        Some(r) => format!("last {} on {} {} ago{}, {} tokens", r.state, r.machine_name, ago(now.saturating_sub(r.ended_ms)), if r.reason.is_empty() { String::new() } else { format!(" ({})", r.reason) }, r.tokens),
    };
    format!("{} \"{}\" ({}, {}) · {timing} · budget {} · {last}{}", j.id, j.name, j.repo, j.agent, j.budget_tokens, if j.missed { " · ! MISSED its last due time" } else { "" })
}

/// `wheelhouse hook`: run by the agent between turns. Prints, in the form the
/// agent's hook system expects, any messages addressed to this session.
/// Silent, and never an error, when there is nothing to say.
pub async fn hook(c: &Client) {
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
    let event = serde_json::from_str::<Value>(&input).ok().and_then(|v| v["hook_event_name"].as_str().map(|s| s.to_string())).unwrap_or_default();
    if c.identity().is_none() {
        return;
    }
    // What the agent says about itself: where its transcript is, what it just ran.
    if let Ok(v) = serde_json::from_str::<Value>(&input) {
        let answer = tokio::time::timeout(std::time::Duration::from_secs(3), c.post::<_, Value>("/v1/agent/report", &v)).await;
        // A permission request is answered here only when the human saved a rule for it.
        if event == "PermissionRequest" {
            if let Ok(Ok(a)) = answer {
                if a["output"].is_object() {
                    println!("{}", a["output"]);
                }
            }
            return;
        }
    }
    // A session that is starting, or starting again after its context was
    // cut down, is given the shared memory that fits it.
    let notes = if event == "SessionStart" { crate::memory::context(c).await } else { String::new() };
    let (text, msgs) = unread(c, false).await.unwrap_or_default();
    if msgs.is_empty() && notes.is_empty() {
        return;
    }
    let text = [notes, if msgs.is_empty() { String::new() } else { text }].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
    let out = match event.as_str() {
        // The agent was about to stop: have it read its messages first.
        "Stop" | "SubagentStop" => json!({"decision": "block", "reason": text}),
        "PostToolUse" | "UserPromptSubmit" | "SessionStart" => json!({"hookSpecificOutput": {"hookEventName": event, "additionalContext": text}}),
        _ => {
            println!("{text}");
            return;
        }
    };
    println!("{out}");
}
