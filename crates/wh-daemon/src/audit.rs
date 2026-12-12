//! The audit timeline: what happened across the fleet, in order. Most of it
//! is the event log read back in plain words. Agents' hooks add the commands
//! they ran and the files they changed, and the daemon adds commits it sees.
//! Every entry is an event, signed by its machine and chained by hash.

use crate::Daemon;
use anyhow::Result;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use wh_core::api::AuditEntry;
use wh_core::{Author, Event};

pub const COMMAND: &str = "audit.command";
pub const FILE: &str = "audit.file";
pub const COMMIT: &str = "audit.commit";
/// How far back a search looks.
const SCAN: usize = 50_000;

/// Whether a setting's name says its value is a credential.
pub(crate) fn secret_name(name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        ["secret", "token", "password", "passwd", "pwd", "apikey", "api_key", "api-key", "auth", "credential", "private", "access_key", "access-key", "session_key", "cookie", "bearer", "signature"].iter().any(|w| n.contains(w)) || n.ends_with("_key") || n.ends_with("-key") || n == "key"
    }

/// Mask anything in `text` that looks like a secret, so it never enters the log:
/// values of variables and flags whose names say they are secret, bearer tokens,
/// credentials inside URLs, well-known key shapes, and long random-looking strings.
pub fn redact(text: &str) -> String {
    const MASK: &str = "[redacted]";
    let looks_random = |w: &str| {
        let core = w.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if core.len() < 24 || core.contains('/') && core.starts_with('/') {
            return false;
        }
        if !core.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '/' | '=' | '.')) {
            return false;
        }
        let (mut lower, mut upper, mut digit) = (0, 0, 0);
        for c in core.chars() {
            lower += c.is_ascii_lowercase() as u32;
            upper += c.is_ascii_uppercase() as u32;
            digit += c.is_ascii_digit() as u32;
        }
        // Hashes and keys mix classes; file names and words mostly do not.
        let hexish = core.len() >= 32 && core.chars().all(|c| c.is_ascii_hexdigit());
        hexish || (digit >= 3 && lower >= 3 && upper >= 3) || (core.len() >= 40 && digit >= 4 && (lower + upper) >= 8 && !core.contains('.') && !core.contains('/'))
    };
    let known_shape = |w: &str| {
        let w = w.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
        ["sk-", "sk_", "pk_live", "rk_live", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "xoxa-", "AKIA", "ASIA", "AIza", "eyJ", "tskey-", "npm_", "dop_v1_", "shpat_", "SG."].iter().any(|p| w.starts_with(p) && w.len() >= p.len() + 8)
    };
    let mut out: Vec<String> = Vec::new();
    let mut mask_next = false;
    for word in text.split(' ') {
        if mask_next && (word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic") || word.eq_ignore_ascii_case("token")) {
            out.push(word.to_string());
            continue;
        }
        // NAME = value and NAME: value, written with spaces
        if mask_next && (word == "=" || word == ":") {
            out.push(word.to_string());
            continue;
        }
        if mask_next && !word.is_empty() {
            mask_next = false;
            if !word.starts_with('-') {
                // A value at the end of a line keeps the line break after it.
                out.push(format!("{MASK}{}", word.find('\n').map(|i| &word[i..]).unwrap_or("")));
                continue;
            }
        }
        let bare = word.trim_matches(|c: char| matches!(c, '"' | '\''));
        // NAME=value and --flag=value
        if let Some((name, value)) = bare.split_once('=') {
            if !value.is_empty() && secret_name(name.trim_start_matches('-').rsplit(['.', ':']).next().unwrap_or(name)) {
                out.push(format!("{name}={MASK}"));
                continue;
            }
        }
        // --token value, and a setting named like a secret followed by its value; -p is too ambiguous to guess
        if (bare.starts_with("--") || (bare.contains('_') && !bare.contains('/') && !bare.contains('.'))) && secret_name(bare.trim_start_matches('-')) {
            mask_next = true;
            out.push(word.to_string());
            continue;
        }
        if bare.eq_ignore_ascii_case("bearer") || bare.eq_ignore_ascii_case("basic") || bare.eq_ignore_ascii_case("authorization:") || bare.eq_ignore_ascii_case("x-api-key:") {
            mask_next = true;
            out.push(word.to_string());
            continue;
        }
        // scheme://user:password@host
        if let Some((scheme, rest)) = word.split_once("://") {
            if let Some((cred, host)) = rest.split_once('@') {
                if cred.contains(':') && !cred.contains('/') {
                    out.push(format!("{scheme}://{MASK}@{host}"));
                    continue;
                }
            }
        }
        if known_shape(word) || word.split(['=', ':', '"', '\'', ',']).any(|part| known_shape(part) || looks_random(part)) {
            out.push(MASK.to_string());
            continue;
        }
        out.push(word.to_string());
    }
    let joined = out.join(" ");
    // Key material pasted inline.
    match joined.find("-----BEGIN") {
        Some(i) => format!("{}{MASK}", &joined[..i]),
        None => joined,
    }
}

