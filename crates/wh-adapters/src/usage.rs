//! Token usage, read from the records each agent keeps on disk.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use wh_core::api::Tokens;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Tokens the session has been billed for processing: input, output and
    /// cache writes. Cache reads are counted separately; they repeat every
    /// turn and cost a tenth as much.
    pub tokens: u64,
    pub cache_read: u64,
    /// The last thing the agent said.
    pub last_text: String,
}

/// Where Claude Code keeps the transcripts of sessions started in `cwd`.
pub fn claude_dir(cwd: &Path) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let real = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let slug: String = real.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    Some(home.join(".claude/projects").join(slug))
}

/// Usage of the Claude Code sessions in `cwd` whose transcripts changed at or after `since_ms`.
pub fn claude(cwd: &Path, since_ms: u64) -> Option<Usage> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for e in std::fs::read_dir(claude_dir(cwd)?).ok()?.flatten() {
        let p = e.path();
        let Ok(modified) = e.metadata().and_then(|m| m.modified()) else { continue };
        let ms = modified.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        if p.extension().is_some_and(|x| x == "jsonl") && ms >= since_ms {
            files.push((modified, p));
        }
    }
    files.sort();
    let mut texts = Vec::new();
    for (_, f) in &files {
        texts.push(std::fs::read_to_string(f).ok()?);
    }
    Some(parse_claude(texts.iter().map(|s| s.as_str())))
}

/// A response is written several times as it streams; the last copy of each
/// message id has its final counts.
pub fn parse_claude<'a>(transcripts: impl Iterator<Item = &'a str>) -> Usage {
    let mut per_message: HashMap<String, (u64, u64)> = HashMap::new();
    let mut last_text = String::new();
    let mut n = 0u64;
    for text in transcripts {
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            if v["type"] != "assistant" {
                continue;
            }
            let m = &v["message"];
            let u = &m["usage"];
            let get = |k: &str| u[k].as_u64().unwrap_or(0);
            n += 1;
            let id = m["id"].as_str().map(|s| s.to_string()).unwrap_or_else(|| format!("line-{n}"));
            per_message.insert(id, (get("input_tokens") + get("output_tokens") + get("cache_creation_input_tokens"), get("cache_read_input_tokens")));
            if let Some(parts) = m["content"].as_array() {
                let said: Vec<&str> = parts.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect();
                if !said.is_empty() {
                    last_text = said.join("\n");
                }
            }
        }
    }
    Usage { tokens: per_message.values().map(|v| v.0).sum(), cache_read: per_message.values().map(|v| v.1).sum(), last_text }
}

/// Everything one agent session's record says about its token use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileUsage {
    /// "claude-code" or "codex".
    pub agent: String,
    /// The agent's own session id.
    pub session: String,
    pub cwd: String,
    /// The model of the latest response.
    pub model: String,
    pub total: Tokens,
    /// (local day, model) -> tokens.
    pub days: BTreeMap<(String, String), Tokens>,
    /// (time, tokens) of each response, for windows such as "the last five hours".
    pub points: Vec<(u64, u64)>,
    pub first_ms: u64,
    pub last_ms: u64,
    /// Codex writes the account's limits beside each count.
    pub rate_limits: Option<serde_json::Value>,
    /// Skill name -> times the agent loaded it.
    pub skills: BTreeMap<String, u32>,
}

fn ts_ms(v: &serde_json::Value) -> u64 {
    v["timestamp"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp_millis().max(0) as u64).unwrap_or(0)
}

pub fn local_day(ms: u64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms as i64).single().map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

fn claude_lines(text: &str, per_message: &mut HashMap<String, (u64, String, Tokens)>, out: &mut FileUsage, n: &mut u64) {
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if out.cwd.is_empty() {
            if let Some(c) = v["cwd"].as_str() {
                out.cwd = c.to_string();
            }
        }
        if v["type"] != "assistant" {
            continue;
        }
        let m = &v["message"];
        for block in m["content"].as_array().into_iter().flatten() {
            if block["type"] == "tool_use" && block["name"] == "Skill" {
                if let Some(skill) = block["input"]["skill"].as_str() {
                    *out.skills.entry(skill.to_string()).or_default() += 1;
                }
            }
        }
        let u = &m["usage"];
        if !u.is_object() {
            continue;
        }
        let get = |k: &str| u[k].as_u64().unwrap_or(0);
        *n += 1;
        let id = m["id"].as_str().map(|s| s.to_string()).unwrap_or_else(|| format!("line-{n}"));
        let model = m["model"].as_str().unwrap_or_default().to_string();
        // Errors and other made-up replies carry no real counts.
        if model == "<synthetic>" {
            continue;
        }
        let t = Tokens { input: get("input_tokens"), output: get("output_tokens"), cache_write: get("cache_creation_input_tokens"), cache_read: get("cache_read_input_tokens"), cache_write_1h: u["cache_creation"]["ephemeral_1h_input_tokens"].as_u64().unwrap_or(0) };
        per_message.insert(id, (ts_ms(&v), model, t));
    }
}

