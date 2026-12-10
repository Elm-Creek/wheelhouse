//! Token usage, read from the records each agent keeps on disk.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
}