pub fn clip(s: &str, max: usize) -> String {
    let one_line = s.replace(['\n', '\r'], " ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        format!("{}…", one_line.chars().take(max).collect::<String>())
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct Query {
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub repo: String,
    /// Words to look for.
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub since_ms: u64,
    #[serde(default)]
    pub until_ms: u64,
    #[serde(default)]
    pub limit: usize,
}

fn str_of<'a>(v: &'a serde_json::Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

/// The line a kind of event shows as, or None for events that are bookkeeping.
fn describe(ev: &Event, names: &HashMap<String, String>) -> Option<(&'static str, String)> {
    let pv: serde_json::Value = ev.payload_as().unwrap_or(serde_json::Value::Null);
    let p = &pv;
    let s = |k: &str| str_of(p, k).to_string();
    let name = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.chars().take(8).collect());
    let task = s("task");
    Some(match ev.kind.as_str() {
        "session.started" => ("session", format!("{} session started{}", s("agent"), if s("repo").is_empty() { String::new() } else { format!(" in {}@{}", s("repo"), s("branch")) })),
        "session.ended" => ("session", "session ended".into()),
        "session.state" => match str_of(p, "state") {
            "waiting" => ("session", format!("session stopped to wait for {}", if s("waiting_on").is_empty() { "the human".to_string() } else { s("waiting_on") })),
            "failed" => ("session", "session failed".into()),
            "done" => ("session", "session finished its turn".into()),
            _ => return None,
        },
        COMMAND => ("command", format!("ran: {}", s("cmd"))),
        FILE => ("file", format!("{} {}", if s("action") == "write" { "wrote" } else { "edited" }, s("path"))),
        COMMIT => ("commit", format!("committed {} on {}: {}", s("hash").chars().take(8).collect::<String>(), s("branch"), s("subject"))),
        "task.created" => ("task", format!("created task {task}: {}", s("title"))),
        "task.claimed" => ("task", format!("claimed {task}")),
        "task.released" => ("task", format!("released {task}{}", if s("reason").is_empty() { String::new() } else { format!(" ({})", s("reason")) })),
        "task.lapsed" => ("task", format!("{task}'s claim lapsed: its machine stopped renewing it")),
        "task.completed" => ("task", format!("{} {task}{}", if p["failed"].as_bool().unwrap_or(false) { "failed" } else { "completed" }, if s("summary").is_empty() { String::new() } else { format!(": {}", clip(&s("summary"), 160)) })),
        "task.commented" => ("task", format!("commented on {task}: {}", clip(&s("body"), 160))),
        "task.updated" => ("task", format!("changed {task}{}", p["fields"]["status"].as_str().map(|st| format!(" to {st}")).unwrap_or_default())),
        "task.deleted" => ("task", format!("deleted {task}")),
        "task.linked" => ("task", format!("linked {task} to {}", s("url"))),
        "task.handed_off" => ("handoff", format!("{task} moved to {}", name(str_of(p, "to_machine")))),
        "task.wip" => ("handoff", format!("copied work in progress on {task} to {}", name(str_of(p, "holder")))),
        "task.reassign" => ("handoff", format!("taking over {task} from a machine that went offline")),
        "task.reassign_failed" => ("handoff", format!("could not take over {task}")),
        "handoff.started" => ("handoff", format!("started sending a session to {}", name(str_of(p, "to")))),
        "handoff.completed" => ("handoff", "handoff completed".into()),
        "handoff.failed" => ("handoff", format!("handoff failed: {}", clip(&s("error"), 200))),
        "chat.posted" => ("chat", format!("said in {}: {}", if s("room").starts_with("dm:") { "a direct message".to_string() } else { s("room") }, clip(&s("body"), 200))),
        "job.added" => ("job", format!("added job \"{}\"", s("name"))),
        "update.sent" => ("fleet", format!("sent Wheelhouse {} to {}", s("build"), p["machines"].as_array().map(|a| a.iter().filter_map(|m| m.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default())),
        "update.applied" => ("fleet", format!("installed Wheelhouse {} sent by {}", s("build"), name(&s("from")))),
        "budget.set" => ("fleet", format!("set the spending limits to ${:.2} a day and ${:.2} a month", p["day_usd"].as_f64().unwrap_or(0.0), p["month_usd"].as_f64().unwrap_or(0.0))),
        "job.edited" => ("job", format!("changed job \"{}\": budget {} tokens", s("name"), p["budget_tokens"].as_u64().unwrap_or(0))),
        "job.removed" => ("job", format!("removed job {}", name(&[s("job"), s("id")].concat()))),
        "job.run.started" => ("job", format!("job {} started", name(str_of(p, "run")))),
        "job.run.finished" => ("job", format!("job {} {}{}", name(str_of(p, "run")), s("state"), if s("reason").is_empty() { String::new() } else { format!(" ({})", s("reason")) })),
        "drift.copied" => ("config", format!("copied {} from {} to {}{}", s("key"), name(&s("from")), name(&s("to")), if s("why") == "profile" { " (sync profile)" } else { "" })),
        "drift.standard" => ("config", if s("machine").is_empty() { format!("cleared the standard for {}", s("key")) } else { format!("marked {}'s copy of {} as the standard", name(&s("machine")), s("key")) }),
        "drift.profile" => ("config", format!("{} {} the sync profile", if p["on"] == true { "added" } else { "removed" }, if p["on"] == true { format!("{} to", s("key")) } else { format!("{} from", s("key")) })),
        "preview.shared" => ("link", format!("shared port {} {}{}{}: {}", p["port"], if p["public"] == true { "publicly" } else { "on the private network" }, if p["password"] == true { ", with a password" } else { "" }, if p["expires_ms"].as_u64().unwrap_or(0) > 0 { ", with an end time" } else { "" }, s("url"))),
        "preview.revoked" => ("link", format!("link {} ended ({})", s("id"), if s("reason").is_empty() { "revoked".to_string() } else { s("reason") })),
        "presence.route" => ("fleet", if s("at").is_empty() { format!("{} asks on its own screen to confirm it is the human", name(&s("machine"))) } else { format!("{} asks on {} to confirm it is the human", name(&s("machine")), name(&s("at"))) }),
        "key.copied" => ("key", format!("copied the key {} ({}) from {} to {}", s("name"), s("location"), name(&s("from")), name(&s("to")))),
        "alert.raised" => ("alert", format!("alert: {}", if s("title").is_empty() { s("text") } else { s("title") })),
        "alert.cleared" => ("alert", format!("alert cleared: {}", s("key").split(':').next().unwrap_or_default())),
        "alert.acked" => ("alert", "alert acknowledged".into()),
        "approval.requested" => ("approval", format!("asked permission (tier {}): {}", p["tier"], clip(&s("action"), 200))),
        "approval.answered" => ("approval", format!("permission {}: {}", s("id"), match str_of(p, "answer") {
            "allow" => "allowed",
            "deny" => "denied",
            "allow_task" => "allowed, and routine actions allowed for the rest of the task",
            "rule" => "allowed by the rule saved for this task",
            _ => "answered at the terminal",
        })),
        // An agent's proposal is named but not quoted: its words are for the review queue only.
        "memory.proposed" => ("memory", if ev.author.kind == "human" { format!("added memory {}: {}", s("id"), clip(&s("text"), 160)) } else { format!("proposed memory {} for review", s("id")) }),
        "memory.approved" => ("memory", format!("approved memory {}{}", s("id"), if s("text").is_empty() { "" } else { ", with changed words" })),
        "memory.rejected" => ("memory", format!("rejected memory {}", s("id"))),
        "memory.edited" => ("memory", format!("changed memory {}", s("id"))),
        "picture.set" => ("fleet", if str_of(p, "image").is_empty() { format!("removed the picture of {}", name(str_of(p, "machine"))) } else { format!("gave {} a picture", name(str_of(p, "machine"))) }),
        "memory.deleted" => ("memory", format!("deleted memory {}", s("id"))),
        "fleet.created" => ("fleet", format!("created the fleet \"{}\"", s("fleet_name"))),
        "machine.joined" => ("fleet", format!("{} joined the fleet", s("name"))),
        "machine.removed" => ("fleet", format!("removed {} from the fleet", name(str_of(p, "machine")))),
        "machine.tags" => ("fleet", "changed its role tags".into()),
        _ => return None,
    })
}

impl Daemon {
    /// The timeline, newest first.
    pub fn audit(&self, q: &Query) -> Result<Vec<AuditEntry>> {
        let names: HashMap<String, String> = self.members().map(|m| m.all.iter().map(|(id, m)| (id.clone(), m.name.clone())).collect()).unwrap_or_default();
        let limit = if q.limit == 0 { 200 } else { q.limit.min(2000) };
        let events = self.store.recent("", SCAN)?;
        // Jobs and their runs by name, so an entry reads "job \"Log review\" started".
        let mut names = names;
        for ev in events.iter().filter(|e| e.kind == "job.added" || e.kind == "job.run.claimed") {
            let p: serde_json::Value = ev.payload_as().unwrap_or(serde_json::Value::Null);
            if ev.kind == "job.added" {
                names.insert(str_of(&p, "id").to_string(), format!("\"{}\"", str_of(&p, "name")));
            } else if let Some(job) = names.get(str_of(&p, "job")).cloned() {
                names.insert(str_of(&p, "run").to_string(), job);
            }
        }
        // Where each session works and which task it holds, learned from the events themselves.
        let mut repo_of: HashMap<(String, String), String> = HashMap::new();
        let mut task_of: HashMap<(String, String), String> = HashMap::new();
        let block = |s: &str| s.split('#').next().unwrap_or(s).to_string();
        let mut rows: Vec<AuditEntry> = Vec::new();
        for ev in &events {
            let pv: serde_json::Value = ev.payload_as().unwrap_or(serde_json::Value::Null);
            let p = &pv;
            let session = if ev.author.kind == "session" { ev.author.id.clone() } else { [str_of(p, "session"), str_of(p, "id")].into_iter().find(|s| s.starts_with("block:") || s.starts_with("pid:")).unwrap_or_default().to_string() };
            let key = (ev.origin.clone(), block(&session));
            if ev.kind == "session.started" && !str_of(p, "repo").is_empty() {
                repo_of.insert(key.clone(), str_of(p, "repo").to_string());
            }
            if ev.kind == "task.claimed" && !session.is_empty() {
                task_of.insert(key.clone(), str_of(p, "task").to_string());
            }
            if ev.kind == "task.handed_off" {
                task_of.insert((str_of(p, "to_machine").to_string(), block(str_of(p, "to_session"))), str_of(p, "task").to_string());
            }
            let Some((category, text)) = describe(ev, &names) else { continue };
            let task = if !str_of(p, "task").is_empty() { str_of(p, "task").to_string() } else if session.is_empty() { String::new() } else { task_of.get(&key).cloned().unwrap_or_default() };
            let repo = if !str_of(p, "repo").is_empty() { str_of(p, "repo").to_string() } else { repo_of.get(&key).cloned().unwrap_or_default() };
            rows.push(AuditEntry {
                id: ev.id.clone(),
                ts_ms: wh_core::clock::id_ms(&ev.id).unwrap_or(0),
                machine_name: names.get(&ev.origin).cloned().unwrap_or_default(),
                machine: ev.origin.clone(),
                kind: ev.kind.clone(),
                category: category.into(),
                by: match ev.author.kind.as_str() {
                    "session" => format!("session {}", crate::chat::handle(&ev.author.id)),
                    k => k.to_string(),
                },
                session,
                task,
                repo,
                text,
            });
        }
        let needle = q.q.to_lowercase();
        let machine = q.machine.to_lowercase();
        let keep = |e: &AuditEntry| {
            (machine.is_empty() || e.machine_name.to_lowercase() == machine || e.machine.starts_with(&machine))
                && (q.session.is_empty() || e.session.contains(&q.session))
                && (q.task.is_empty() || e.task.eq_ignore_ascii_case(&q.task))
                && (q.repo.is_empty() || e.repo.eq_ignore_ascii_case(&q.repo))
                && (q.category.is_empty() || e.category == q.category)
                && (q.since_ms == 0 || e.ts_ms >= q.since_ms)
                && (q.until_ms == 0 || e.ts_ms <= q.until_ms)
                && (needle.is_empty() || e.text.to_lowercase().contains(&needle) || e.kind.contains(&needle))
        };
        Ok(rows.into_iter().rev().filter(keep).take(limit).collect())
    }

    /// An agent's hook says what its tool call did. Recorded with secrets masked.
    pub(crate) fn audit_tool(&self, session: &str, input: &serde_json::Value) -> Result<()> {
        if session.is_empty() || !self.initialized() {
            return Ok(());
        }
        let tool = str_of(input, "tool_name");
        let ti = &input["tool_input"];
        let cwd = str_of(input, "cwd");
        match tool {
            "Bash" => {
                let cmd = clip(&redact(str_of(ti, "command")), 400);
                if !cmd.is_empty() {
                    self.append(Author::session(session), COMMAND, &serde_json::json!({"cmd": cmd, "cwd": cwd, "repo": crate::usage::repo_of(cwd)}))?;
                }
            }
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                let path = [str_of(ti, "file_path"), str_of(ti, "notebook_path")].into_iter().find(|p| !p.is_empty()).unwrap_or_default();
                if !path.is_empty() {
                    let shown = path.strip_prefix(cwd).map(|p| p.trim_start_matches('/')).filter(|p| !p.is_empty()).unwrap_or(path);
                    self.append(Author::session(session), FILE, &serde_json::json!({"path": shown, "action": if tool == "Write" { "write" } else { "edit" }, "repo": crate::usage::repo_of(cwd)}))?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Notice commits made in the directories sessions work in.
pub(crate) async fn commits(d: Arc<Daemon>) {
    let mut heads: HashMap<String, String> = d.store.meta_get("audit-heads").ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    loop {
        tokio::time::sleep(d.cfg.timing.usage.min(std::time::Duration::from_secs(30))).await;
        if !d.initialized() {
            continue;
        }
        let sessions = d.sessions_now.lock().unwrap().clone();
        let mut changed = false;
        for s in sessions.iter().filter(|s| !s.cwd.is_empty()) {
            let dir = std::path::Path::new(&s.cwd);
            let Ok(line) = crate::handoff::git(dir, &["log", "-1", "--format=%H%x09%s"], &[]).await else { continue };
            let Some((hash, subject)) = line.split_once('\t') else { continue };
            let branch = crate::handoff::git(dir, &["symbolic-ref", "--short", "-q", "HEAD"], &[]).await.unwrap_or_default();
            let key = format!("{}@{branch}", s.cwd);
            match heads.get(&key) {
                Some(h) if h == hash => {}
                // The first look at a directory says where it stands, not that a commit was made.
                None => {
                    heads.insert(key, hash.to_string());
                    changed = true;
                }
                Some(_) => {
                    heads.insert(key, hash.to_string());
                    changed = true;
                    let ev = serde_json::json!({"hash": hash, "subject": clip(&redact(subject), 200), "branch": branch, "repo": s.repo});
                    if let Err(e) = d.append(Author::session(&s.id), COMMIT, &ev) {
                        tracing::warn!("recording a commit: {e}");
                    }
                }
            }
        }
        if changed {
            heads.retain(|k, _| sessions.iter().any(|s| k.starts_with(&format!("{}@", s.cwd))));
            let _ = d.store.meta_set("audit-heads", &serde_json::to_string(&heads).unwrap_or_default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_masked_and_ordinary_commands_are_not() {
        for (input, must_not, must) in [
            ("curl -H 'Authorization: Bearer abc123def456ghi789' https://api.example.com/v1", "abc123def456ghi789", "https://api.example.com/v1"),
            ("STRIPE_SECRET_KEY=sk_live_51Hxxxxxxxxxxxxxxxx npm run deploy", "sk_live_51H", "npm run deploy"),
            ("export API_TOKEN=\"hunter2hunter2\"", "hunter2", "API_TOKEN="),
            ("gh auth login --with-token ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789", "ghp_AbCd", "gh auth login"),
            ("mysql --password hunter2 -u root", "hunter2", "-u root"),
            ("git clone https://chris:s3cr3tpass@github.com/x/y.git", "s3cr3tpass", "github.com/x/y.git"),
            ("aws configure set aws_secret_access_key wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "wJalrXUtnFEMI", "aws configure"),
            ("echo eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc", "eyJhbGci", "echo"),
            ("echo '-----BEGIN PRIVATE KEY----- MIIEvQIBADANBg' > k.pem", "MIIEvQ", "echo"),
            ("psql postgres://app:Pa55w0rdPa55@db.internal:5432/app", "Pa55w0rd", "db.internal:5432/app"),
        ] {
            let out = redact(input);
            assert!(!out.contains(must_not), "{input} -> {out}");
            assert!(out.contains(must), "{input} -> {out}");
        }
        for plain in ["cargo test -p wh-daemon --test fleet", "git commit -m 'Add the audit timeline'", "ls -la /Users/alex/Code/wheelhouse/crates/wh-daemon/src", "npm install --save-dev typescript@5.4.2", "git checkout 5edbeac", "rm -rf node_modules/.cache/babel-loader"] {
            assert_eq!(redact(plain), plain);
        }
    }
}

impl Daemon {
    /// Look for the given strings in everything this machine holds of the fleet's
    /// log and shared state. For checking, with planted test values, that no
    /// secret was ever recorded. Returns (events searched, state entries searched, where found).
    pub fn log_scan(&self, needles: &[String]) -> Result<(usize, usize, Vec<String>)> {
        let needles: Vec<&String> = needles.iter().filter(|n| n.len() >= 6).collect();
        let events = self.store.recent("", usize::MAX / 2)?;
        let state = self.store.state_all()?;
        let mut found = Vec::new();
        for ev in &events {
            if needles.iter().any(|n| ev.payload.get().contains(n.as_str())) {
                found.push(format!("event {} ({})", ev.id, ev.kind));
            }
        }
        for (e, _) in &state {
            if needles.iter().any(|n| e.value.get().contains(n.as_str())) {
                found.push(format!("shared state \"{}\" from {}", e.key, e.origin.chars().take(8).collect::<String>()));
            }
        }
        Ok((events.len(), state.len(), found))
    }
}
