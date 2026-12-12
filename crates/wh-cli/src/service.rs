//! Running the daemon as a per-user service: a LaunchAgent on macOS, a
//! systemd user unit on Linux. Per-user, because the daemon needs the user's
//! keychain and the user's Rex server.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

const LABEL: &str = "ai.getwheelhouse.wheelhoused";
/// The name the service had up to 0.1.0. An install or uninstall clears it away.
#[allow(dead_code)]
const OLD_LABEL: &str = "dev.wheelhouse.wheelhoused";

fn daemon_binary() -> Result<PathBuf> {
    let me = std::env::current_exe()?.canonicalize()?;
    let beside = me.with_file_name("wheelhoused");
    if beside.is_file() {
        return Ok(stable_path(&beside));
    }
    bail!("wheelhoused was not found next to {}; install both programs in the same directory", me.display())
}

/// Homebrew keeps each version in its own folder and a link that always
/// points at the current one. The service must name the link, or an upgrade
/// would leave it starting a program that is gone.
fn stable_path(p: &Path) -> PathBuf {
    let parts: Vec<_> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if let Some(i) = parts.iter().position(|c| c == "Cellar") {
        if parts.len() > i + 2 {
            let mut prefix: PathBuf = parts[..i].iter().collect();
            prefix.push("opt");
            prefix.push(&parts[i + 1]);
            let link = parts[i + 3..].iter().fold(prefix, |a, c| a.join(c));
            if link.is_file() {
                return link;
            }
        }
    }
    p.to_path_buf()
}

/// macOS: give the daemon this machine's fixed local signature, so the
/// keychain sees every build as the same program. A build that already
/// carries a Developer ID signature is left as it is.
#[cfg(target_os = "macos")]
fn sign(bin: &Path) {
    use std::io::Write;
    let run = || -> Result<()> {
        let mut child = Command::new("/bin/sh").args(["-s", "--"]).arg(bin).arg(LABEL).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn()?;
        child.stdin.take().context("no stdin")?.write_all(include_str!("../../../scripts/sign.sh").as_bytes())?;
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(())
    };
    if let Err(e) = run() {
        println!("Could not sign the daemon ({e}). It still runs; the keychain may ask again after each upgrade.");
    }
}

