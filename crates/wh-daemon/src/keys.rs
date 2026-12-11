//! The keys inventory: which credentials exist on which machine.
//!
//! Each daemon lists what its own machine has: credential-like names exported
//! by shell profiles, `.env` entries per repository, agent logins, SSH keys
//! and cloud command-line profiles. For each it publishes the name, where it
//! is, when it changed and a short fingerprint. The fingerprint is a keyed
//! hash, cut to eight characters, under a key only the fleet's machines hold,
//! so equal fingerprints mean equal values and nothing else can be learnt
//! from one. A value itself is read only to fingerprint it, or to hand it to
//! one other daemon when the human asks; it is never logged, synced or shown.

use crate::tasks::Caller;
use crate::Daemon;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use wh_core::api::{KeyCell, KeyEntry, KeyRow, KeysView};
use wh_core::event::Author;

pub(crate) const COPIED: &str = "key.copied";
pub(crate) const FP_ITEM: &str = "fingerprint-key";
const MAX_ENTRIES: usize = 3000;

#[derive(Default)]
pub(crate) struct State {
    published: Option<Vec<KeyEntry>>,
    published_ms: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct Copied {
    kind: String,
    name: String,
    location: String,
    from: String,
    to: String,
}

#[derive(Deserialize, Default)]
pub struct CopyReq {
    /// The entry's id, from the inventory.
    pub id: String,
    pub from: String,
    pub to: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct SendReq {
    pub id: String,
    pub to: String,
}

/// A credential on its way from one daemon to another. Never stored or logged.
#[derive(Serialize, Deserialize)]
pub(crate) struct Parcel {
    kind: String,
    name: String,
    location: String,
    /// The value, or for an SSH key the private file.
    b64: String,
    /// An SSH key's public half; an AWS profile's access key id.
    #[serde(default)]
    extra: String,
}

/// An entry together with how to read its value.
struct Found {
    entry: KeyEntry,
    value: Option<Vec<u8>>,
    extra: String,
}

fn modified_ms(p: &Path) -> u64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn unquote(v: &str) -> &str {
    let v = v.trim();
    let v = v.split(" #").next().unwrap_or(v).trim();
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        &v[1..v.len() - 1]
    } else {
        v
    }
}

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 100
        && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !n.chars().next().is_some_and(|c| c.is_ascii_digit())
}

/// `NAME=value` lines of an env-style file.
fn env_lines(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let l = l.strip_prefix("export ").unwrap_or(l).trim();
            let (n, v) = l.split_once('=')?;
            let n = n.trim();
            (valid_name(n) && !l.starts_with('#')).then(|| (n.to_string(), unquote(v).to_string()))
        })
        .collect()
}

fn repos(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let p = e.path();
        if p.join(".git").exists() {
            out.push(p);
        } else if p.is_dir() && !e.file_name().to_string_lossy().starts_with('.') {
            // One level of grouping folders, such as Code/Projects/<repo>.
            for e in std::fs::read_dir(&p).into_iter().flatten().flatten() {
                if e.path().join(".git").exists() {
                    out.push(e.path());
                }
            }
        }
    }
    out.sort();
    out.truncate(400);
    out
}

