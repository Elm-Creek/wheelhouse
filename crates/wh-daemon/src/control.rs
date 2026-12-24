//! Starting an agent session, reading what one shows, and stopping one, from
//! any machine in the fleet. All three are the human's: an agent starting
//! agents, or reading another session's terminal, is not something a session
//! may ask for.

use crate::tasks::Caller;
use crate::Daemon;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StartReq {
    /// Machine name or id; this machine when empty.
    #[serde(default)]
    pub machine: String,
    pub repo: String,
    /// "claude-code" or "codex"; the first one installed when empty.
    #[serde(default)]
    pub agent: String,
    /// A task for the session to pick up.
    #[serde(default)]
    pub task: String,
    /// What to tell the agent first. May be empty: the agent then waits for you.
    #[serde(default)]
    pub prompt: String,
    /// Work in a fresh worktree, leaving the repository's own checkout alone.
    #[serde(default)]
    pub worktree: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionRef {
    #[serde(default)]
    pub machine: String,
    pub session: String,
    #[serde(default)]
    pub lines: Option<usize>,
}

impl Daemon {
    fn target(&self, machine: &str) -> Result<String> {
        if machine.trim().is_empty() {
            Ok(self.id.clone())
        } else {
            self.machine_id(machine)
        }
    }

    /// Start an agent on a machine. Returns the terminal it runs in.
    pub async fn session_start(&self, caller: &Caller, mut req: StartReq) -> Result<String> {
        self.human(caller, &format!("start an agent session in {}", req.repo), false)?;
        if req.repo.trim().is_empty() {
            bail!("say which repository to start in");
        }
        let machine = self.target(&req.machine)?;
        if !req.task.is_empty() {
            // Checked here, where the board is known to be current for the person asking.
            let t = self.task(&req.task)?;
            if req.prompt.trim().is_empty() {
                req.prompt = format!("Work on Wheelhouse task {} \"{}\". Claim it with the task_claim tool first, set it in progress, and complete it with a summary when you are done.", t.id, t.title);
            } else {
                req.prompt = format!("{}\n\nThis is for Wheelhouse task {} \"{}\": claim it with the task_claim tool first.", req.prompt.trim(), t.id, t.title);
            }
        }
        if machine == self.id {
            self.session_start_here(&req).await
        } else {
            let v: serde_json::Value = crate::peer::call_machine(self, &machine, "/peer/v1/session/start", &req).await?;
            Ok(v["block"].as_str().unwrap_or_default().to_string())
        }
    }

    pub(crate) async fn session_start_here(&self, req: &StartReq) -> Result<String> {
        if self.sessions.name() == "none" {
            bail!("{} has no session layer, so it cannot start an agent", self.name);
        }
        let agent = if req.agent.is_empty() { ["claude-code", "codex"].iter().find(|a| self.agents.contains_key(**a)).map(|a| a.to_string()).unwrap_or_default() } else { req.agent.clone() };
        let program = self.agents.get(&agent).ok_or_else(|| anyhow!("{} is not installed on {}", if agent.is_empty() { "no agent" } else { &agent }, self.name))?.clone();
        let repo = self.find_repo(&req.repo, "").await.ok_or_else(|| anyhow!("no repository named {} in {} on {}", req.repo, self.cfg.repos_dir.display(), self.name))?;
        let dir = if req.worktree {
            let tag = hex::encode(wh_core::random_bytes::<3>());
            let wt = self.cfg.repos_dir.join(".worktrees").join(format!("{}-{tag}", req.repo));
            crate::handoff::git(&repo, &["worktree", "add", "-q", "-b", &format!("wheelhouse/{tag}"), &wt.to_string_lossy(), "HEAD"], &[]).await.context("making a worktree for the session")?;
            wt
        } else {
            repo
        };
        let mut argv = vec![program];
        if !req.prompt.trim().is_empty() {
            argv.push(req.prompt.trim().to_string());
        }
        self.sessions.start(&dir, &argv, &format!("{} · {}", req.repo, agent)).await
    }

    /// The last lines a session's terminal shows, with anything that looks like a secret masked.
    pub async fn session_screen(&self, caller: &Caller, r: &SessionRef) -> Result<String> {
        if caller.session.is_some() {
            bail!("only the human can read a session's terminal");
        }
        let machine = self.target(&r.machine)?;
        if machine == self.id {
            self.session_screen_here(r).await
        } else {
            let v: serde_json::Value = crate::peer::call_machine(self, &machine, "/peer/v1/session/screen", r).await?;
            Ok(v["text"].as_str().unwrap_or_default().to_string())
        }
    }

    pub(crate) async fn session_screen_here(&self, r: &SessionRef) -> Result<String> {
        let text = self.sessions.screen(&r.session, r.lines.unwrap_or(200).clamp(1, 2000)).await?;
        Ok(crate::audit::redact(&text))
    }

    /// Ask the agent in a session to exit.
    pub async fn session_stop(&self, caller: &Caller, r: &SessionRef) -> Result<()> {
        self.human(caller, "stop an agent session", false)?;
        let machine = self.target(&r.machine)?;
        if machine == self.id {
            self.sessions.stop(&r.session).await
        } else {
            let _: serde_json::Value = crate::peer::call_machine(self, &machine, "/peer/v1/session/stop", r).await?;
            Ok(())
        }
    }
}

fn yes() -> bool {
    true
}

/// The settings of this machine a person changes, as its config file holds them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    pub repos_dir: String,
    pub idle_minutes: u64,
    pub idle_cpu: f32,
    pub alert_waiting_minutes: u64,
    pub desktop_notify: bool,
    /// "", "ntfy", "pushover" or "webhook".
    pub notify_kind: String,
    pub notify_url: String,
    /// An app from before this setting does not send it; that must not turn it off.
    #[serde(default = "yes")]
    pub update_check: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub file: String,
}

