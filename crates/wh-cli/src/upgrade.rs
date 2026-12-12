//! Moving this machine to a newer release.
//!
//! `wheelhouse upgrade` asks GitHub which release is the latest and, when it
//! is newer than this build, runs the same installer a new machine uses:
//! download, check against the published checksum, replace the programs
//! where they are, restart the daemon. Nothing here needs the daemon to be
//! running, so it also repairs a machine whose daemon will not start.

use anyhow::{Context, Result, bail};
use std::io::Write;
use std::process::{Command, Stdio};

const LATEST: &str = "https://github.com/Elm-Creek/wheelhouse/releases/latest";
const THIS: &str = env!("CARGO_PKG_VERSION");

/// "v0.3.1" or "0.3.1" as numbers, for comparing.
fn parse(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches('v');
    let core = v.split(['-', '+']).next()?;
    let parts: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

fn tag_ok(tag: &str) -> bool {
    tag.starts_with('v')
        && tag.len() <= 32
        && parse(tag).is_some()
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// The tag of the latest release: where GitHub's "latest" address leads.
fn latest() -> Result<String> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--tlsv1.2",
            "-m",
            "30",
            "-o",
            "/dev/null",
            "-w",
            "%{url_effective}",
            LATEST,
        ])
        .output()
        .context("curl is needed to look for a newer release")?;
    if !out.status.success() {
        bail!("could not reach GitHub to look for a newer release");
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let tag = url.rsplit('/').next().unwrap_or_default().to_string();
    if !url.contains("/releases/tag/") || !tag_ok(&tag) {
        bail!("GitHub did not name a release ({url})");
    }
    Ok(tag)
}

pub fn run(check: bool, version: Option<String>) -> Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let dir = exe
        .parent()
        .context("this program has no folder")?
        .to_path_buf();
    let brew = dir.components().any(|c| c.as_os_str() == "Cellar");

    let want = match version {
        Some(v) => {
            let v = if v.starts_with('v') {
                v
            } else {
                format!("v{v}")
            };
            if !tag_ok(&v) {
                bail!("{v} is not a release name; they look like v0.1.0");
            }
            Some(v)
        }
        None => None,
    };
    let tag = match &want {
        Some(v) => v.clone(),
        None => latest()?,
    };
    let newer = parse(&tag) > parse(THIS);
    println!(
        "This machine runs Wheelhouse {THIS}. {} is {tag}.",
        if want.is_some() {
            "The release asked for"
        } else {
            "The latest release"
        }
    );
    if want.is_none() && !newer {
        println!("Nothing to do.");
        return Ok(());
    }
    if check {
        if newer {
            println!("Run 'wheelhouse upgrade' to install it.");
        }
        return Ok(());
    }
    if brew {
        println!("This install is managed by Homebrew. Upgrade it with:");
        println!("  brew upgrade wheelhouse && wheelhouse install");
        return Ok(());
    }

    let mut child = Command::new("/bin/sh")
        .args(["-s"])
        .env("WHEELHOUSE_VERSION", &tag)
        .env("WHEELHOUSE_BIN", &dir)
        .env("WHEELHOUSE_UPGRADE", "1")
        .stdin(Stdio::piped())
        .spawn()
        .context("starting the installer")?;
    child
        .stdin
        .take()
        .context("no way to hand over the installer")?
        .write_all(include_str!("../../../scripts/get.sh").as_bytes())?;
    if !child.wait()?.success() {
        bail!(
            "the upgrade did not finish; the programs in {} are unchanged unless it says otherwise above",
            dir.display()
        );
    }
    println!();
    println!(
        "To bring your other machines of the same kind to this build: wheelhouse update-fleet"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(parse("v0.10.0") > parse("0.9.3"));
        assert!(parse("v1.0.0") > parse("v0.99.99"));
        assert_eq!(parse("v0.1.0"), parse("0.1.0"));
        assert_eq!(parse("v0.2.0-rc1"), Some(vec![0, 2, 0]));
        assert_eq!(parse("latest"), None);
    }

    #[test]
    fn only_release_names_reach_the_installer() {
        assert!(tag_ok("v0.1.0"));
        assert!(!tag_ok("0.1.0"));
        assert!(!tag_ok("v0.1.0; rm -rf ~"));
        assert!(!tag_ok("v0.1.0/../../x"));
        assert!(!tag_ok("vlatest"));
    }
}