fn collect(
    home: &Path,
    repos_dir: &Path,
    more_repos: &[PathBuf],
    login_state: &dyn Fn(&str) -> String,
) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    let shown = |p: &Path| {
        p.strip_prefix(home)
            .map(|r| format!("~/{}", r.to_string_lossy()))
            .unwrap_or_else(|_| p.to_string_lossy().into_owned())
    };
    let add = |out: &mut Vec<Found>, kind: &str,
                   name: &str,
                   location: String,
                   file: &Path,
                   value: Option<Vec<u8>>,
                   status: &str,
                   copyable: bool,
                   extra: String| {
        out.push(Found {
            entry: KeyEntry {
                id: format!("{kind}|{location}|{name}"),
                kind: kind.into(),
                name: name.into(),
                location,
                modified_ms: modified_ms(file),
                fingerprint: String::new(),
                status: status.into(),
                expires_ms: 0,
                copyable,
            },
            value,
            extra,
        });
    };

    // Credential-like names exported by shell profiles.
    for f in [
        ".zshenv",
        ".zprofile",
        ".zshrc",
        ".bash_profile",
        ".bashrc",
        ".profile",
        ".config/fish/config.fish",
    ] {
        let p = home.join(f);
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        let fish = text.lines().filter_map(|l| {
            let mut w = l.split_whitespace();
            (w.next() == Some("set")
                && w.next()
                    .is_some_and(|flag| flag.starts_with('-') && flag.contains('x')))
            .then(|| {
                (
                    w.next().unwrap_or("").to_string(),
                    unquote(&w.collect::<Vec<_>>().join(" ")).to_string(),
                )
            })
        });
        for (n, v) in env_lines(&text).into_iter().chain(fish) {
            if !valid_name(&n) || !crate::audit::secret_name(&n) {
                continue;
            }
            let computed = v.contains('$') || v.contains('`') || v.is_empty();
            add(&mut out, "env",
                &n,
                shown(&p),
                &p,
                (!computed).then(|| v.into_bytes()),
                if computed {
                    "set when the shell starts"
                } else {
                    ""
                },
                false,
                String::new(),
            );
        }
    }

    // .env entries, per repository.
    let mut seen = std::collections::BTreeSet::new();
    for repo in repos(repos_dir)
        .into_iter()
        .chain(more_repos.iter().cloned())
    {
        if !seen.insert(repo.clone()) {
            continue;
        }
        let name = repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut files: Vec<PathBuf> = std::fs::read_dir(&repo)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for p in files {
            let f = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !(f == ".env" || f.starts_with(".env."))
                || [".example", ".sample", ".template", ".dist", ".defaults"]
                    .iter()
                    .any(|s| f.ends_with(s))
            {
                continue;
            }
            if std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0) > 512 * 1024 {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            for (n, v) in env_lines(&text) {
                if !v.is_empty() {
                    add(&mut out, "dotenv",
                        &n,
                        format!("{name}/{f}"),
                        &p,
                        Some(v.into_bytes()),
                        "",
                        true,
                        String::new(),
                    );
                }
            }
        }
    }

    // Agent and tool logins. Only that they exist, and whether they still work.
    let claude = home.join(".claude.json");
    if std::fs::read_to_string(&claude)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| v["oauthAccount"].is_object())
    {
        let st = login_state("claude-code");
        add(&mut out, "login",
            "Claude Code",
            shown(&claude),
            &claude,
            None,
            if st.is_empty() { "signed in" } else { &st },
            false,
            String::new(),
        );
    }
    let codex = home.join(".codex/auth.json");
    if codex.is_file() {
        let st = login_state("codex");
        add(&mut out, "login",
            "Codex",
            shown(&codex),
            &codex,
            None,
            if st.is_empty() { "signed in" } else { &st },
            false,
            String::new(),
        );
    }
    let gh = home.join(".config/gh/hosts.yml");
    if let Ok(text) = std::fs::read_to_string(&gh) {
        for host in text
            .lines()
            .filter(|l| !l.starts_with([' ', '\t', '#']) && l.trim_end().ends_with(':'))
        {
            add(&mut out, "login",
                &format!("GitHub CLI ({})", host.trim_end().trim_end_matches(':')),
                shown(&gh),
                &gh,
                None,
                "signed in",
                false,
                String::new(),
            );
        }
    }
    let npmrc = home.join(".npmrc");
    if let Ok(text) = std::fs::read_to_string(&npmrc) {
        for l in text
            .lines()
            .filter(|l| l.contains(":_authToken=") || l.contains(":_auth="))
        {
            let (reg, v) = l.split_once('=').unwrap_or((l, ""));
            let literal = !v.contains('$');
            add(&mut out, "login",
                &format!(
                    "npm ({})",
                    reg.trim_start_matches("//")
                        .split(":_")
                        .next()
                        .unwrap_or(reg)
                        .trim_end_matches('/')
                ),
                shown(&npmrc),
                &npmrc,
                literal.then(|| v.trim().as_bytes().to_vec()),
                if literal {
                    ""
                } else {
                    "set from the environment"
                },
                false,
                String::new(),
            );
        }
    }
    let netrc = home.join(".netrc");
    if let Ok(text) = std::fs::read_to_string(&netrc) {
        let words: Vec<&str> = text.split_whitespace().collect();
        for (i, w) in words.iter().enumerate() {
            if *w == "machine" {
                if let Some(host) = words.get(i + 1) {
                    let pass = words[i + 1..]
                        .iter()
                        .take(8)
                        .position(|x| *x == "password")
                        .and_then(|j| words.get(i + 1 + j + 1));
                    add(&mut out, "login",
                        &format!("netrc ({host})"),
                        shown(&netrc),
                        &netrc,
                        pass.map(|p| p.as_bytes().to_vec()),
                        "",
                        false,
                        String::new(),
                    );
                }
            }
        }
    }

    // SSH keys: private key files, paired with their public halves.
    let ssh = home.join(".ssh");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&ssh)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    for p in files {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.ends_with(".pub")
            || std::fs::metadata(&p).map(|m| m.len()).unwrap_or(u64::MAX) > 32 * 1024
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(&p) else {
            continue;
        };
        if !bytes.starts_with(b"-----BEGIN")
            || !String::from_utf8_lossy(&bytes[..bytes.len().min(80)]).contains("PRIVATE KEY")
        {
            continue;
        }
        let public = std::fs::read_to_string(ssh.join(format!("{name}.pub"))).unwrap_or_default();
        let kind_of = public
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_start_matches("ssh-")
            .to_string();
        let ok_name = name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && !name.starts_with('.');
        add(&mut out, "ssh",
            &name,
            shown(&p),
            &p,
            Some(bytes),
            &kind_of,
            ok_name,
            public,
        );
    }

    // Cloud command-line profiles.
    let aws = home.join(".aws/credentials");
    if let Ok(text) = std::fs::read_to_string(&aws) {
        for (profile, fields) in ini(&text) {
            let secret = fields
                .get("aws_secret_access_key")
                .cloned()
                .unwrap_or_default();
            let temporary = fields.contains_key("aws_session_token");
            let expires = fields
                .get("expiration")
                .or(fields.get("x_security_token_expires"))
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.timestamp_millis().max(0) as u64)
                .unwrap_or(0);
            let ok_name = profile
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
            add(&mut out, "cloud",
                &format!("AWS profile {profile}"),
                shown(&aws),
                &aws,
                (!secret.is_empty()).then(|| secret.into_bytes()),
                if temporary { "temporary" } else { "" },
                ok_name && !temporary,
                fields.get("aws_access_key_id").cloned().unwrap_or_default(),
            );
            if expires > 0 {
                if let Some(last) = out.last_mut() {
                    last.entry.expires_ms = expires;
                    if expires < wh_core::now_ms() {
                        last.entry.status = "expired".into();
                    }
                }
            }
        }
    }
    let aws_config = home.join(".aws/config");
    if let Ok(text) = std::fs::read_to_string(&aws_config) {
        for (section, fields) in ini(&text) {
            if fields.keys().any(|k| k.starts_with("sso_")) {
                add(&mut out, "cloud",
                    &format!(
                        "AWS single sign-on {}",
                        section
                            .trim_start_matches("profile ")
                            .trim_start_matches("sso-session ")
                    ),
                    shown(&aws_config),
                    &aws_config,
                    None,
                    "sign-in profile",
                    false,
                    String::new(),
                );
            }
        }
    }
    let gcloud = home.join(".config/gcloud");
    let mut configs: Vec<PathBuf> = std::fs::read_dir(gcloud.join("configurations"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    configs.sort();
    for p in configs {
        if let Some(n) = p
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("config_"))
        {
            add(&mut out, "cloud",
                &format!("Google Cloud configuration {n}"),
                shown(&p),
                &p,
                None,
                if gcloud.join("credentials.db").exists() {
                    "signed in"
                } else {
                    ""
                },
                false,
                String::new(),
            );
        }
    }
    let adc = gcloud.join("application_default_credentials.json");
    if let Ok(bytes) = std::fs::read(&adc) {
        add(&mut out, "cloud",
            "Google Cloud application default credentials",
            shown(&adc),
            &adc,
            Some(bytes),
            "",
            false,
            String::new(),
        );
    }
    let azure = home.join(".azure/azureProfile.json");
    if azure.is_file() {
        add(&mut out, "cloud",
            "Azure CLI",
            shown(&azure),
            &azure,
            None,
            "signed in",
            false,
            String::new(),
        );
    }
    out.truncate(MAX_ENTRIES);
    out
}