/// One Claude Code transcript, with the transcripts of the subagents it started.
/// A response is written once per content block as it streams; the last copy
/// of each message id has its final counts.
pub fn claude_file(path: &Path) -> Option<FileUsage> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut out = FileUsage { agent: "claude-code".into(), session: path.file_stem()?.to_string_lossy().into_owned(), ..Default::default() };
    let mut per_message = HashMap::new();
    let mut n = 0;
    claude_lines(&text, &mut per_message, &mut out, &mut n);
    let main_last = per_message.values().max_by_key(|v| v.0).map(|v| v.1.clone()).unwrap_or_default();
    let subagents = path.with_extension("").join("subagents");
    let mut stack = vec![subagents];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "jsonl") {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    claude_lines(&t, &mut per_message, &mut out, &mut n);
                }
            }
        }
    }
    out.model = main_last;
    for (ms, model, t) in per_message.into_values() {
        out.total.add(&t);
        out.days.entry((local_day(ms), model)).or_default().add(&t);
        out.points.push((ms, t.total()));
        out.first_ms = if out.first_ms == 0 { ms } else { out.first_ms.min(ms) };
        out.last_ms = out.last_ms.max(ms);
    }
    out.points.sort();
    Some(out)
}

/// One Codex session file. Codex writes a running total after each response;
/// the difference between two totals is what that response used.
pub fn codex_file(path: &Path) -> Option<FileUsage> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut out = FileUsage { agent: "codex".into(), ..Default::default() };
    let mut prev = Tokens::default();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let p = &v["payload"];
        match v["type"].as_str().unwrap_or_default() {
            "session_meta" => {
                out.session = p["id"].as_str().unwrap_or_default().to_string();
                out.cwd = p["cwd"].as_str().unwrap_or_default().to_string();
            }
            "turn_context" => {
                if let Some(m) = p["model"].as_str() {
                    out.model = m.to_string();
                }
            }
            "event_msg" if p["type"] == "token_count" => {
                if p["rate_limits"].is_object() {
                    out.rate_limits = Some(p["rate_limits"].clone());
                }
                let u = &p["info"]["total_token_usage"];
                if !u.is_object() {
                    continue;
                }
                let get = |k: &str| u[k].as_u64().unwrap_or(0);
                // Codex counts cached input inside input; keep them apart as Claude Code does.
                let cached = get("cached_input_tokens");
                let now = Tokens { input: get("input_tokens").saturating_sub(cached), output: get("output_tokens"), cache_write: get("cache_write_input_tokens"), cache_read: cached, cache_write_1h: 0 };
                let d = Tokens {
                    input: now.input.saturating_sub(prev.input),
                    output: now.output.saturating_sub(prev.output),
                    cache_write: now.cache_write.saturating_sub(prev.cache_write),
                    cache_read: now.cache_read.saturating_sub(prev.cache_read),
                    cache_write_1h: 0,
                };
                // A total that went down means the count started again; take it as it stands.
                let d = if now.total() < prev.total() { now } else { d };
                prev = now;
                if d.is_zero() {
                    continue;
                }
                let ms = ts_ms(&v);
                out.total.add(&d);
                out.days.entry((local_day(ms), out.model.clone())).or_default().add(&d);
                out.points.push((ms, d.total()));
                out.first_ms = if out.first_ms == 0 { ms } else { out.first_ms.min(ms) };
                out.last_ms = out.last_ms.max(ms);
            }
            _ => {}
        }
    }
    if out.session.is_empty() {
        out.session = path.file_stem()?.to_string_lossy().into_owned();
    }
    Some(out)
}

/// Session record files under `dir` changed at or after `since_ms`: (path, modified, size).
pub fn recent_files(dir: &Path, since_ms: u64, max_depth: usize) -> Vec<(PathBuf, u64, u64)> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                if depth < max_depth {
                    stack.push((p, depth + 1));
                }
            } else if p.extension().is_some_and(|x| x == "jsonl") {
                let ms = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
                if ms >= since_ms {
                    out.push((p, ms, meta.len()));
                }
            }
        }
    }
    out
}

/// API list prices in dollars per million tokens: (input, output, cache write, cache read).
/// Matched by the start of the model id, longest first.
pub fn price(model: &str, table: &[(String, [f64; 4])]) -> Option<[f64; 4]> {
    table.iter().filter(|(k, _)| model.starts_with(k.as_str())).max_by_key(|(k, _)| k.len()).map(|(_, p)| *p)
}

