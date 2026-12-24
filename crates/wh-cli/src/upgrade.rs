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

use wh_core::release::{LATEST, numbers as parse, tag_ok};

const THIS: &str = env!("CARGO_PKG_VERSION");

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
    let Some(tag) = wh_core::release::tag_of(&url) else {
        bail!("GitHub did not name a release ({url})");
    };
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