/// Sections of an INI file, each with its settings.
fn ini(text: &str) -> Vec<(String, BTreeMap<String, String>)> {
    let mut out: Vec<(String, BTreeMap<String, String>)> = Vec::new();
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('[') && l.ends_with(']') {
            out.push((l[1..l.len() - 1].trim().to_string(), BTreeMap::new()));
        } else if let (Some((k, v)), Some(last)) = (l.split_once('='), out.last_mut()) {
            if !l.starts_with(['#', ';']) {
                last.1.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    out
}

/// Set `NAME=value` in an env-style file, replacing an existing line for the name.
fn set_env_line(text: &str, name: &str, value: &str) -> String {
    let quoted = if value.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '_' | '-' | '.' | '/' | ':' | '@' | '+' | '=' | ',')
    }) {
        value.to_string()
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    };
    let mut done = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|l| {
            let t = l.trim_start();
            let t = t.strip_prefix("export ").unwrap_or(t);
            if !done
                && t.split_once('=').is_some_and(|(n, _)| n.trim() == name)
                && !l.trim_start().starts_with('#')
            {
                done = true;
                format!(
                    "{}{name}={quoted}",
                    if l.trim_start().starts_with("export ") {
                        "export "
                    } else {
                        ""
                    }
                )
            } else {
                l.to_string()
            }
        })
        .collect();
    if !done {
        lines.push(format!("{name}={quoted}"));
    }
    lines.join("\n") + "\n"
}

