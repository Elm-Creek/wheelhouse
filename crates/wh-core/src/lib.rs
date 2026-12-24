//! Shared types for Wheelhouse: machine keys, hybrid logical clock ids,
//! signed hash-chained events, unchained "latest state" entries, and the
//! view types the daemon serves to clients.

pub mod api;
pub mod clock;
pub mod event;
pub mod keys;
pub mod paths;
pub mod release;

pub use clock::Clock;
pub use event::{Author, EphEntry, Event, GENESIS_PREV};
pub use keys::MachineKey;

/// A machine is identified by the hex of its ed25519 public key.
pub type MachineId = String;

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("bad key material: {0}")]
    Key(String),
    #[error("invalid event: {0}")]
    Invalid(String),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("os random source");
    b
}

/// Map a program name, as a process or a status report gives it, to an agent type.
pub fn agent_type(name: &str) -> Option<&'static str> {
    let base = name.rsplit('/').next().unwrap_or(name).trim_start_matches('-').to_ascii_lowercase();
    match base.as_str() {
        "claude" | "claude-code" => Some("claude-code"),
        "codex" | "codex-cli" => Some("codex"),
        "gemini" | "gemini-cli" => Some("gemini"),
        "opencode" => Some("opencode"),
        "aider" => Some("aider"),
        _ => None,
    }
}

/// The agent a whole command line runs. Many agents are scripts, so the
/// program named first is an interpreter (`node /usr/lib/node_modules/@openai/codex/bin/codex.js`)
/// and the agent is the script it was given. Erring towards "an agent" is the
/// safe side: an agent is never taken for the person.
pub fn agent_of_command<S: AsRef<str>>(args: &[S]) -> Option<&'static str> {
    const INTERPRETERS: [&str; 10] = ["node", "nodejs", "bun", "deno", "sh", "bash", "zsh", "env", "npx", "bunx"];
    const PACKAGES: [(&str, &str); 5] = [
        ("/@anthropic-ai/claude-code/", "claude-code"),
        ("/@openai/codex/", "codex"),
        ("/@google/gemini-cli/", "gemini"),
        ("/opencode-ai/", "opencode"),
        ("/aider-chat/", "aider"),
    ];
    let first = args.first()?.as_ref();
    if let Some(a) = agent_type(first) {
        return Some(a);
    }
    let base = first.rsplit('/').next().unwrap_or(first).trim_start_matches('-').to_ascii_lowercase();
    if !INTERPRETERS.contains(&base.as_str()) && !base.starts_with("python") {
        return None;
    }
    // The script is among the first words that are not options.
    for word in args[1..].iter().map(|a| a.as_ref()).filter(|a| !a.starts_with('-')).take(3) {
        let name = word.rsplit('/').next().unwrap_or(word);
        let stem = [".js", ".mjs", ".cjs", ".ts", ".py"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(name);
        if let Some(a) = agent_type(stem) {
            return Some(a);
        }
        if let Some((_, a)) = PACKAGES.iter().find(|(dir, _)| word.contains(dir)) {
            return Some(a);
        }
    }
    None
}

#[cfg(test)]
mod agent_command_tests {
    use super::agent_of_command as of;

    #[test]
    fn agents_run_through_an_interpreter_are_recognised() {
        assert_eq!(of(&["claude", "--resume"]), Some("claude-code"));
        assert_eq!(of(&["node", "/usr/local/bin/codex", "--full-auto"]), Some("codex"));
        assert_eq!(of(&["node", "--no-warnings", "/opt/lib/node_modules/@google/gemini-cli/dist/index.js"]), Some("gemini"));
        assert_eq!(of(&["/usr/bin/env", "node", "/x/lib/node_modules/@anthropic-ai/claude-code/cli.js"]), Some("claude-code"));
        assert_eq!(of(&["/opt/homebrew/bin/python3.12", "/Users/a/.local/bin/aider"]), Some("aider"));
        assert_eq!(of(&["bun", "run", "/x/opencode.ts"]), Some("opencode"));
    }

    #[test]
    fn other_programs_are_not_agents() {
        assert_eq!(of(&["node", "server.js"]), None);
        assert_eq!(of(&["-zsh"]), None);
        assert_eq!(of(&["vim", "/src/codex"]), None);
        assert_eq!(of(&["/bin/sh", "-c", "cargo test"]), None);
        assert_eq!(of::<&str>(&[]), None);
    }
}
