//! Tokens, quota, alerts, approvals and the timeline, as text.

use crate::fmt::{ago, clip};
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;
use wh_client::Client;
use wh_core::api::{Alert, Approval, AuditEntry, Quota, Tokens, UsageView};

pub fn count(n: u64) -> String {
    match n {
        n if n >= 10_000_000 => format!("{:.0}M", n as f64 / 1e6),
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{:.0}k", n as f64 / 1e3),
        n if n >= 1_000 => format!("{:.1}k", n as f64 / 1e3),
        n => n.to_string(),
    }
}

fn money(c: Option<f64>) -> String {
    match c {
        Some(c) if c >= 100.0 => format!("${c:.0}"),
        Some(c) => format!("${c:.2}"),
        None => "-".into(),
    }
}

pub fn tokens(t: &Tokens) -> String {
    format!("{} in, {} out, {} cache written, {} cache read", count(t.input), count(t.output), count(t.cache_write), count(t.cache_read))
}

pub fn quota_line(q: &Quota, now: u64) -> String {
    let mut parts = Vec::new();
    for w in &q.windows {
        let reset = if w.resets_ms > now { format!(", resets in {}", ago(w.resets_ms - now)) } else { String::new() };
        let warn = if w.used_pct >= 80.0 { " !" } else { "" };
        parts.push(format!("{} {:.0}% used{reset}{warn}", w.name, w.used_pct));
    }
    if parts.is_empty() {
        parts.push(format!("no limit reported; estimate from use: {} tokens in the last 5 hours, {} in 7 days", count(q.recent_5h), count(q.recent_7d)));
    }
    let plan = if q.plan.is_empty() { String::new() } else { format!(" ({})", q.plan) };
    let login = if q.login == "expired" { " · LOGIN EXPIRED" } else { "" };
    let limited = if q.limited { " · RATE LIMITED" } else { "" };
    format!("{} on {}{plan}: {}{login}{limited}", q.agent, q.machine_name, parts.join(" · "))
}

pub async fn usage(c: &Client, days: u32, json: bool) -> Result<()> {
    let v: UsageView = c.get("/v1/usage").await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    println!("Limits");
    for q in &v.quota {
        println!("  {}", quota_line(q, v.now_ms));
    }
    if v.quota.is_empty() {
        println!("  nothing reported yet");
    }
    let mut dates: Vec<&str> = v.days.iter().map(|d| d.day.as_str()).collect();
    dates.sort();
    dates.dedup();
    let keep: Vec<&str> = dates.into_iter().rev().take(days as usize).collect();
    let mut by: [BTreeMap<String, (Tokens, Option<f64>)>; 3] = Default::default();
    for d in v.days.iter().filter(|d| keep.contains(&d.day.as_str())) {
        for (i, key) in [d.day.clone(), d.machine_name.clone(), if d.repo.is_empty() { "(no repository)".to_string() } else { d.repo.clone() }].into_iter().enumerate() {
            let e = by[i].entry(key).or_insert((Tokens::default(), Some(0.0)));
            e.0.add(&d.tokens);
            e.1 = match (e.1, d.cost_usd) {
                (Some(a), Some(b)) => Some(a + b),
                _ => None,
            };
        }
    }
    for (i, title) in ["By day", "By machine", "By repository"].into_iter().enumerate() {
        println!("\n{title} (last {days} days with use; cost is an estimate at API list prices)");
        let mut rows: Vec<_> = by[i].iter().collect();
        if i == 0 {
            rows.reverse();
        } else {
            rows.sort_by_key(|r| std::cmp::Reverse(r.1.0.total()));
        }
        for (k, (t, cost)) in rows {
            println!("  {:<28} {:>7} total · {} · {}", clip(k, 28), count(t.total()), tokens(t), money(*cost));
        }
    }
    println!("\nSessions (newest first)");
    for s in v.sessions.iter().take(15) {
        let what = if s.task.is_empty() { s.repo.clone() } else { format!("{} {}", s.task, s.repo) };
        println!("  {:<10} {:<12} {:<24} {:>7} total · {} · {} · {} ago", clip(&s.machine_name, 10), s.agent, clip(&what, 24), count(s.tokens.total()), tokens(&s.tokens), money(s.cost_usd), ago(v.now_ms.saturating_sub(s.last_ms)));
    }
    if !v.tasks.is_empty() {
        println!("\nBy task");
        for t in &v.tasks {
            println!("  {} {:<30} {:>7} total · {} session{} · {}", t.task, clip(&t.title, 30), count(t.tokens.total()), t.sessions, if t.sessions == 1 { "" } else { "s" }, money(t.cost_usd));
        }
    }
    Ok(())
}

/// Where the status line the user had before ours is remembered.
pub fn statusline_file() -> std::path::PathBuf {
    crate::agents::claude_dir().join("wheelhouse-statusline.json")
}

/// `wheelhouse statusline`: Claude Code runs this for its status line. It
/// passes what Claude Code reports (limits, cost, where the transcript is) to
/// the daemon, then shows the status line the user had before.
pub async fn statusline(c: &Client) {
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
    if let Ok(v) = serde_json::from_str::<Value>(&input) {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(800), c.post::<_, Value>("/v1/agent/report", &v)).await;
    }
    let before: Option<String> = std::fs::read_to_string(statusline_file()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["command"].as_str().map(|s| s.to_string()));
    let Some(cmd) = before else { return };
    use std::io::Write;
    let Ok(mut child) = std::process::Command::new("/bin/sh").arg("-c").arg(&cmd).stdin(std::process::Stdio::piped()).spawn() else { return };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let _ = child.wait();
}