impl Daemon {
    pub fn settings(&self) -> Settings {
        Settings {
            repos_dir: self.cfg.repos_dir.display().to_string(),
            idle_minutes: self.cfg.timing.idle_for.as_secs() / 60,
            idle_cpu: self.cfg.idle_cpu,
            alert_waiting_minutes: self.cfg.alert_waiting.as_secs() / 60,
            desktop_notify: self.cfg.desktop_notify,
            notify_kind: self.cfg.notify_kind.clone(),
            notify_url: self.cfg.notify_url.clone(),
            update_check: self.cfg.update_check,
            tags: self.tags(),
            machine: self.name.clone(),
            file: wh_core::paths::config(&self.cfg.home).display().to_string(),
        }
    }

    /// Write this machine's settings to its config file, keeping every line of
    /// the file this page does not own. They take effect when the daemon restarts.
    pub fn settings_set(&self, caller: &Caller, s: &Settings) -> Result<()> {
        self.human(caller, "change this machine's settings", false)?;
        if !std::path::Path::new(&s.repos_dir).is_dir() {
            bail!("{} is not a folder on {}", s.repos_dir, self.name);
        }
        if !["", "ntfy", "pushover", "webhook"].contains(&s.notify_kind.as_str()) {
            bail!("phone notifications go through ntfy, pushover or a webhook");
        }
        if matches!(s.notify_kind.as_str(), "ntfy" | "webhook") && !s.notify_url.starts_with("https://") {
            bail!("the notification address must start with https://");
        }
        if !(1.0..=100.0).contains(&s.idle_cpu) || s.idle_minutes == 0 || s.alert_waiting_minutes == 0 {
            bail!("the times must be at least one minute, and the processor limit between 1 and 100");
        }
        let path = wh_core::paths::config(&self.cfg.home);
        let mut t: toml::Table = match std::fs::read_to_string(&path) {
            Ok(text) => text.parse().with_context(|| format!("reading {}", path.display()))?,
            Err(_) => toml::Table::new(),
        };
        t.insert("repos_dir".into(), s.repos_dir.clone().into());
        t.insert("idle_minutes".into(), (s.idle_minutes as i64).into());
        t.insert("idle_cpu".into(), (s.idle_cpu as f64).into());
        t.insert("alert_waiting_minutes".into(), (s.alert_waiting_minutes as i64).into());
        t.insert("desktop_notify".into(), s.desktop_notify.into());
        t.insert("update_check".into(), s.update_check.into());
        if s.notify_kind.is_empty() {
            t.remove("notify");
        } else {
            let mut n = toml::Table::new();
            n.insert("kind".into(), s.notify_kind.clone().into());
            if !s.notify_url.is_empty() {
                n.insert("url".into(), s.notify_url.clone().into());
            }
            t.insert("notify".into(), n.into());
        }
        let text = toml::to_string(&t)?;
        // Never leave a file the daemon cannot start from.
        let tmp = path.with_extension("toml.new");
        std::fs::write(&tmp, &text)?;
        let check = crate::config::Config::check(&text);
        if let Err(e) = check {
            let _ = std::fs::remove_file(&tmp);
            bail!("those settings would not load: {e}");
        }
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }
}

