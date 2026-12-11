//! Configuration drift: what each machine has for skills, hooks, commands,
//! subagents, MCP servers, settings and instruction files, compared by hash.
//!
//! Each daemon publishes an inventory of its own machine as latest state. A
//! hash is taken over the content with the home directory's path replaced, so
//! two machines with different account names still compare equal. Content
//! itself only moves on request, straight between two daemons, and never
//! enters the event log.

use crate::tasks::Caller;
use crate::Daemon;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use wh_core::api::{
    ConfigItem, DriftCell, DriftMachine, DriftRow, DriftView, FileDiff, VersionRow,
};
use wh_core::event::Author;

pub(crate) const STANDARD: &str = "drift.standard";
pub(crate) const PROFILE: &str = "drift.profile";
pub(crate) const COPIED: &str = "drift.copied";
/// Stands in for the home directory inside hashed and compared text.
const HOME_MARK: &str = "{home}";
/// Largest single file that is hashed or copied; larger ones are not configuration.
const MAX_FILE: u64 = 4 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub(crate) struct Inventory {
    pub items: Vec<ConfigItem>,
    /// Tool -> version string.
    #[serde(default)]
    pub versions: BTreeMap<String, String>,
    /// Skill name -> times used in the last 30 days.
    #[serde(default)]
    pub skill_use: BTreeMap<String, u32>,
}