fn write_private(p: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension(format!(
        "wheelhouse-new-{}",
        hex::encode(wh_core::random_bytes::<3>())
    ));
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        o.open(&tmp)?.write_all(bytes)?;
    }
    std::fs::rename(&tmp, p)?;
    Ok(())
}

impl Daemon {
    /// The fleet's fingerprint key, if this machine holds it yet.
    fn fingerprint_key(&self) -> Option<Vec<u8>> {
        self.keystore
            .get(FP_ITEM)
            .ok()
            .flatten()
            .and_then(|k| hex::decode(k).ok())
    }

    /// Hand the fingerprint key to a fellow machine.
    pub(crate) fn fingerprint_key_share(&self) -> Option<String> {
        self.keystore.get(FP_ITEM).ok().flatten()
    }

    /// Get the fleet's fingerprint key from a peer; the machine that founded the fleet makes it.
    async fn fingerprint_key_fetch(&self) -> Result<()> {
        if self.fingerprint_key().is_some() {
            return Ok(());
        }
        let view = self.fleet_view()?;
        for m in view
            .machines
            .iter()
            .filter(|m| !m.is_self && m.status != "offline")
        {
            if let Ok(v) = crate::peer::call_machine::<_, serde_json::Value>(
                self,
                &m.id,
                "/peer/v1/keys/fingerprint-key",
                &serde_json::json!({}),
            )
            .await
            {
                if let Some(k) = v["key"]
                    .as_str()
                    .filter(|k| k.len() == 64 && hex::decode(k).is_ok())
                {
                    self.keystore.set(FP_ITEM, k)?;
                    return Ok(());
                }
            }
        }
        if view.fleet_id == self.id {
            self.keystore
                .set(FP_ITEM, &hex::encode(wh_core::random_bytes::<32>()))?;
        }
        Ok(())
    }

    fn found(&self) -> Vec<Found> {
        let more: Vec<PathBuf> = self
            .sessions_now
            .lock()
            .unwrap()
            .iter()
            .filter(|s| !s.cwd.is_empty())
            .filter_map(|s| crate::usage::repo_root(&s.cwd))
            .collect();
        let quota = self.usage.lock().unwrap().reported.clone();
        let login = |agent: &str| {
            quota
                .get(agent)
                .map(|q| {
                    if q.login == "expired" {
                        "expired".to_string()
                    } else {
                        String::new()
                    }
                })
                .unwrap_or_default()
        };
        let key = self.fingerprint_key();
        let mut found = collect(&self.cfg.user_home, &self.cfg.repos_dir, &more, &login);
        for f in &mut found {
            if let (Some(k), Some(v)) = (&key, &f.value) {
                f.entry.fingerprint = wh_sync::keyed_hash(k, v).chars().take(8).collect();
            }
        }
        found
    }