fn sh(cmd: &mut Command) -> Result<(bool, String)> {
    let out = cmd.output().with_context(|| format!("running {:?}", cmd.get_program()))?;
    Ok((out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).trim().to_string()))
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;

    fn plist_of(label: &str) -> PathBuf {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/LaunchAgents").join(format!("{label}.plist"))
    }

    fn plist_path() -> PathBuf {
        plist_of(LABEL)
    }

    /// Stop and forget the service under its earlier name, so two daemons never run side by side.
    fn clear_old(domain: &str) {
        let old = plist_of(OLD_LABEL);
        if old.exists() {
            let _ = sh(Command::new("/bin/launchctl").args(["bootout", &format!("{domain}/{OLD_LABEL}")]));
            let _ = std::fs::remove_file(old);
        }
    }

    fn domain() -> Result<String> {
        let (_, uid) = sh(Command::new("/usr/bin/id").arg("-u"))?;
        Ok(format!("gui/{uid}"))
    }

    pub fn install(home: &Path) -> Result<()> {
        let bin = daemon_binary()?;
        std::fs::create_dir_all(home)?;
        super::sign(&bin);
        // launchd starts programs with a bare PATH; pass on the one that can
        // find rex, tailscale and git.
        let path = super::service_path();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array><string>{bin}</string><string>--home</string><string>{home}</string></array>
  <key>EnvironmentVariables</key>
  <dict><key>PATH</key><string>{path}</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ProcessType</key><string>Background</string>
  <key>StandardErrorPath</key><string>{log}</string>
  <key>StandardOutPath</key><string>{log}</string>
</dict>
</plist>
"#,
            bin = xml(&bin.to_string_lossy()),
            home = xml(&home.to_string_lossy()),
            path = xml(&path),
            log = xml(&wh_core::paths::log(home).to_string_lossy()),
        );
        let p = plist_path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        let domain = domain()?;
        clear_old(&domain);
        // Replace a running copy so an upgrade takes effect.
        let _ = sh(Command::new("/bin/launchctl").args(["bootout", &format!("{domain}/{LABEL}")]));
        if let Err(e) = std::fs::write(&p, plist) {
            let dir = p.parent().unwrap().display();
            bail!("cannot write {}: {e}. If {dir} belongs to root, fix it with: sudo chown $(whoami) \"{dir}\"", p.display());
        }
        // Unloading the old copy takes a moment, and loading fails until it is gone.
        let mut tries = 0;
        loop {
            let (ok, out) = sh(Command::new("/bin/launchctl").args(["bootstrap", &domain]).arg(&p))?;
            if ok {
                break;
            }
            tries += 1;
            if tries == 20 {
                bail!("launchctl could not start the daemon: {out}");
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        println!("wheelhoused is installed and will start at login.");
        println!("  program  {}", bin.display());
        println!("  log      {}", wh_core::paths::log(home).display());
        Ok(())
    }

    pub fn uninstall() -> Result<()> {
        let domain = domain()?;
        clear_old(&domain);
        let _ = sh(Command::new("/bin/launchctl").args(["bootout", &format!("{domain}/{LABEL}")]));
        let _ = std::fs::remove_file(plist_path());
        println!("wheelhoused is stopped and will no longer start at login. Its data was kept.");
        Ok(())
    }

    pub fn restart() -> Result<()> {
        let (ok, out) = sh(Command::new("/bin/launchctl").args(["kickstart", "-k", &format!("{}/{LABEL}", domain()?)]))?;
        if !ok {
            bail!("could not restart the daemon: {out}. Is it installed? Run `wheelhouse install`.");
        }
        println!("wheelhoused restarted.");
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;

    fn unit_path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
        base.join("systemd/user/wheelhoused.service")
    }

    fn systemctl(args: &[&str]) -> Result<()> {
        let (ok, out) = sh(Command::new("systemctl").arg("--user").args(args))?;
        if !ok {
            bail!("systemctl --user {}: {out}", args.join(" "));
        }
        Ok(())
    }

    pub fn install(home: &Path) -> Result<()> {
        let bin = daemon_binary()?;
        std::fs::create_dir_all(home)?;
        let unit = format!(
            "[Unit]\nDescription=Wheelhouse daemon ({LABEL})\nAfter=network-online.target\n\n[Service]\nExecStart=\"{}\" --home \"{}\"\nEnvironment=PATH={}\nRestart=always\nRestartSec=2\n\n[Install]\nWantedBy=default.target\n",
            bin.display(),
            home.display(),
            super::service_path()
        );
        let p = unit_path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, unit)?;
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", "--now", "wheelhoused.service"])?;
        println!("wheelhoused is installed and will start at login.");
        println!("To start it at boot without a login, run: loginctl enable-linger $USER");
        Ok(())
    }

    pub fn uninstall() -> Result<()> {
        let _ = systemctl(&["disable", "--now", "wheelhoused.service"]);
        let _ = std::fs::remove_file(unit_path());
        println!("wheelhoused is stopped and will no longer start at login. Its data was kept.");
        Ok(())
    }

    pub fn restart() -> Result<()> {
        systemctl(&["restart", "wheelhoused.service"])?;
        println!("wheelhoused restarted.");
        Ok(())
    }
}

pub use imp::{install, restart, uninstall};

/// The PATH the daemon runs with: this process's, then whatever the user's
/// own shell adds when it starts for a terminal (node version managers and
/// the like, which a script run over ssh does not get).
#[allow(dead_code)]
fn service_path() -> String {
    let mut dirs: Vec<String> = Vec::new();
    let mut add = |p: &str| {
        for d in p.split(':').filter(|d| d.starts_with('/')) {
            if !dirs.iter().any(|x| x == d) {
                dirs.push(d.to_string());
            }
        }
    };
    add(&std::env::var("PATH").unwrap_or_default());
    if let Ok(shell) = std::env::var("SHELL") {
        if let Ok(out) = std::process::Command::new(shell)
            .args(["-lic", "printf '\\n%s' \"$PATH\""])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
        {
            if let Some(last) = String::from_utf8_lossy(&out.stdout).lines().last() {
                add(last);
            }
        }
    }
    dirs.join(":")
}