#[derive(Default)]
pub(crate) struct State {
    published: Option<Inventory>,
    published_ms: u64,
    versions: BTreeMap<String, String>,
    versions_ms: u64,
    /// Profile items this machine will not overwrite by itself: key -> why.
    pub conflicts: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Standard {
    key: String,
    /// Empty clears the mark.
    machine: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Profile {
    key: String,
    on: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct Copied {
    key: String,
    from: String,
    to: String,
    hash: String,
    /// "human" for a click, "profile" when the daemon kept a profile item in step.
    #[serde(default)]
    why: String,
}

/// One item's content as it travels between two daemons.
#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Content {
    pub key: String,
    /// The sender's home directory, so the receiver can put its own in its place.
    pub home: String,
    pub files: Vec<ContentFile>,
    pub hash: String,
}

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct ContentFile {
    /// Relative to the item's own directory; empty for an item that is one file.
    pub path: String,
    pub b64: String,
    #[serde(default)]
    pub executable: bool,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ReadReq {
    pub key: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct PullReq {
    pub key: String,
    pub from: String,
    #[serde(default)]
    pub why: String,
}

#[derive(Deserialize, Default)]
pub struct CopyReq {
    pub key: String,
    pub from: String,
    /// Machine ids or names; empty means every other machine that is online.
    #[serde(default)]
    pub to: Vec<String>,
}

#[derive(Serialize, Default)]
pub struct CopyResult {
    pub copied: Vec<String>,
    pub failed: Vec<String>,
}

// ---- reading this machine ----

/// Where an item's content lives.
enum Source {
    Dir(PathBuf),
    File(PathBuf),
    /// A named part of a JSON or TOML file, already rendered as text.
    Part(String),
}

fn short(hash: &str) -> String {
    hash.chars().take(16).collect()
}

fn modified_ms(p: &Path) -> u64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Text with the home directory's path replaced; other bytes as they are.
fn normal(bytes: &[u8], home: &str) -> Vec<u8> {
    match std::str::from_utf8(bytes) {
        Ok(t) if !home.is_empty() => t.replace(home, HOME_MARK).into_bytes(),
        _ => bytes.to_vec(),
    }
}

fn skip(name: &str) -> bool {
    name == ".DS_Store"
        || name.ends_with('~')
        || name.ends_with(".swp")
        || name == ".git"
        || name == "node_modules"
        || name == "__pycache__"
}

/// Files under a directory, relative paths sorted.
fn walk(dir: &Path) -> Vec<String> {
    fn go(base: &Path, at: &Path, depth: u32, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(at) else {
            return;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if skip(&name) {
                continue;
            }
            let p = e.path();
            // Follows links, so a skill kept elsewhere and linked in still counts.
            match std::fs::metadata(&p) {
                Ok(m) if m.is_dir() && depth < 8 => go(base, &p, depth + 1, out),
                Ok(m) if m.is_file() => {
                    if let Ok(rel) = p.strip_prefix(base) {
                        out.push(rel.to_string_lossy().into_owned());
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    go(dir, dir, 0, &mut out);
    out.sort();
    out.truncate(2000);
    out
}

fn hash_dir(dir: &Path, home: &str) -> (String, u64, u64) {
    let mut all = String::new();
    let (mut size, mut newest) = (0u64, 0u64);
    for rel in walk(dir) {
        let p = dir.join(&rel);
        let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        if len > MAX_FILE {
            continue;
        }
        let Ok(bytes) = std::fs::read(&p) else {
            continue;
        };
        size += len;
        newest = newest.max(modified_ms(&p));
        all.push_str(&format!(
            "{rel}\0{}\n",
            wh_core::sha256_hex(&normal(&bytes, home))
        ));
    }
    (short(&wh_core::sha256_hex(all.as_bytes())), size, newest)
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ' | '@' | '+'))
}

fn safe_rel(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && rel
            .split('/')
            .all(|part| !part.is_empty() && part != ".." && part != ".")
}

/// Stable JSON text: keys sorted (serde_json's map is ordered), two-space indent.
fn pretty(v: &serde_json::Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// Everything on this machine that can drift, with where each item's content is.
fn collect(home: &Path) -> Vec<(ConfigItem, Source)> {
    let home_s = home.to_string_lossy().into_owned();
    let mut out: Vec<(ConfigItem, Source)> = Vec::new();
    let shown = |p: &Path| {
        p.strip_prefix(home)
            .map(|r| format!("~/{}", r.to_string_lossy()))
            .unwrap_or_else(|_| p.to_string_lossy().into_owned())
    };
    let file =
        |out: &mut Vec<(ConfigItem, Source)>, kind: &str, agent: &str, name: &str, p: PathBuf| {
            let Ok(meta) = std::fs::metadata(&p) else {
                return;
            };
            if !meta.is_file() || meta.len() > MAX_FILE {
                return;
            }
            let Ok(bytes) = std::fs::read(&p) else { return };
            let item = ConfigItem {
                key: format!("{agent}/{kind}/{name}"),
                kind: kind.into(),
                agent: agent.into(),
                name: name.into(),
                path: shown(&p),
                hash: short(&wh_core::sha256_hex(&normal(&bytes, &home_s))),
                size: meta.len(),
                modified_ms: modified_ms(&p),
            };
            out.push((item, Source::File(p)));
        };
    let part = |out: &mut Vec<(ConfigItem, Source)>,
                    kind: &str,
                    agent: &str,
                    name: &str,
                    from: &Path,
                    text: String| {
        let text = text.replace(&home_s, HOME_MARK);
        let item = ConfigItem {
            key: format!("{agent}/{kind}/{name}"),
            kind: kind.into(),
            agent: agent.into(),
            name: name.into(),
            path: shown(from),
            hash: short(&wh_core::sha256_hex(text.as_bytes())),
            size: text.len() as u64,
            modified_ms: modified_ms(from),
        };
        out.push((item, Source::Part(text)));
    };

    // Claude Code.
    let claude = home.join(".claude");
    if let Ok(rd) = std::fs::read_dir(claude.join("skills")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let p = e.path();
            if !safe_name(&name) || !p.join("SKILL.md").is_file() {
                continue;
            }
            let (hash, size, newest) = hash_dir(&p, &home_s);
            out.push((
                ConfigItem {
                    key: format!("claude-code/skill/{name}"),
                    kind: "skill".into(),
                    agent: "claude-code".into(),
                    name,
                    path: shown(&p),
                    hash,
                    size,
                    modified_ms: newest,
                },
                Source::Dir(p),
            ));
        }
    }
    for (kind, dir) in [
        ("command", "commands"),
        ("subagent", "agents"),
        ("hook", "hooks"),
    ] {
        let base = claude.join(dir);
        for rel in walk(&base) {
            if kind != "hook" && !rel.ends_with(".md") {
                continue;
            }
            if rel.split('/').all(safe_name) {
                file(&mut out, kind, "claude-code", &rel, base.join(&rel));
            }
        }
    }
    file(
        &mut out,
        "instructions",
        "claude-code",
        "CLAUDE.md",
        claude.join("CLAUDE.md"),
    );
    let settings = claude.join("settings.json");
    if let Some(mut v) = std::fs::read_to_string(&settings)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    {
        if let Some(hooks) = v.as_object_mut().and_then(|o| o.remove("hooks")) {
            part(
                &mut out,
                "hook",
                "claude-code",
                "hooks in settings.json",
                &settings,
                pretty(&hooks),
            );
        }
        part(
            &mut out,
            "settings",
            "claude-code",
            "settings.json",
            &settings,
            pretty(&v),
        );
    }
    let state = home.join(".claude.json");
    if let Some(v) = std::fs::read_to_string(&state)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    {
        for (name, cfg) in v["mcpServers"].as_object().into_iter().flatten() {
            if safe_name(name) {
                part(&mut out, "mcp", "claude-code", name, &state, pretty(cfg));
            }
        }
    }

    // Codex.
    let codex = home.join(".codex");
    file(
        &mut out,
        "instructions",
        "codex",
        "AGENTS.md",
        codex.join("AGENTS.md"),
    );
    for rel in walk(&codex.join("prompts")) {
        if rel.ends_with(".md") && rel.split('/').all(safe_name) {
            file(
                &mut out,
                "command",
                "codex",
                &rel,
                codex.join("prompts").join(&rel),
            );
        }
    }
    let config = codex.join("config.toml");
    if let Some(mut v) = std::fs::read_to_string(&config)
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
    {
        if let Some(toml::Value::Table(servers)) = v.remove("mcp_servers") {
            for (name, cfg) in servers {
                if safe_name(&name) {
                    part(
                        &mut out,
                        "mcp",
                        "codex",
                        &name,
                        &config,
                        toml::to_string_pretty(&cfg).unwrap_or_default(),
                    );
                }
            }
        }
        // Per-project trust entries differ on every machine by nature.
        v.remove("projects");
        part(
            &mut out,
            "settings",
            "codex",
            "config.toml",
            &config,
            toml::to_string_pretty(&v).unwrap_or_default(),
        );
    }
    out.sort_by(|a, b| a.0.key.cmp(&b.0.key));
    out
}

/// Kinds one click can copy. Settings and MCP entries hold machine-specific
/// paths and often credentials, and live inside files the agents rewrite
/// themselves, so those are compared and shown but changed by hand.
fn copyable(kind: &str) -> bool {
    matches!(kind, "skill" | "command" | "subagent" | "instructions")
}

/// Where an item belongs on this machine, worked out from its key alone.
fn place(home: &Path, key: &str) -> Result<(PathBuf, bool)> {
    let mut parts = key.splitn(3, '/');
    let (agent, kind, name) = (
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
    );
    if !name.split('/').all(safe_name) {
        bail!("{key} is not a name this machine will write");
    }
    Ok(match (agent, kind) {
        ("claude-code", "skill") if !name.contains('/') => {
            (home.join(".claude/skills").join(name), true)
        }
        ("claude-code", "command") => (home.join(".claude/commands").join(name), false),
        ("claude-code", "subagent") => (home.join(".claude/agents").join(name), false),
        ("claude-code", "instructions") if name == "CLAUDE.md" => {
            (home.join(".claude/CLAUDE.md"), false)
        }
        ("codex", "instructions") if name == "AGENTS.md" => (home.join(".codex/AGENTS.md"), false),
        ("codex", "command") => (home.join(".codex/prompts").join(name), false),
        _ => bail!("{key} cannot be copied by Wheelhouse; change it by hand"),
    })
}

/// Hide values that are credentials before text is shown to anyone.
fn veil(kind: &str, text: &str) -> String {
    // Line by line, so a hidden value never takes the end of its line with it.
    let redact = |t: &str| t.lines().map(crate::audit::redact).collect::<Vec<_>>().join("\n");
    if kind != "mcp" && kind != "settings" {
        return redact(text);
    }
    // Inside "env" and "headers" every value is hidden, whatever its name.
    let named = |t: &str| ["env", "headers", "http_headers"].iter().any(|n| t.starts_with(&format!("\"{n}\"")) || t.starts_with(&format!("{n} =")) || t == format!("[{n}]") || t.ends_with(&format!(".{n}]")));
    let mut out = Vec::new();
    // Some(indent) inside a JSON object or inline table; Some(usize::MAX) inside a TOML table.
    let mut inside: Option<usize> = None;
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        let t = line.trim();
        match inside {
            Some(usize::MAX) if t.starts_with('[') => inside = None,
            Some(d) if d != usize::MAX && indent <= d && !t.is_empty() => inside = None,
            _ => {}
        }
        if inside.is_some() {
            if let Some(at) = t.find(['=', ':']) {
                let value = t[at + 1..].trim();
                if !value.is_empty() && !value.starts_with(['{', '[']) {
                    out.push(format!("{}{} [hidden]", " ".repeat(indent), &t[..=at]));
                    continue;
                }
            }
        } else if named(t) {
            inside = Some(if t.starts_with('[') { usize::MAX } else { indent });
            // An inline table or object on one line is hidden whole.
            if !t.starts_with('[') && (t.ends_with('}') || t.ends_with("},")) {
                inside = None;
                out.push(format!("{}{} [hidden]", " ".repeat(indent), t.split(['=', ':']).next().unwrap_or("").trim_end()));
                continue;
            }
        }
        out.push(crate::audit::redact(line));
    }
    out.join("\n")
}

impl Daemon {
    fn user_home(&self) -> &Path {
        &self.cfg.user_home
    }

    /// This machine's item as it would travel to another.
    pub(crate) fn config_read(&self, key: &str) -> Result<Content> {
        let home = self.user_home();
        let home_s = home.to_string_lossy().into_owned();
        let (item, source) = collect(home)
            .into_iter()
            .find(|(i, _)| i.key == key)
            .ok_or_else(|| anyhow!("{} has no {key}", self.name))?;
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let files = match source {
            Source::File(p) => vec![ContentFile {
                path: String::new(),
                b64: b64(&std::fs::read(&p)?),
                executable: is_executable(&p),
            }],
            Source::Dir(d) => walk(&d)
                .into_iter()
                .filter(|rel| std::fs::metadata(d.join(rel)).is_ok_and(|m| m.len() <= MAX_FILE))
                .filter_map(|rel| {
                    std::fs::read(d.join(&rel)).ok().map(|b| ContentFile {
                        b64: b64(&b),
                        executable: is_executable(&d.join(&rel)),
                        path: rel,
                    })
                })
                .collect(),
            Source::Part(text) => vec![ContentFile {
                path: String::new(),
                b64: b64(text.as_bytes()),
                executable: false,
            }],
        };
        Ok(Content {
            key: key.to_string(),
            home: home_s,
            files,
            hash: item.hash,
        })
    }

    /// Replace this machine's copy of an item. What was there is kept under the data directory.
    fn config_write(&self, c: &Content) -> Result<String> {
        let home = self.user_home();
        let (target, is_dir) = place(home, &c.key)?;
        let mine = home.to_string_lossy().into_owned();
        let decode = |f: &ContentFile| -> Result<Vec<u8>> {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&f.b64)
                .context("damaged content")?;
            // The sender's home directory becomes this machine's.
            Ok(match std::str::from_utf8(&bytes) {
                Ok(t) if !c.home.is_empty() && c.home != mine => {
                    t.replace(&c.home, &mine).into_bytes()
                }
                _ => bytes,
            })
        };
        if c.files.is_empty() {
            bail!("nothing arrived for {}", c.key);
        }
        // Keep what is being replaced.
        if target.exists() {
            let keep = self.cfg.home.join("replaced").join(format!(
                "{}-{}",
                chrono::Local::now().format("%Y%m%d-%H%M%S"),
                c.key.replace('/', "_")
            ));
            std::fs::create_dir_all(keep.parent().unwrap_or(&keep))?;
            copy_tree(
                &std::fs::canonicalize(&target).unwrap_or(target.clone()),
                &keep,
            )?;
        }
        if is_dir {
            for f in &c.files {
                if !safe_rel(&f.path) {
                    bail!("refusing the path {:?} inside {}", f.path, c.key);
                }
            }
            // Written beside the old copy and swapped in, so a failure leaves the old one whole.
            let fresh = target.with_extension(format!(
                "wheelhouse-new-{}",
                hex::encode(wh_core::random_bytes::<3>())
            ));
            let built = (|| -> Result<()> {
                for f in &c.files {
                    let p = fresh.join(&f.path);
                    std::fs::create_dir_all(p.parent().unwrap_or(&fresh))?;
                    std::fs::write(&p, decode(f)?)?;
                    set_executable(&p, f.executable);
                }
                Ok(())
            })();
            if let Err(e) = built {
                let _ = std::fs::remove_dir_all(&fresh);
                return Err(e);
            }
            // A linked skill is replaced where the link points, so the link stays.
            let real = std::fs::canonicalize(&target).unwrap_or(target.clone());
            if real.exists() {
                std::fs::remove_dir_all(&real)?;
            }
            std::fs::rename(&fresh, &real)?;
        } else {
            let f = &c.files[0];
            std::fs::create_dir_all(target.parent().unwrap_or(home))?;
            let tmp = target.with_extension(format!(
                "wheelhouse-new-{}",
                hex::encode(wh_core::random_bytes::<3>())
            ));
            std::fs::write(&tmp, decode(f)?)?;
            set_executable(&tmp, f.executable);
            std::fs::rename(
                &tmp,
                std::fs::canonicalize(&target).unwrap_or(target.clone()),
            )?;
        }
        let now = collect(home)
            .into_iter()
            .find(|(i, _)| i.key == c.key)
            .map(|(i, _)| i.hash)
            .unwrap_or_default();
        Ok(now)
    }

    /// Fetch an item from another machine and put it in place here.
    pub(crate) async fn config_pull(&self, req: &PullReq) -> Result<String> {
        if req.from == self.id {
            bail!("a machine does not copy from itself");
        }
        let content: Content = crate::peer::call_machine(
            self,
            &req.from,
            "/peer/v1/config/read",
            &ReadReq {
                key: req.key.clone(),
            },
        )
        .await?;
        if content.key != req.key {
            bail!("the other machine answered about a different item");
        }
        let hash = self.config_write(&content)?;
        self.append(
            Author::daemon(),
            COPIED,
            &Copied {
                key: req.key.clone(),
                from: req.from.clone(),
                to: self.id.clone(),
                hash: hash.clone(),
                why: req.why.clone(),
            },
        )?;
        self.base_set(&req.key, &hash);
        // Tell the fleet at once rather than at the next scan.
        self.drift_publish(true).ok();
        Ok(hash)
    }

    fn inventory(&self) -> Inventory {
        let items = collect(self.user_home())
            .into_iter()
            .map(|(i, _)| i)
            .collect();
        let st = self.drift.lock().unwrap();
        Inventory {
            items,
            versions: st.versions.clone(),
            skill_use: self.usage.lock().unwrap().skill_use(),
        }
    }

    /// Publish this machine's inventory when it changed, and now and then regardless.
    pub(crate) fn drift_publish(&self, force: bool) -> Result<()> {
        let inv = self.inventory();
        let now = wh_core::now_ms();
        let mut st = self.drift.lock().unwrap();
        if force
            || st.published.as_ref() != Some(&inv)
            || now.saturating_sub(st.published_ms) > 300_000
        {
            self.publish("config", &inv)?;
            st.published = Some(inv);
            st.published_ms = now;
        }
        Ok(())
    }

    fn inventories(&self) -> Result<BTreeMap<String, (Inventory, u64)>> {
        Ok(self
            .store
            .state_all()?
            .into_iter()
            .filter(|(e, _)| e.key == "config")
            .filter_map(|(e, received)| {
                e.value_as::<Inventory>()
                    .ok()
                    .map(|i| (e.origin.clone(), (i, received)))
            })
            .collect())
    }

    fn marks(&self) -> Result<(BTreeMap<String, String>, BTreeSet<String>)> {
        let mut standard = BTreeMap::new();
        let mut profile = BTreeSet::new();
        for ev in self.store.events_by_kind("drift.")? {
            if ev.kind == STANDARD {
                if let Ok(s) = ev.payload_as::<Standard>() {
                    if s.machine.is_empty() {
                        standard.remove(&s.key);
                    } else {
                        standard.insert(s.key, s.machine);
                    }
                }
            } else if ev.kind == PROFILE {
                if let Ok(p) = ev.payload_as::<Profile>() {
                    if p.on {
                        profile.insert(p.key);
                    } else {
                        profile.remove(&p.key);
                    }
                }
            }
        }
        Ok((standard, profile))
    }

    /// The matrix of machines against configuration items.
    pub fn drift_view(&self) -> Result<DriftView> {
        let view = self.fleet_view()?;
        let inv = self.inventories()?;
        let (standard, profile) = self.marks()?;
        let conflicts = self.drift.lock().unwrap().conflicts.clone();
        let machines: Vec<DriftMachine> = view
            .machines
            .iter()
            .map(|m| DriftMachine {
                id: m.id.clone(),
                name: m.name.clone(),
                online: m.status != "offline",
                reported: inv.contains_key(&m.id),
            })
            .collect();
        let reporting: Vec<&DriftMachine> = machines.iter().filter(|m| m.reported).collect();
        let mut keys: BTreeMap<String, ConfigItem> = BTreeMap::new();
        for (i, _) in inv.values() {
            for item in &i.items {
                keys.entry(item.key.clone()).or_insert_with(|| item.clone());
            }
        }
        let mut rows = Vec::new();
        for (key, first) in keys {
            let cells: Vec<DriftCell> = reporting
                .iter()
                .map(|m| {
                    let i = &inv[&m.id].0;
                    let item = i.items.iter().find(|x| x.key == key);
                    DriftCell {
                        machine: m.id.clone(),
                        hash: item.map(|x| x.hash.clone()).unwrap_or_default(),
                        modified_ms: item.map(|x| x.modified_ms).unwrap_or(0),
                        size: item.map(|x| x.size).unwrap_or(0),
                        uses: if first.kind == "skill" {
                            i.skill_use.get(&first.name).copied().unwrap_or(0)
                        } else {
                            0
                        },
                    }
                })
                .collect();
            let present: BTreeSet<&str> = cells
                .iter()
                .filter(|c| !c.hash.is_empty())
                .map(|c| c.hash.as_str())
                .collect();
            let status = if present.len() > 1 {
                "differs"
            } else if cells.iter().any(|c| c.hash.is_empty()) {
                "missing"
            } else {
                "same"
            };
            rows.push(DriftRow {
                status: status.into(),
                standard: standard.get(&key).cloned().unwrap_or_default(),
                in_profile: profile.contains(&key),
                copyable: copyable(&first.kind),
                conflict: conflicts.get(&key).cloned().unwrap_or_default(),
                key,
                kind: first.kind,
                agent: first.agent,
                name: first.name,
                cells,
            });
        }
        let mut tools: BTreeSet<String> = BTreeSet::new();
        for (i, _) in inv.values() {
            tools.extend(i.versions.keys().cloned());
        }
        let versions = tools
            .into_iter()
            .map(|tool| {
                let cells: Vec<String> = reporting
                    .iter()
                    .map(|m| {
                        inv[&m.id]
                            .0
                            .versions
                            .get(&tool)
                            .cloned()
                            .unwrap_or_default()
                    })
                    .collect();
                let distinct: BTreeSet<&String> = cells.iter().collect();
                VersionRow {
                    differs: distinct.len() > 1,
                    tool,
                    cells,
                }
            })
            .collect();
        Ok(DriftView {
            machines,
            rows,
            versions,
            now_ms: wh_core::now_ms(),
        })
    }

    async fn content_of(&self, machine: &str, key: &str) -> Result<Content> {
        if machine == self.id {
            self.config_read(key)
        } else {
            crate::peer::call_machine(
                self,
                machine,
                "/peer/v1/config/read",
                &ReadReq {
                    key: key.to_string(),
                },
            )
            .await
        }
    }

    /// What differs between two machines' copies of an item, with credentials hidden.
    pub async fn drift_diff(&self, key: &str, a: &str, b: &str) -> Result<Vec<FileDiff>> {
        let (a, b) = (self.machine_id(a)?, self.machine_id(b)?);
        let kind = key.split('/').nth(1).unwrap_or("").to_string();
        let name = |id: &str| {
            self.fleet_view()
                .ok()
                .and_then(|v| v.machines.into_iter().find(|m| m.id == id).map(|m| m.name))
                .unwrap_or_else(|| id.chars().take(8).collect())
        };
        let texts = |c: Result<Content>| -> BTreeMap<String, Option<String>> {
            let Ok(c) = c else { return BTreeMap::new() };
            c.files
                .iter()
                .map(|f| {
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(&f.b64)
                        .unwrap_or_default();
                    // Compared the way they are hashed: with the home directory's path replaced.
                    let text = String::from_utf8(bytes).ok().map(|t| {
                        veil(
                            &kind,
                            &if c.home.is_empty() {
                                t
                            } else {
                                t.replace(&c.home, HOME_MARK)
                            },
                        )
                    });
                    (f.path.clone(), text)
                })
                .collect()
        };
        let (left, right) = (
            texts(self.content_of(&a, key).await),
            texts(self.content_of(&b, key).await),
        );
        let (an, bn) = (name(&a), name(&b));
        let paths: BTreeSet<&String> = left.keys().chain(right.keys()).collect();
        let mut out = Vec::new();
        for p in paths {
            let (l, r) = (left.get(p), right.get(p));
            let state = match (l, r) {
                (Some(_), None) => format!("only on {an}"),
                (None, Some(_)) => format!("only on {bn}"),
                (Some(x), Some(y)) if x == y => continue,
                _ => "differs".to_string(),
            };
            let text = |x: Option<&Option<String>>| x.cloned().flatten();
            let diff = match (text(l), text(r)) {
                (Some(x), Some(y)) => similar::TextDiff::from_lines(&x, &y)
                    .unified_diff()
                    .context_radius(3)
                    .header(&an, &bn)
                    .to_string(),
                (Some(x), None) if r.is_none() => x.lines().map(|l| format!("-{l}\n")).collect(),
                (None, Some(y)) if l.is_none() => y.lines().map(|l| format!("+{l}\n")).collect(),
                _ => "(not text; the two copies differ)".to_string(),
            };
            out.push(FileDiff {
                path: p.clone(),
                state,
                diff: diff.chars().take(200_000).collect(),
            });
        }
        Ok(out)
    }

    /// Copy one machine's item over the others'. Only the human does this.
    pub async fn drift_copy(&self, caller: &Caller, req: &CopyReq) -> Result<CopyResult> {
        if caller.session.is_some() {
            bail!("only the human copies configuration between machines");
        }
        let kind = req.key.split('/').nth(1).unwrap_or("");
        if !copyable(kind) {
            bail!("{} cannot be copied by Wheelhouse: it holds paths and credentials particular to a machine. Change it by hand.", req.key);
        }
        let from = self.machine_id(&req.from)?;
        let view = self.fleet_view()?;
        let to: Vec<String> = if req.to.is_empty() {
            view.machines
                .iter()
                .filter(|m| m.id != from && m.status != "offline")
                .map(|m| m.id.clone())
                .collect()
        } else {
            req.to
                .iter()
                .map(|t| self.machine_id(t))
                .collect::<Result<_>>()?
        };
        let name = |id: &str| {
            view.machines
                .iter()
                .find(|m| m.id == id)
                .map(|m| m.name.clone())
                .unwrap_or_default()
        };
        let mut res = CopyResult::default();
        for t in to.iter().filter(|t| **t != from) {
            let pull = PullReq {
                key: req.key.clone(),
                from: from.clone(),
                why: "human".into(),
            };
            let done: Result<String> = if *t == self.id {
                self.config_pull(&pull).await
            } else {
                crate::peer::call_machine::<_, serde_json::Value>(
                    self,
                    t,
                    "/peer/v1/config/pull",
                    &pull,
                )
                .await
                .map(|_| String::new())
            };
            match done {
                Ok(_) => res.copied.push(name(t)),
                Err(e) => res.failed.push(format!("{}: {e:#}", name(t))),
            }
        }
        self.sync_now(std::time::Duration::from_millis(1500)).await;
        Ok(res)
    }

    /// Mark one machine's copy as the standard, or clear the mark with an empty machine.
    pub fn drift_standard(&self, caller: &Caller, key: &str, machine: &str) -> Result<()> {
        if caller.session.is_some() {
            bail!("only the human marks a standard");
        }
        let machine = if machine.is_empty() {
            String::new()
        } else {
            self.machine_id(machine)?
        };
        self.append(
            Author::human(),
            STANDARD,
            &Standard {
                key: key.to_string(),
                machine,
            },
        )?;
        Ok(())
    }

    /// Add an item to the sync profile, or take it out.
    pub fn drift_profile(&self, caller: &Caller, key: &str, on: bool) -> Result<()> {
        if caller.session.is_some() {
            bail!("only the human changes the sync profile");
        }
        if on && !copyable(key.split('/').nth(1).unwrap_or("")) {
            bail!("{key} cannot be kept in step by Wheelhouse; only skills, commands, subagents and instruction files can");
        }
        self.append(
            Author::human(),
            PROFILE,
            &Profile {
                key: key.to_string(),
                on,
            },
        )?;
        Ok(())
    }

    fn bases(&self) -> BTreeMap<String, String> {
        self.store
            .meta_get("drift-base")
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn base_set(&self, key: &str, hash: &str) {
        let mut b = self.bases();
        if b.get(key).map(String::as_str) != Some(hash) {
            b.insert(key.to_string(), hash.to_string());
            let _ = self
                .store
                .meta_set("drift-base", &serde_json::to_string(&b).unwrap_or_default());
        }
    }

    /// Keep this machine's copy of each profile item in step with the fleet,
    /// and note a conflict where that would overwrite a change made here.
    async fn profile_round(&self) -> Result<()> {
        let (standard, profile) = self.marks()?;
        let view = self.fleet_view()?;
        let inv = self.inventories()?;
        let fresh = 3 * self.cfg.timing.offline_after.as_millis() as u64;
        let now = wh_core::now_ms();
        let online: Vec<&str> = view
            .machines
            .iter()
            .filter(|m| !m.is_self && m.status != "offline")
            .map(|m| m.id.as_str())
            .filter(|id| {
                inv.get(*id)
                    .is_some_and(|(_, r)| now.saturating_sub(*r) < fresh.max(600_000))
            })
            .collect();
        let hash_on = |machine: &str, key: &str| {
            inv.get(machine)
                .and_then(|(i, _)| i.items.iter().find(|x| x.key == key))
                .map(|x| x.hash.clone())
                .unwrap_or_default()
        };
        let mine: BTreeMap<String, String> = collect(self.user_home())
            .into_iter()
            .map(|(i, _)| (i.key, i.hash))
            .collect();
        let bases = self.bases();
        let name = |id: &str| {
            view.machines
                .iter()
                .find(|m| m.id == id)
                .map(|m| m.name.clone())
                .unwrap_or_default()
        };
        let mut conflicts = BTreeMap::new();
        for key in &profile {
            let h = mine.get(key).cloned().unwrap_or_default();
            let base = bases.get(key).cloned();
            let others: Vec<(&str, String)> =
                online.iter().map(|m| (*m, hash_on(m, key))).collect();
            if others.is_empty() {
                continue;
            }
            if others.iter().all(|(_, x)| *x == h) {
                if !h.is_empty() {
                    self.base_set(key, &h);
                }
                continue;
            }
            let edited_here = base.as_ref().is_some_and(|b| *b != h);
            let from: Option<String> = match standard.get(key) {
                Some(s) if *s == self.id => None,
                Some(s) => {
                    let theirs = hash_on(s, key);
                    if theirs.is_empty() || !online.contains(&s.as_str()) || theirs == h {
                        None
                    } else if edited_here && base.as_deref() != Some(theirs.as_str()) {
                        conflicts.insert(
                            key.clone(),
                            format!("changed here and differs from the standard on {}", name(s)),
                        );
                        None
                    } else {
                        Some(s.clone())
                    }
                }
                None => match &base {
                    None => {
                        conflicts.insert(
                            key.clone(),
                            "the machines' copies differ and none is marked as the standard"
                                .to_string(),
                        );
                        None
                    }
                    Some(b) => {
                        let changed: BTreeSet<&String> = others
                            .iter()
                            .map(|(_, x)| x)
                            .filter(|x| *x != b && !x.is_empty())
                            .collect();
                        if edited_here {
                            if changed.iter().any(|x| **x != h) {
                                conflicts.insert(
                                    key.clone(),
                                    "changed on more than one machine since they last matched"
                                        .to_string(),
                                );
                            }
                            None
                        } else if changed.len() > 1 {
                            conflicts.insert(key.clone(), "changed differently on more than one machine since they last matched".to_string());
                            None
                        } else {
                            changed.iter().next().and_then(|want| {
                                others
                                    .iter()
                                    .find(|(_, x)| x == *want)
                                    .map(|(m, _)| m.to_string())
                            })
                        }
                    }
                },
            };
            if let Some(from) = from {
                match self
                    .config_pull(&PullReq {
                        key: key.clone(),
                        from: from.clone(),
                        why: "profile".into(),
                    })
                    .await
                {
                    Ok(_) => tracing::info!(%key, "brought in step with {}", name(&from)),
                    Err(e) => {
                        conflicts.insert(
                            key.clone(),
                            format!("could not be copied from {}: {e:#}", name(&from)),
                        );
                    }
                }
            }
        }
        self.drift.lock().unwrap().conflicts = conflicts;
        Ok(())
    }
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        false
    }
}

fn set_executable(p: &Path, on: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            p,
            std::fs::Permissions::from_mode(if on { 0o755 } else { 0o644 }),
        );
    }
    #[cfg(not(unix))]
    {
        let _ = (p, on);
    }
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        for rel in walk(from) {
            let dest = to.join(&rel);
            std::fs::create_dir_all(dest.parent().unwrap_or(to))?;
            std::fs::copy(from.join(&rel), dest)?;
        }
    } else {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

/// Versions of the tools a session depends on.
async fn versions() -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    out.insert(
        "wheelhoused".to_string(),
        env!("CARGO_PKG_VERSION").to_string(),
    );
    for (tool, program) in [
        ("claude code", "claude"),
        ("codex", "codex"),
        ("rex", "rex"),
        ("git", "git"),
        ("node", "node"),
    ] {
        let Some(path) = wh_adapters::find_program(program) else {
            continue;
        };
        let run = tokio::process::Command::new(&path)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        if let Ok(Ok(o)) = tokio::time::timeout(std::time::Duration::from_secs(10), run).await {
            let text = String::from_utf8_lossy(&o.stdout);
            // The first thing on the first line that looks like a version number.
            let v = text
                .lines()
                .next()
                .unwrap_or("")
                .split_whitespace()
                .find(|w| {
                    w.trim_start_matches('v')
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_digit())
                        && w.contains('.')
                })
                .unwrap_or("")
                .trim_start_matches('v')
                .trim_end_matches([',', ')'])
                .to_string();
            if !v.is_empty() {
                out.insert(tool.to_string(), v);
            }
        }
    }
    out
}

/// Scan, publish, and keep the sync profile in step.
pub(crate) async fn watch(d: Arc<Daemon>) {
    loop {
        tokio::time::sleep(d.cfg.timing.drift).await;
        if !d.initialized() {
            continue;
        }
        let now = wh_core::now_ms();
        if d.cfg.tool_versions && now.saturating_sub(d.drift.lock().unwrap().versions_ms) > 600_000
        {
            let v = versions().await;
            let mut st = d.drift.lock().unwrap();
            st.versions = v;
            st.versions_ms = now;
        }
        let dd = d.clone();
        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || dd.drift_publish(false)).await {
            tracing::warn!("configuration inventory: {e:#}");
        }
        if let Err(e) = d.profile_round().await {
            tracing::warn!("sync profile: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_homes_with_the_same_content_hash_alike() {
        let base = std::env::temp_dir().join(format!(
            "wh-drift-{}",
            hex::encode(wh_core::random_bytes::<4>())
        ));
        let mut hashes = Vec::new();
        for user in ["chris", "wavrin"] {
            let home = base.join(user);
            std::fs::create_dir_all(home.join(".claude/skills/deploy/scripts")).unwrap();
            std::fs::write(
                home.join(".claude/skills/deploy/SKILL.md"),
                format!(
                    "---\nname: deploy\n---\nRun {}/bin/deploy\n",
                    home.display()
                ),
            )
            .unwrap();
            std::fs::write(
                home.join(".claude/skills/deploy/scripts/go.sh"),
                "#!/bin/sh\necho go\n",
            )
            .unwrap();
            std::fs::write(home.join(".claude/skills/deploy/.DS_Store"), user).unwrap();
            std::fs::write(home.join(".claude/settings.json"), format!(r#"{{"model":"fable","hooks":{{"Stop":[{{"hooks":[{{"type":"command","command":"{}/.local/bin/wheelhouse hook"}}]}}]}}}}"#, home.display())).unwrap();
            std::fs::write(home.join(".claude.json"), r#"{"mcpServers":{"search":{"command":"npx","args":["search-mcp"],"env":{"SEARCH_API_KEY":"PLANTED-SECRET-aaa111"}}},"projects":{"x":1}}"#).unwrap();
            let items: BTreeMap<String, String> = collect(&home)
                .into_iter()
                .map(|(i, _)| (i.key, i.hash))
                .collect();
            assert_eq!(items.len(), 4, "{items:?}");
            hashes.push(items);
        }
        assert_eq!(hashes[0], hashes[1]);
        let home = base.join("chris");
        std::fs::write(
            home.join(".claude/skills/deploy/scripts/go.sh"),
            "#!/bin/sh\necho went\n",
        )
        .unwrap();
        let after: BTreeMap<String, String> = collect(&home)
            .into_iter()
            .map(|(i, _)| (i.key, i.hash))
            .collect();
        assert_ne!(
            after["claude-code/skill/deploy"],
            hashes[0]["claude-code/skill/deploy"]
        );
        assert_eq!(
            after["claude-code/mcp/search"],
            hashes[0]["claude-code/mcp/search"]
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn credentials_in_server_settings_are_never_shown() {
        let json = "{\n  \"command\": \"npx\",\n  \"env\": {\n    \"SEARCH_API_KEY\": \"PLANTED-SECRET-aaa111\",\n    \"REGION\": \"us\"\n  },\n  \"headers\": {\n    \"X-Thing\": \"PLANTED-SECRET-bbb222\"\n  },\n  \"args\": [\n    \"serve\"\n  ]\n}";
        let shown = veil("mcp", json);
        assert!(!shown.contains("PLANTED"), "{shown}");
        assert!(
            shown.contains("\"SEARCH_API_KEY\": [hidden]") && shown.contains("\"REGION\": [hidden]")
                && shown.contains("\"serve\"")
                && shown.contains("\"command\": \"npx\""),
            "{shown}"
        );
        let toml = "command = \"npx\"\n\n[env]\nSEARCH_API_KEY = \"PLANTED-SECRET-ccc333\"\n\n[other]\nkeep = \"yes\"\n";
        let shown = veil("mcp", toml);
        assert!(
            !shown.contains("PLANTED") && shown.contains("keep = \"yes\""),
            "{shown}"
        );
    }

    #[test]
    fn only_plain_names_are_written() {
        let home = Path::new("/home/u");
        assert!(place(home, "claude-code/skill/deploy").is_ok());
        assert!(place(home, "claude-code/command/git/commit.md").is_ok());
        for bad in [
            "claude-code/skill/../x",
            "claude-code/skill/a/b",
            "claude-code/command/../../.ssh/authorized_keys",
            "claude-code/command/.hidden",
            "claude-code/mcp/search",
            "claude-code/settings/settings.json",
            "codex/instructions/other.md",
        ] {
            assert!(place(home, bad).is_err(), "{bad}");
        }
        assert!(
            !safe_rel("../x")
                && !safe_rel("/etc/passwd")
                && !safe_rel("a//b")
                && safe_rel("scripts/go.sh")
        );
    }
}