pub(crate) const RESET_MARKER: &str = "reset-on-start";

impl Daemon {
    /// Have this machine forget its fleet the next time the daemon starts: its
    /// copy of the log is deleted and it gets a new identity. The other
    /// machines keep the log; nothing is taken from them.
    pub fn reset_request(&self, caller: &Caller) -> Result<()> {
        self.human(caller, &format!("make {} forget its fleet and its copy of the log", self.name), true)?;
        if self.sessions_now.lock().unwrap().iter().any(|s| s.state == "working") {
            bail!("an agent session is working on {}; stop it or let it finish first", self.name);
        }
        std::fs::write(self.cfg.home.join(RESET_MARKER), b"")?;
        Ok(())
    }
}

/// One thing a search found.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Hit {
    /// "task", "chat", "memory", "job" or "timeline".
    pub kind: String,
    /// What to open: a task id, a chat room, a note id, a job id; empty for a timeline line.
    pub id: String,
    pub title: String,
    /// The part of the text around the first word found.
    pub text: String,
    pub ts_ms: u64,
}

/// The text around the first place any of `words` appears, on one line.
fn excerpt(text: &str, words: &[String]) -> String {
    let flat: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let low: String = flat.iter().flat_map(|c| c.to_lowercase().next()).collect();
    let low: Vec<char> = low.chars().collect();
    let at = words.iter().filter_map(|w| { let w: Vec<char> = w.chars().collect(); low.windows(w.len().max(1)).position(|x| x == w.as_slice()) }).min().unwrap_or(0);
    let from = at.saturating_sub(60);
    let to = (at + 140).min(flat.len());
    format!("{}{}{}", if from > 0 { "…" } else { "" }, flat[from..to].iter().collect::<String>(), if to < flat.len() { "…" } else { "" })
}