pub fn cost(t: &Tokens, p: [f64; 4]) -> f64 {
    // A cache write kept for an hour costs twice the input price; the table holds the five-minute price.
    let hour = t.cache_write_1h.min(t.cache_write);
    (t.input as f64 * p[0] + t.output as f64 * p[1] + (t.cache_write - hour) as f64 * p[2] + hour as f64 * p[0] * 2.0 + t.cache_read as f64 * p[3]) / 1e6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_message_once_and_keeps_the_last_words() {
        let t = r#"{"type":"user","message":{"content":"hi"}}
{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":10,"output_tokens":1,"cache_creation_input_tokens":100,"cache_read_input_tokens":5},"content":[{"type":"text","text":"thinking"}]}}
{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":10,"output_tokens":40,"cache_creation_input_tokens":100,"cache_read_input_tokens":5},"content":[{"type":"tool_use","name":"Bash"}]}}
not json
{"type":"assistant","message":{"id":"m2","usage":{"input_tokens":3,"output_tokens":7,"cache_read_input_tokens":900},"content":[{"type":"text","text":"All done."}]}}"#;
        let u = parse_claude([t].into_iter());
        assert_eq!(u.tokens, 150 + 10);
        assert_eq!(u.cache_read, 905);
        assert_eq!(u.last_text, "All done.");
    }

    #[test]
    fn claude_file_counts_subagents_and_skips_synthetic() {
        let dir = std::env::temp_dir().join(format!("wh-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("s1/subagents")).unwrap();
        std::fs::write(dir.join("s1.jsonl"), r#"{"type":"user","cwd":"/r/a","message":{"content":"hi"}}
{"type":"assistant","timestamp":"2026-12-10T10:00:00Z","message":{"id":"m1","model":"claude-x","usage":{"input_tokens":10,"output_tokens":1,"cache_creation_input_tokens":100,"cache_read_input_tokens":5}}}
{"type":"assistant","timestamp":"2026-12-10T10:00:01Z","message":{"id":"m1","model":"claude-x","usage":{"input_tokens":10,"output_tokens":40,"cache_creation_input_tokens":100,"cache_read_input_tokens":5}}}
{"type":"assistant","timestamp":"2026-12-10T10:00:02Z","message":{"id":"e1","model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0}}}
"#).unwrap();
        std::fs::write(dir.join("s1/subagents/agent-a.jsonl"), r#"{"type":"assistant","timestamp":"2026-12-10T10:00:03Z","message":{"id":"m9","model":"claude-y","usage":{"input_tokens":1,"output_tokens":2}}}"#).unwrap();
        let u = claude_file(&dir.join("s1.jsonl")).unwrap();
        assert_eq!(u.total, Tokens { input: 11, output: 42, cache_write: 100, cache_read: 5, cache_write_1h: 0 });
        assert_eq!((u.session.as_str(), u.cwd.as_str(), u.model.as_str()), ("s1", "/r/a", "claude-x"));
        assert_eq!(u.days.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_file_takes_differences_of_running_totals() {
        let dir = std::env::temp_dir().join(format!("wh-usage-cx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("rollout-x.jsonl");
        std::fs::write(&f, r#"{"timestamp":"2026-09-07T20:15:35Z","type":"session_meta","payload":{"id":"abc","cwd":"/r/b"}}
{"timestamp":"2026-09-07T20:15:36Z","type":"turn_context","payload":{"model":"gpt-x"}}
{"timestamp":"2026-09-07T20:15:38Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":80,"output_tokens":7}},"rate_limits":{"primary":{"used_percent":12.0,"window_minutes":300,"resets_at":1788830136}}}}
{"timestamp":"2026-09-07T20:15:39Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":80,"output_tokens":7}}}}
{"timestamp":"2026-09-07T20:16:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":250,"cached_input_tokens":180,"output_tokens":20}}}}
"#).unwrap();
        let u = codex_file(&f).unwrap();
        assert_eq!(u.total, Tokens { input: 70, output: 20, cache_write: 0, cache_read: 180, cache_write_1h: 0 });
        assert_eq!((u.session.as_str(), u.cwd.as_str(), u.model.as_str()), ("abc", "/r/b", "gpt-x"));
        assert_eq!(u.points.len(), 2);
        assert!(u.rate_limits.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prices_match_the_longest_prefix() {
        let table = vec![("claude-".to_string(), [1.0, 2.0, 3.0, 4.0]), ("claude-opus".to_string(), [10.0, 20.0, 30.0, 40.0])];
        assert_eq!(price("claude-opus-5", &table).unwrap()[0], 10.0);
        assert_eq!(price("claude-haiku", &table).unwrap()[0], 1.0);
        assert!(price("gpt-x", &table).is_none());
        assert_eq!(cost(&Tokens { input: 1_000_000, output: 500_000, ..Default::default() }, [1.0, 2.0, 3.0, 4.0]), 2.0);
    }
}