    fn keys_publish(&self) -> Result<()> {
        let entries: Vec<KeyEntry> = self.found().into_iter().map(|f| f.entry).collect();
        let now = wh_core::now_ms();
        let mut st = self.keys.lock().unwrap();
        if st.published.as_ref() != Some(&entries) || now.saturating_sub(st.published_ms) > 300_000
        {
            self.publish("keys", &entries)?;
            st.published = Some(entries);
            st.published_ms = now;
        }
        Ok(())
    }

    /// Machines against credentials: what exists where.
    pub fn keys_view(&self) -> Result<KeysView> {
        let view = self.fleet_view()?;
        let all: BTreeMap<String, Vec<KeyEntry>> = self
            .store
            .state_all()?
            .into_iter()
            .filter(|(e, _)| e.key == "keys")
            .filter_map(|(e, _)| {
                e.value_as::<Vec<KeyEntry>>()
                    .ok()
                    .map(|v| (e.origin.clone(), v))
            })
            .collect();
        let machines: Vec<wh_core::api::DriftMachine> = view
            .machines
            .iter()
            .map(|m| wh_core::api::DriftMachine {
                id: m.id.clone(),
                name: m.name.clone(),
                online: m.status != "offline",
                reported: all.contains_key(&m.id),
            })
            .collect();
        let reporting: Vec<&wh_core::api::DriftMachine> =
            machines.iter().filter(|m| m.reported).collect();
        // The same credential on two machines: same kind and name, and the same place
        // once the account's own folder is written as "~".
        let mut rows: BTreeMap<(String, String, String), KeyRow> = BTreeMap::new();
        for (i, m) in reporting.iter().enumerate() {
            for e in &all[&m.id] {
                let row = rows
                    .entry((e.kind.clone(), e.location.clone(), e.name.clone()))
                    .or_insert_with(|| KeyRow {
                        kind: e.kind.clone(),
                        name: e.name.clone(),
                        location: e.location.clone(),
                        cells: vec![KeyCell::default(); reporting.len()],
                        status: String::new(),
                    });
                row.cells[i] = KeyCell {
                    present: true,
                    id: e.id.clone(),
                    fingerprint: e.fingerprint.clone(),
                    modified_ms: e.modified_ms,
                    status: e.status.clone(),
                    expires_ms: e.expires_ms,
                    copyable: e.copyable,
                };
            }
        }
        let mut rows: Vec<KeyRow> = rows.into_values().collect();
        for r in &mut rows {
            let prints: std::collections::BTreeSet<&str> = r
                .cells
                .iter()
                .filter(|c| c.present && !c.fingerprint.is_empty())
                .map(|c| c.fingerprint.as_str())
                .collect();
            r.status = if prints.len() > 1 {
                "differs"
            } else if r.cells.iter().any(|c| !c.present) {
                "missing"
            } else {
                "same"
            }
            .into();
        }
        Ok(KeysView {
            machines,
            rows,
            now_ms: wh_core::now_ms(),
        })
    }

    /// Copy one credential from one machine to another. Only the human does this.
    /// The value goes straight from the first daemon to the second; the log
    /// records that it happened and nothing more.
    pub async fn key_copy(&self, caller: &Caller, req: &CopyReq) -> Result<()> {
        let (from, to) = (self.machine_id(&req.from)?, self.machine_id(&req.to)?);
        let names = self.fleet_view()?;
        let name = |id: &str| names.machines.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_else(|| id.chars().take(8).collect());
        let what = req.id.rsplit('|').next().unwrap_or(&req.id);
        self.human(caller, &format!("copy the key {what} from {} to {}", name(&from), name(&to)), true)?;
        if from == to {
            bail!("that is the same machine");
        }
        let send = SendReq {
            id: req.id.clone(),
            to,
        };
        if from == self.id {
            self.key_send(&send).await?;
        } else {
            let _: serde_json::Value =
                crate::peer::call_machine(self, &from, "/peer/v1/keys/send", &send).await?;
        }
        self.sync_now(std::time::Duration::from_millis(1500)).await;
        Ok(())
    }