impl Daemon {
    /// Look for every word of `q` in tasks, chat, shared memory, jobs and the timeline.
    /// Newest first within each kind; at most `per` of each.
    pub fn search(&self, q: &str, per: usize) -> Result<Vec<Hit>> {
        let words: Vec<String> = q.to_lowercase().split_whitespace().map(str::to_string).collect();
        if words.is_empty() {
            return Ok(vec![]);
        }
        let per = if per == 0 { 20 } else { per.min(100) };
        let has = |hay: &str| { let h = hay.to_lowercase(); words.iter().all(|w| h.contains(w.as_str())) };
        let mut out = Vec::new();
        let mut take = |mut hits: Vec<Hit>| {
            hits.sort_by(|a, b| b.ts_ms.cmp(&a.ts_ms));
            hits.truncate(per);
            out.extend(hits);
        };

        take(self.board()?.tasks.values().filter_map(|t| {
            let all = format!("{} {} {} {} {} {}", t.id, t.title, t.description, t.summary, t.repo, t.comments.iter().map(|c| c.body.as_str()).collect::<Vec<_>>().join(" "));
            has(&all).then(|| Hit { kind: "task".into(), id: t.id.clone(), title: format!("{} · {}", t.title, t.status.replace('_', " ")), text: excerpt(&format!("{} {} {}", t.description, t.summary, t.comments.iter().map(|c| c.body.as_str()).collect::<Vec<_>>().join(" ")), &words), ts_ms: t.updated_ms })
        }).collect());

        let rooms: std::collections::HashMap<String, String> = self.chat_rooms()?.into_iter().map(|r| (r.id, r.name)).collect();
        take(self.chat_all()?.into_iter().filter(|m| has(&m.body)).map(|m| Hit { kind: "chat".into(), title: format!("{} in {}", if m.from_kind == "human" { "You".to_string() } else if m.from_agent.is_empty() { m.from_kind.clone() } else { format!("{} on {}", m.from_agent, m.from_machine_name) }, rooms.get(&m.room).cloned().unwrap_or_else(|| m.room.clone())), id: m.room, text: excerpt(&m.body, &words), ts_ms: wh_core::clock::id_ms(&m.id).unwrap_or(0) }).collect());

        take(self.memories()?.into_iter().filter(|m| matches!(m.status.as_str(), "approved" | "held") && has(&format!("{} {} {} {}", m.id, m.text, m.repo, m.machine_name))).map(|m| Hit { kind: "memory".into(), title: format!("{} · {}", m.id, if m.status == "held" { "waiting for review" } else { "shared" }), id: m.id, text: excerpt(&m.text, &words), ts_ms: m.created_ms }).collect());

        take(self.jobs()?.into_iter().filter(|j| has(&format!("{} {} {} {}", j.id, j.name, j.instructions, j.repo))).map(|j| Hit { kind: "job".into(), title: j.name.clone(), id: j.id, text: excerpt(&j.instructions, &words), ts_ms: j.created_ms }).collect());

        take(self.audit(&crate::audit::Query { q: q.to_string(), limit: per, ..Default::default() })?.into_iter().map(|a| Hit { kind: "timeline".into(), id: String::new(), title: format!("{} on {}", if a.by == "human" { "You" } else { a.by.as_str() }, a.machine_name), text: excerpt(&a.text, &words), ts_ms: a.ts_ms }).collect());
        Ok(out)
    }
}

/// A copy of the log in a file: one line that says what it is, then one entry a line.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BackupInfo {
    pub path: String,
    pub fleet_id: String,
    pub fleet_name: String,
    pub machine: String,
    pub made_ms: u64,
    pub events: u64,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Restored {
    pub read: u64,
    pub added: u64,
    pub rejected: Vec<String>,
}

const BACKUP_MARK: &str = "wheelhouse-log-backup-1";

impl Daemon {
    pub fn backup_dir(&self) -> std::path::PathBuf {
        self.cfg.home.join("backups")
    }

