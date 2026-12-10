//! Everything that touches the world outside the daemon sits behind a small
//! interface here, so each can be replaced: the terminal layer that hosts
//! agent sessions (Rex), the private network (Tailscale), the place secrets
//! are kept (the system keychain), and the machine's own vital signs.

pub mod keystore;
pub mod links;
pub mod metrics;
pub mod network;
pub mod sessions;

use std::time::Duration;
use tokio::process::Command;

/// Run a command and return its stdout, failing on a non-zero exit or timeout.
pub(crate) async fn run(program: &str, args: &[&str], timeout: Duration) -> anyhow::Result<String> {
    let fut = Command::new(program).args(args).stdin(std::process::Stdio::null()).kill_on_drop(true).output();
    let out = tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| anyhow::anyhow!("{program} timed out"))?
        .map_err(|e| anyhow::anyhow!("{program}: {e}"))?;
    if !out.status.success() {
        anyhow::bail!("{program} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Find a program on PATH or in the places a login shell would add. A daemon
/// started by launchd gets a bare PATH, so look further than it does.
pub fn find_program(name: &str) -> Option<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::PathBuf::from(home);
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".cargo/bin"));
    }
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/Applications/Tailscale.app/Contents/MacOS"] {
        dirs.push(d.into());
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}