pub async fn alerts(c: &Client, all: bool, json: bool) -> Result<()> {
    let list: Vec<Alert> = c.get(&format!("/v1/alerts?all={all}")).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    if list.is_empty() {
        println!("No open alerts.");
    }
    let now = wh_core::now_ms();
    for a in &list {
        let state = if !a.open() { "cleared" } else if a.acked_ms > 0 { "seen" } else { "OPEN" };
        println!("{state:<8} {} ago  {}{}", ago(now.saturating_sub(a.raised_ms)), a.title, if a.detail.is_empty() { String::new() } else { format!("\n           {}", clip(&a.detail, 200)) });
        if a.open() && a.acked_ms == 0 {
            println!("           acknowledge with: wheelhouse alerts ack '{}'", a.key);
        }
    }
    Ok(())
}

pub async fn alert_ack(c: &Client, key: &str) -> Result<()> {
    let v: Value = c.post("/v1/alerts/ack", &serde_json::json!({"key": key})).await?;
    println!("Acknowledged {}.", v["acknowledged"]);
    Ok(())
}

fn approval_line(a: &Approval, now: u64) -> String {
    let tier = match a.tier {
        1 => "tier 1, routine",
        2 => "tier 2, outside the repository or on the network",
        _ => "tier 3, irreversible or sensitive",
    };
    let what = if a.task.is_empty() { a.repo.clone() } else { format!("{} {}", a.task, a.repo) };
    let answer = if a.answer.is_empty() { String::new() } else { format!("  [{}]", a.answer) };
    format!("{}  {} on {} ({what}) · {} ago · {tier}: {}{answer}\n    {}: {}", a.id, a.agent, a.machine_name, ago(now.saturating_sub(a.asked_ms)), a.why, a.tool, a.action)
}

pub async fn approvals(c: &Client, all: bool, json: bool) -> Result<()> {
    let list: Vec<Approval> = c.get(&format!("/v1/approvals?all={all}")).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    if list.is_empty() {
        println!("Nothing is waiting for approval.");
    }
    let now = wh_core::now_ms();
    for a in &list {
        println!("{}", approval_line(a, now));
    }
    Ok(())
}

pub async fn approve(c: &Client, id: &str, answer: &str) -> Result<()> {
    let a: Approval = c.post(&format!("/v1/approvals/{}", crate::tasks::enc(id)), &serde_json::json!({"answer": answer})).await?;
    println!("{}", approval_line(&a, wh_core::now_ms()));
    Ok(())
}

pub struct TimelineArgs {
    pub machine: Option<String>,
    pub session: Option<String>,
    pub task: Option<String>,
    pub repo: Option<String>,
    pub category: Option<String>,
    pub search: Option<String>,
    pub hours: Option<f64>,
    pub limit: usize,
}

pub async fn timeline(c: &Client, t: TimelineArgs, json: bool) -> Result<()> {
    let enc = crate::tasks::enc;
    let mut q = format!("limit={}", t.limit);
    for (k, v) in [("machine", &t.machine), ("session", &t.session), ("task", &t.task), ("repo", &t.repo), ("category", &t.category), ("q", &t.search)] {
        if let Some(v) = v {
            q.push_str(&format!("&{k}={}", enc(v)));
        }
    }
    if let Some(h) = t.hours {
        q.push_str(&format!("&since_ms={}", wh_core::now_ms().saturating_sub((h * 3_600_000.0) as u64)));
    }
    let list: Vec<AuditEntry> = c.get(&format!("/v1/audit?{q}")).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    if list.is_empty() {
        println!("Nothing matches.");
    }
    // Oldest first reads as a story; the newest is nearest the prompt.
    for e in list.iter().rev() {
        let ctx: Vec<&str> = [e.task.as_str(), e.repo.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
        println!("{} {:<8} {:<14} {}{}", crate::fmt::clock_time(e.ts_ms), clip(&e.machine_name, 8), clip(&e.by, 14), e.text, if ctx.is_empty() { String::new() } else { format!("  [{}]", ctx.join(" ")) });
    }
    Ok(())
}

pub async fn notify_test(c: &Client) -> Result<()> {
    let v: Value = c.post("/v1/notify/test", &serde_json::json!({})).await?;
    if v["sent"].as_bool().unwrap_or(false) {
        println!("Sent. Check your phone.");
    } else {
        println!("No phone channel is set up on this machine. Add to its config.toml:\n  [notify]\n  kind = \"ntfy\"            # or \"pushover\", \"webhook\"\n  url = \"https://ntfy.sh/<your topic>\"\nthen `wheelhouse restart`.");
    }
    Ok(())
}

pub async fn notify_pushover(c: &Client) -> Result<()> {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input)?;
    let mut lines = input.lines().map(|l| l.trim()).filter(|l| !l.is_empty());
    let (Some(token), Some(user)) = (lines.next(), lines.next()) else { anyhow::bail!("give the application token and the user key on standard input, one per line") };
    let _: Value = c.post("/v1/notify/pushover", &serde_json::json!({"token": token, "user": user})).await?;
    println!("Stored both keys in this machine's keystore.");
    Ok(())
}