    /// Write every entry of the log to a file in `dir` (this machine's backup
    /// folder when empty). The file is not encrypted: the log holds no secret
    /// values, but it does hold task, chat and memory text.
    pub fn backup(&self, caller: &Caller, dir: &str) -> Result<BackupInfo> {
        use std::io::Write;
        self.human(caller, "write an unencrypted copy of the fleet's log to a file", true)?;
        let members = self.members().ok_or_else(|| anyhow!("this machine is not in a fleet yet"))?;
        let dir = if dir.trim().is_empty() { self.backup_dir() } else { std::path::PathBuf::from(dir.trim()) };
        std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
        let name: String = members.fleet_name.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
        let path = dir.join(format!("wheelhouse-{name}-{}.whlog", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        let mut info = BackupInfo { path: path.display().to_string(), fleet_id: members.fleet_id.clone(), fleet_name: members.fleet_name.clone(), machine: self.name.clone(), made_ms: wh_core::now_ms(), events: self.store.count()?, bytes: 0 };
        let tmp = path.with_extension("whlog.part");
        {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = std::io::BufWriter::new(opts.open(&tmp).with_context(|| format!("writing in {}", dir.display()))?);
            let mut written = 0u64;
            let mut body = Vec::new();
            // Each machine's entries in order, so a restore can check every chain as it reads.
            for (origin, last) in self.store.vector()? {
                let mut at = 0;
                while at < last {
                    let batch = self.store.events_after(&origin, at, 500)?;
                    let Some(end) = batch.last().map(|e| e.seq) else { break };
                    for ev in &batch {
                        serde_json::to_writer(&mut body, ev)?;
                        body.push(b'\n');
                        written += 1;
                    }
                    at = end;
                }
            }
            info.events = written;
            writeln!(f, "{}", serde_json::json!({"format": BACKUP_MARK, "info": info}))?;
            f.write_all(&body)?;
            f.flush()?;
        }
        std::fs::rename(&tmp, &path)?;
        info.bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        Ok(info)
    }

    /// The backups in this machine's backup folder, newest first.
    pub fn backups(&self) -> Vec<BackupInfo> {
        let mut out: Vec<BackupInfo> = std::fs::read_dir(self.backup_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "whlog"))
            .filter_map(|e| {
                use std::io::BufRead;
                let mut first = String::new();
                std::io::BufReader::new(std::fs::File::open(e.path()).ok()?).read_line(&mut first).ok()?;
                let v: serde_json::Value = serde_json::from_str(&first).ok()?;
                let mut info: BackupInfo = serde_json::from_value(v["info"].clone()).ok()?;
                info.path = e.path().display().to_string();
                info.bytes = e.metadata().map(|m| m.len()).unwrap_or(0);
                Some(info)
            })
            .collect();
        out.sort_by(|a, b| b.made_ms.cmp(&a.made_ms));
        out
    }

    /// Add back the entries of a backup that this machine does not hold. Each
    /// is checked exactly as one arriving from another machine is: signed by a
    /// member, and the next link in that machine's chain. Nothing is replaced.
    pub fn restore(&self, caller: &Caller, path: &str) -> Result<Restored> {
        self.human(caller, "add entries from a backup file to the log", true)?;
        let members = self.members().ok_or_else(|| anyhow!("join or start the fleet first; a backup is restored into a machine that is in it"))?;
        let text = std::fs::read_to_string(path.trim()).with_context(|| format!("reading {}", path.trim()))?;
        let mut lines = text.lines();
        let head: serde_json::Value = serde_json::from_str(lines.next().unwrap_or_default()).map_err(|_| anyhow!("this is not a Wheelhouse backup file"))?;
        if head["format"] != BACKUP_MARK {
            bail!("this is not a Wheelhouse backup file");
        }
        if head["info"]["fleet_id"].as_str() != Some(members.fleet_id.as_str()) {
            bail!("this backup is of another fleet ({}), not {}", head["info"]["fleet_name"].as_str().unwrap_or("unnamed"), members.fleet_name);
        }
        let mut events = Vec::new();
        for (n, line) in lines.enumerate().filter(|(_, l)| !l.trim().is_empty()) {
            events.push(serde_json::from_str::<wh_core::Event>(line).map_err(|e| anyhow!("line {} of the backup cannot be read: {e}", n + 2))?);
        }
        let read = events.len() as u64;
        let (_, report) = wh_sync::apply(&self.store, &self.clock, members, events, vec![])?;
        if report.membership_changed {
            self.reload_members()?;
        }
        self.wake.notify_one();
        Ok(Restored { read, added: report.added, rejected: report.rejected })
    }
}