    /// This machine holds the credential: hand it to the other daemon.
    pub(crate) async fn key_send(&self, req: &SendReq) -> Result<()> {
        let f = self
            .found()
            .into_iter()
            .find(|f| f.entry.id == req.id)
            .ok_or_else(|| anyhow!("{} no longer has that entry", self.name))?;
        if !f.entry.copyable {
            bail!(
                "{} cannot be copied by Wheelhouse. Sign in or set it on the other machine itself.",
                f.entry.name
            );
        }
        let value = f
            .value
            .ok_or_else(|| anyhow!("{} has no value that can be read", f.entry.name))?;
        let parcel = Parcel {
            kind: f.entry.kind.clone(),
            name: f.entry.name.clone(),
            location: f.entry.location.clone(),
            b64: base64::engine::general_purpose::STANDARD.encode(&value),
            extra: f.extra,
        };
        let _: serde_json::Value =
            crate::peer::call_machine(self, &req.to, "/peer/v1/keys/receive", &parcel).await?;
        self.append(
            Author::daemon(),
            COPIED,
            &Copied {
                kind: f.entry.kind,
                name: f.entry.name,
                location: f.entry.location,
                from: self.id.clone(),
                to: req.to.clone(),
            },
        )?;
        Ok(())
    }

    /// Another daemon hands this machine a credential the human asked to copy.
    pub(crate) fn key_receive(&self, p: &Parcel) -> Result<()> {
        let home = &self.cfg.user_home;
        let value = base64::engine::general_purpose::STANDARD
            .decode(&p.b64)
            .context("damaged parcel")?;
        match p.kind.as_str() {
            "dotenv" => {
                let (repo, file) = p
                    .location
                    .split_once('/')
                    .ok_or_else(|| anyhow!("no repository named"))?;
                if !(file == ".env" || file.starts_with(".env."))
                    || file.contains('/')
                    || file.contains("..")
                    || !valid_name(&p.name)
                {
                    bail!("refusing to write {}", p.location);
                }
                let dir = repos(&self.cfg.repos_dir)
                    .into_iter()
                    .find(|r| r.file_name().is_some_and(|n| n.to_string_lossy() == repo))
                    .ok_or_else(|| anyhow!("{} has no repository called {repo}", self.name))?;
                let path = dir.join(file);
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let value = String::from_utf8(value).context("not text")?;
                if value.contains('\n') {
                    bail!("a value with line breaks cannot be written to an env file");
                }
                write_private(&path, set_env_line(&text, &p.name, &value).as_bytes())
            }
            "ssh" => {
                if !p
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    || p.name.starts_with('.')
                    || p.name.ends_with(".pub")
                    || matches!(
                        p.name.as_str(),
                        "config" | "known_hosts" | "authorized_keys"
                    )
                {
                    bail!("refusing to write an SSH key called {}", p.name);
                }
                let path = home.join(".ssh").join(&p.name);
                if let Ok(existing) = std::fs::read(&path) {
                    if existing == value {
                        return Ok(());
                    }
                    bail!("{} already has a different key called {}. Rename or remove it there first.", self.name, p.name);
                }
                write_private(&path, &value)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(
                        home.join(".ssh"),
                        std::fs::Permissions::from_mode(0o700),
                    );
                }
                if !p.extra.trim().is_empty() {
                    std::fs::write(home.join(".ssh").join(format!("{}.pub", p.name)), &p.extra)?;
                }
                Ok(())
            }
            "cloud" => {
                let profile = p
                    .name
                    .strip_prefix("AWS profile ")
                    .ok_or_else(|| anyhow!("{} cannot be copied", p.name))?;
                if !profile
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    || profile.is_empty()
                {
                    bail!("refusing to write a profile called {profile}");
                }
                let path = home.join(".aws/credentials");
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let secret = String::from_utf8(value).context("not text")?;
                // Drop the old section of that name, then add the new one.
                let mut out = Vec::new();
                let mut skipping = false;
                for l in text.lines() {
                    let t = l.trim();
                    if t.starts_with('[') && t.ends_with(']') {
                        skipping = t[1..t.len() - 1].trim() == profile;
                    }
                    if !skipping {
                        out.push(l.to_string());
                    }
                }
                while out.last().is_some_and(|l| l.trim().is_empty()) {
                    out.pop();
                }
                if !out.is_empty() {
                    out.push(String::new());
                }
                out.push(format!("[{profile}]"));
                out.push(format!("aws_access_key_id = {}", p.extra.trim()));
                out.push(format!("aws_secret_access_key = {}", secret.trim()));
                write_private(&path, (out.join("\n") + "\n").as_bytes())
            }
            other => bail!("a {other} entry cannot be copied"),
        }
    }
}

