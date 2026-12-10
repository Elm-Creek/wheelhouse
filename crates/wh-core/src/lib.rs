//! Shared types for Wheelhouse: machine keys, hybrid logical clock ids,
//! signed hash-chained events, unchained "latest state" entries, and the
//! view types the daemon serves to clients.

pub mod api;
pub mod clock;
pub mod event;
pub mod keys;
pub mod paths;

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
