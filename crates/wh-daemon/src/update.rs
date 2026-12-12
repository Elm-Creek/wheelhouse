//! Bringing the other machines to this machine's build.
//!
//! The person, at one machine, asks for it. That machine's daemon sends its
//! own programs to each other machine's daemon, which checks them, puts them
//! where its own programs are, and starts again. Machines of another kind
//! (a different system or processor) are left alone: the programs would not
//! run there.
//!
//! This is the one place a daemon accepts programs from another, so it is
//! asked for every time, and the receiving daemon takes them only from a
//! current member of its fleet and only if every file is what the request,
//! which that member signed, says it is.

use crate::tasks::Caller;
use crate::Daemon;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The programs that make up an install, the daemon last.
pub const PROGRAMS: [&str; 3] = ["wheelhouse", "wh", "wheelhoused"];

/// This build: the version and the commit it was made from.
pub const BUILD: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("WH_BUILD"), ")");

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct FilePart {
    update: String,
    name: String,
    sha256: String,
    data: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Apply {
    update: String,
    build: String,
    os: String,
    arch: String,
    /// Name and SHA-256 of each program.
    files: Vec<(String, String)>,
}

/// What happened on one machine.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Updated {
    pub machine: String,
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

fn name_ok(name: &str) -> bool {
    PROGRAMS.contains(&name)
}

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

impl Daemon {
    /// Where this daemon's programs are installed.
    fn programs_dir(&self) -> Result<PathBuf> {
        if let Some(d) = &self.cfg.update_dir {
            return Ok(d.clone());
        }
        let exe = std::env::current_exe().context("finding this program")?;
        Ok(exe
            .parent()
            .ok_or_else(|| anyhow!("this program has no folder"))?
            .to_path_buf())
    }

    fn staging(&self, update: &str) -> PathBuf {
        self.cfg.home.join("update").join(update)
    }

    /// Send this machine's programs to `machines` (names or ids; every other
    /// machine that is up when empty) and have each start them.
    pub async fn fleet_update(&self, caller: &Caller, machines: &[String]) -> Result<Vec<Updated>> {
        self.human(
            caller,
            &format!("install this machine's build of Wheelhouse ({BUILD}) on the other machines"),
            true,
        )?;
        let view = self.fleet_view()?;
        let me = view
            .machines
            .iter()
            .find(|m| m.is_self)
            .ok_or_else(|| anyhow!("this machine is not in a fleet yet"))?
            .clone();
        let wanted: Vec<String> = machines
            .iter()
            .map(|m| self.machine_id(m))
            .collect::<Result<_>>()?;
        let dir = self.programs_dir()?;
        let mut files = Vec::new();
        for name in PROGRAMS {
            let bytes = tokio::fs::read(dir.join(name))
                .await
                .with_context(|| format!("reading {name} in {}", dir.display()))?;
            files.push((name.to_string(), wh_core::sha256_hex(&bytes), bytes));
        }
        let update = hex::encode(wh_core::random_bytes::<8>());
        let mut out = Vec::new();
        for m in view
            .machines
            .iter()
            .filter(|m| !m.is_self && (wanted.is_empty() || wanted.contains(&m.id)))
        {
            let mut row = Updated {
                machine: m.id.clone(),
                name: m.name.clone(),
                ..Default::default()
            };
            if m.status == "offline" {
                row.detail = "offline; update it when it is back".into();
            } else if (m.os.as_str(), m.arch.as_str()) != (me.os.as_str(), me.arch.as_str()) {
                row.detail = format!(
                    "a different kind of machine ({} {}); run 'wheelhouse upgrade' there",
                    m.os, m.arch
                );
            } else {
                match self.update_one(&m.id, &update, &files).await {
                    Ok(()) => {
                        row.ok = true;
                        row.detail = format!("installed {BUILD}; its daemon is restarting");
                    }
                    Err(e) => row.detail = format!("{e:#}"),
                }
            }
            out.push(row);
        }
        let done: Vec<&str> = out
            .iter()
            .filter(|r| r.ok)
            .map(|r| r.name.as_str())
            .collect();
        if !done.is_empty() {
            self.append(
                wh_core::Author::human(),
                "update.sent",
                &serde_json::json!({"build": BUILD, "machines": done}),
            )?;
        }
        Ok(out)
    }

    async fn update_one(
        &self,
        machine: &str,
        update: &str,
        files: &[(String, String, Vec<u8>)],
    ) -> Result<()> {
        for (name, sha, bytes) in files {
            let part = FilePart {
                update: update.to_string(),
                name: name.clone(),
                sha256: sha.clone(),
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
            };
            let _: serde_json::Value = crate::peer::call_machine_raw(
                self,
                machine,
                "/peer/v1/update/file",
                serde_json::to_vec(&part)?,
                std::time::Duration::from_secs(300),
            )
            .await?;
        }
        let me = self.self_heartbeat();
        let apply = Apply {
            update: update.to_string(),
            build: BUILD.to_string(),
            os: me.os,
            arch: me.arch,
            files: files
                .iter()
                .map(|(n, s, _)| (n.clone(), s.clone()))
                .collect(),
        };
        let _: serde_json::Value =
            crate::peer::call_machine(self, machine, "/peer/v1/update/apply", &apply).await?;
        Ok(())
    }

    /// Keep one program a member sent, if it is what the member says it is.
    pub(crate) async fn update_file(&self, part: FilePart) -> Result<()> {
        if !name_ok(&part.name) || !id_ok(&part.update) {
            bail!("not a Wheelhouse program");
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(part.data.as_bytes())
            .context("the program did not arrive whole")?;
        if wh_core::sha256_hex(&bytes) != part.sha256 {
            bail!("{} did not arrive whole", part.name);
        }
        let dir = self.staging(&part.update);
        tokio::fs::create_dir_all(&dir).await?;
        tokio::fs::write(dir.join(&part.name), bytes).await?;
        Ok(())
    }

    /// Put the programs a member sent in place of this machine's own. Returns
    /// once they are in place; the caller then has the daemon start again.
    pub(crate) async fn update_apply(&self, from: &str, a: Apply) -> Result<()> {
        if !id_ok(&a.update) {
            bail!("not a Wheelhouse update");
        }
        let stage = self.staging(&a.update);
        let result = self.update_install(&stage, &a).await;
        let _ = tokio::fs::remove_dir_all(self.cfg.home.join("update")).await;
        result?;
        self.append(
            wh_core::Author::daemon(),
            "update.applied",
            &serde_json::json!({"build": a.build, "from": from}),
        )?;
        Ok(())
    }

    async fn update_install(&self, stage: &std::path::Path, a: &Apply) -> Result<()> {
        let me = self.self_heartbeat();
        if (a.os.as_str(), a.arch.as_str()) != (me.os.as_str(), me.arch.as_str()) {
            bail!(
                "those programs are for {} {}, and this machine is {} {}",
                a.os,
                a.arch,
                me.os,
                me.arch
            );
        }
        let mut names: Vec<&str> = a.files.iter().map(|(n, _)| n.as_str()).collect();
        names.sort();
        let mut all = PROGRAMS.to_vec();
        all.sort();
        if names != all {
            bail!(
                "an update is all of {}, nothing more or less",
                PROGRAMS.join(", ")
            );
        }
        if self
            .sessions_now
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.state == "working")
            && self.jobs()?.iter().any(|j| {
                j.runs
                    .first()
                    .is_some_and(|r| r.ended_ms == 0 && r.machine == self.id)
            })
        {
            bail!(
                "a job is running on {}; update it when the job has ended",
                self.name
            );
        }
        let dir = self.programs_dir()?;
        if dir.components().any(|c| c.as_os_str() == "Cellar") {
            bail!(
                "Wheelhouse on {} is managed by Homebrew; run 'brew upgrade wheelhouse && wheelhouse install' there",
                self.name
            );
        }
        // Everything is checked and made ready beside its target before anything is replaced.
        for (name, sha) in &a.files {
            let bytes = tokio::fs::read(stage.join(name))
                .await
                .with_context(|| format!("{name} was not sent"))?;
            if &wh_core::sha256_hex(&bytes) != sha {
                bail!("{name} is not the file that was announced");
            }
            let new = dir.join(format!("{name}.new"));
            tokio::fs::write(&new, bytes)
                .await
                .with_context(|| format!("writing in {}", dir.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                tokio::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).await?;
            }
            if name == "wheelhoused" && self.cfg.update_dir.is_none() {
                sign(&new).await?;
            }
        }
        for (name, _) in &a.files {
            tokio::fs::rename(dir.join(format!("{name}.new")), dir.join(name)).await?;
        }
        Ok(())
    }
}

/// Sign the daemon with this machine's own identity, as the install script
/// does, so the keychain goes on treating it as the same program.
async fn sign(program: &std::path::Path) -> Result<()> {
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new("/bin/sh")
        .args(["-s", "--"])
        .arg(program)
        .arg("ai.getwheelhouse.wheelhoused")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .context("no way to hand over the signing steps")?
        .write_all(include_str!("../../../scripts/sign.sh").as_bytes())
        .await?;
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!(
            "could not sign the new daemon: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}