/// Scan this machine's credentials and publish the inventory.
pub(crate) async fn watch(d: Arc<Daemon>) {
    loop {
        tokio::time::sleep(d.cfg.timing.keys).await;
        if !d.initialized() {
            continue;
        }
        if let Err(e) = d.fingerprint_key_fetch().await {
            tracing::debug!("fingerprint key: {e:#}");
        }
        let dd = d.clone();
        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || dd.keys_publish()).await {
            tracing::warn!("keys inventory: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_files_are_read_and_rewritten_line_by_line() {
        let text = "# comment\nexport API_URL=https://x.test\nSTRIPE_KEY=\"sk_old\" # live\nEMPTY=\n1BAD=x\n";
        let got = env_lines(text);
        assert_eq!(
            got,
            vec![
                ("API_URL".to_string(), "https://x.test".to_string()),
                ("STRIPE_KEY".to_string(), "sk_old".to_string()),
                ("EMPTY".to_string(), String::new())
            ]
        );
        let out = set_env_line(text, "STRIPE_KEY", "sk new");
        assert!(
            out.contains("STRIPE_KEY=\"sk new\"\n")
                && !out.contains("sk_old")
                && out.contains("# comment")
                && out.contains("export API_URL=https://x.test")
        );
        assert!(set_env_line(text, "API_URL", "http://y").contains("export API_URL=http://y\n"));
        assert!(set_env_line("A=1", "B", "2").ends_with("A=1\nB=2\n"));
    }

    #[test]
    fn what_exists_is_listed_without_its_values() {
        let home = std::env::temp_dir().join(format!(
            "wh-keys-{}",
            hex::encode(wh_core::random_bytes::<4>())
        ));
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join(".aws")).unwrap();
        std::fs::create_dir_all(home.join("Code/shop/.git")).unwrap();
        std::fs::write(home.join(".zshrc"), "export PATH=$HOME/bin:$PATH\nexport OPENAI_API_KEY=PLANTED-SECRET-env\nexport GH_TOKEN=$(gh auth token)\nexport EDITOR=vim\n").unwrap();
        std::fs::write(
            home.join("Code/shop/.env"),
            "STRIPE_KEY=PLANTED-SECRET-dotenv\nPORT=3000\n",
        )
        .unwrap();
        std::fs::write(home.join("Code/shop/.env.example"), "STRIPE_KEY=changeme\n").unwrap();
        std::fs::write(home.join(".ssh/id_ed25519"), "-----BEGIN OPENSSH PRIVATE KEY-----\nPLANTED-SECRET-ssh\n-----END OPENSSH PRIVATE KEY-----\n").unwrap();
        std::fs::write(
            home.join(".ssh/id_ed25519.pub"),
            "ssh-ed25519 AAAAC3 me@host\n",
        )
        .unwrap();
        std::fs::write(home.join(".ssh/config"), "Host *\n").unwrap();
        std::fs::write(home.join(".aws/credentials"), "[default]\naws_access_key_id = AKIAEXAMPLE\naws_secret_access_key = PLANTED-SECRET-aws\n").unwrap();
        let found = collect(&home, &home.join("Code"), &[], &|_| String::new());
        let names: Vec<String> = found
            .iter()
            .map(|f| format!("{}:{}", f.entry.kind, f.entry.name))
            .collect();
        assert_eq!(
            names,
            [
                "env:OPENAI_API_KEY",
                "env:GH_TOKEN",
                "dotenv:STRIPE_KEY",
                "dotenv:PORT",
                "ssh:id_ed25519",
                "cloud:AWS profile default"
            ],
            "{names:?}"
        );
        assert_eq!(found[1].entry.status, "set when the shell starts");
        assert!(found[1].value.is_none());
        assert_eq!(found[2].entry.location, "shop/.env");
        assert_eq!(found[4].entry.location, "~/.ssh/id_ed25519");
        // Nothing that is published carries a value.
        let published =
            serde_json::to_string(&found.iter().map(|f| &f.entry).collect::<Vec<_>>()).unwrap();
        assert!(!published.contains("PLANTED"), "{published}");
        let _ = std::fs::remove_dir_all(&home);
    }
}
