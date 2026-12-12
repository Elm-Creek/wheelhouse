//! Tokens and quota. The daemon reads each agent's own records on disk,
//! totals them per session, day, repository and model, and publishes the
//! result. Limits come from the provider where it reports them (Claude Code
//! through its status line, Codex through its session files and app server);
//! where it does not, recent use is shown and labelled as an estimate.

use crate::Daemon;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use wh_adapters::usage::{self, FileUsage};
use wh_core::api::{Quota, QuotaWindow, SessionUsage, TaskUsage, Tokens, UsageDay, UsageView};
use wh_core::Author;

const KEEP_MS: u64 = 30 * 24 * 3600 * 1000;
const HOUR_MS: u64 = 3600 * 1000;
/// How often a running session's totals are written to the log.
const RECORD_EVERY_MS: u64 = 10 * 60 * 1000;
pub const SESSION_USAGE: &str = "session.usage";

/// What a machine publishes about its own usage.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Report {
    pub days: Vec<UsageDay>,
    pub sessions: Vec<SessionUsage>,
    pub quota: Vec<Quota>,
}

#[derive(Default)]
pub(crate) struct State {
    /// Requests whose answer is being typed right now, so the session moving on is not read as "answered at the terminal".
    pub approving: std::collections::HashSet<String>,
    /// Parsed records, by file, with the modified time and size they were read at.
    cache: HashMap<PathBuf, (u64, u64, Arc<FileUsage>)>,
    /// Terminal id -> the record file its agent said it writes.
    pub transcripts: HashMap<String, PathBuf>,
    /// The agent's own cost figure, by the agent's session id.
    pub agent_cost: HashMap<String, f64>,
    /// Limits the providers reported, by agent.
    pub reported: HashMap<String, Quota>,
    /// Totals last written to the log, by the agent's session id: (total, when).
    recorded: HashMap<String, (u64, u64)>,
    /// Live usage by Wheelhouse session id.
    pub live: HashMap<String, (Tokens, String)>,
    pub latest: Report,
    repos: HashMap<String, String>,
}

impl State {
    /// Skill -> times loaded, over the records read (those changed in the last 30 days).
    pub(crate) fn skill_use(&self) -> std::collections::BTreeMap<String, u32> {
        let mut out = std::collections::BTreeMap::new();
        for (_, _, f) in self.cache.values() {
            for (k, n) in &f.skills {
                // A plugin's skill is named "plugin:skill"; the folder carries the last part.
                *out.entry(k.rsplit(':').next().unwrap_or(k).to_string()).or_default() += n;
            }
        }
        out
    }
}

/// The checkout a directory is inside, if any.
pub(crate) fn repo_root(cwd: &str) -> Option<PathBuf> {
    let mut dir = Path::new(cwd);
    loop {
        if dir.join(".git").is_dir() {
            return Some(dir.to_path_buf());
        }
        dir = dir.parent()?;
    }
}

/// The repository a directory belongs to: the name of the checkout, also for a worktree of it.
pub(crate) fn repo_of(cwd: &str) -> String {
    let mut dir = Path::new(cwd);
    loop {
        let git = dir.join(".git");
        if git.is_dir() {
            return dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        if let Ok(text) = std::fs::read_to_string(&git) {
            // A worktree: "gitdir: /path/repo/.git/worktrees/name".
            if let Some(main) = text
                .trim()
                .strip_prefix("gitdir:")
                .and_then(|p| p.trim().split("/.git/").next())
            {
                return Path::new(main)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
            }
        }
        match dir.parent() {
            Some(p) => dir = p,
            None => return String::new(),
        }
    }
}

fn block(session: &str) -> &str {
    session.split('#').next().unwrap_or(session)
}

fn window_name(minutes: u64) -> String {
    match minutes {
        300 => "5 hours".into(),
        10080 => "7 days".into(),
        m if m % 1440 == 0 => format!("{} days", m / 1440),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{m} minutes"),
    }
}

/// Codex's rate-limit object, as its session files and app server give it.
pub(crate) fn codex_quota(v: &serde_json::Value, ts_ms: u64) -> Quota {
    let mut windows = Vec::new();
    for key in ["primary", "secondary"] {
        let w = &v[key];
        let Some(used) = w["used_percent"].as_f64().or(w["usedPercent"].as_f64()) else {
            continue;
        };
        let minutes = w["window_minutes"]
            .as_u64()
            .or(w["windowDurationMins"].as_u64())
            .unwrap_or(0);
        let resets = w["resets_at"]
            .as_u64()
            .or(w["resetsAt"].as_u64())
            .unwrap_or(0);
        windows.push(QuotaWindow {
            name: window_name(minutes),
            used_pct: used as f32,
            resets_ms: resets * 1000,
        });
    }
    let reached = v
        .get("rate_limit_reached_type")
        .or(v.get("rateLimitReachedType"))
        .is_some_and(|r| !r.is_null());
    Quota {
        agent: "codex".into(),
        plan: v["plan_type"]
            .as_str()
            .or(v["planType"].as_str())
            .unwrap_or_default()
            .to_string(),
        windows,
        source: "reported".into(),
        login: "ok".into(),
        limited: reached,
        ts_ms,
        ..Default::default()
    }
}

/// The `rate_limits` object Claude Code gives its status line.
pub(crate) fn claude_quota(v: &serde_json::Value, ts_ms: u64) -> Option<Quota> {
    let mut windows = Vec::new();
    for (key, name) in [
        ("five_hour", "5 hours"),
        ("seven_day", "7 days"),
        ("spend_limit", "spend"),
    ] {
        let w = &v[key];
        if let Some(used) = w["used_percentage"].as_f64() {
            windows.push(QuotaWindow {
                name: name.into(),
                used_pct: used as f32,
                resets_ms: w["resets_at"].as_u64().unwrap_or(0) * 1000,
            });
        }
    }
    (!windows.is_empty()).then(|| Quota {
        agent: "claude-code".into(),
        plan: "subscription".into(),
        windows,
        source: "reported".into(),
        login: "ok".into(),
        ts_ms,
        ..Default::default()
    })
}

impl Daemon {
    fn cost(&self, model: &str, t: &Tokens) -> Option<f64> {
        usage::price(model, &self.cfg.prices).map(|p| usage::cost(t, p))
    }

    /// An agent's hook or status line told us something about its session. Returns what the
    /// hook should print for the agent, if anything.
    pub fn agent_report(&self, session: &str, agent: &str, input: &serde_json::Value) -> Result<Option<serde_json::Value>> {
        {
            let mut st = self.usage.lock().unwrap();
            if let Some(path) = input["transcript_path"].as_str().filter(|p| !p.is_empty()) {
                if !session.is_empty() && st.transcripts.get(block(session)).is_none_or(|p| p != Path::new(path)) {
                    st.transcripts.insert(block(session).to_string(), PathBuf::from(path));
                    let _ = self.store.meta_set("transcripts", &serde_json::to_string(&st.transcripts)?);
                }
            }
            if let (Some(id), Some(cost)) = (input["session_id"].as_str(), input["cost"]["total_cost_usd"].as_f64()) {
                st.agent_cost.insert(id.to_string(), cost);
            }
            if let Some(q) = claude_quota(&input["rate_limits"], wh_core::now_ms()) {
                st.reported.insert("claude-code".into(), q);
            }
        }
        match input["hook_event_name"].as_str().unwrap_or_default() {
            "PermissionRequest" => return self.approval_request(session, agent, input),
            "PostToolUse" => {
                self.approvals_settle(session)?;
                self.audit_tool(session, input)?;
            }
            "Stop" | "UserPromptSubmit" => self.approvals_settle(session)?,
            _ => {}
        }
        Ok(None)
    }

    /// Read what changed on disk and work out the totals.
    pub(crate) async fn usage_scan(self: &Arc<Self>) -> Result<Report> {
        let now = wh_core::now_ms();
        let since = now.saturating_sub(KEEP_MS);
        let (claude_dir, codex_dir) = (self.cfg.claude_dir.clone(), self.cfg.codex_dir.clone());
        let known: HashMap<PathBuf, (u64, u64)> = self
            .usage
            .lock()
            .unwrap()
            .cache
            .iter()
            .map(|(p, v)| (p.clone(), (v.0, v.1)))
            .collect();
        // Reading and parsing can take a while on a machine with a long history.
        let (present, fresh) = tokio::task::spawn_blocking(move || {
            let mut present = Vec::new();
            let mut fresh = Vec::new();
            for (dir, depth, codex) in [(claude_dir, 1, false), (codex_dir, 4, true)] {
                for (path, modified, size) in usage::recent_files(&dir, since, depth) {
                    present.push(path.clone());
                    if known.get(&path) != Some(&(modified, size)) {
                        let parsed = if codex {
                            usage::codex_file(&path)
                        } else {
                            usage::claude_file(&path)
                        };
                        if let Some(u) = parsed {
                            fresh.push((path, modified, size, Arc::new(u)));
                        }
                    }
                }
            }
            (present, fresh)
        })
        .await?;

        let sessions = self.sessions_now.lock().unwrap().clone();
        let board = self.board()?;
        let mut st = self.usage.lock().unwrap();
        if st.transcripts.is_empty() {
            st.transcripts = self
                .store
                .meta_get("transcripts")?
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
        }
        let first_run = st.cache.is_empty();
        for (path, modified, size, u) in fresh {
            st.cache.insert(path, (modified, size, u));
        }
        st.cache.retain(|p, _| present.contains(p));
        let files: Vec<(PathBuf, Arc<FileUsage>)> = st
            .cache
            .iter()
            .map(|(p, v)| (p.clone(), v.2.clone()))
            .collect();

        // Which record belongs to which live session: the one its agent named, else the newest one in its directory.
        let mut owner: HashMap<PathBuf, String> = HashMap::new();
        for s in &sessions {
            let named = st
                .transcripts
                .get(block(&s.id))
                .filter(|p| files.iter().any(|(f, _)| f == *p))
                .cloned();
            let found = named.or_else(|| {
                files
                    .iter()
                    .filter(|(_, u)| {
                        u.agent == s.agent
                            && !u.cwd.is_empty()
                            && u.cwd == s.cwd
                            && u.last_ms + 5_000 >= s.started_ms
                    })
                    .max_by_key(|(_, u)| u.last_ms)
                    .map(|(p, _)| p.clone())
            });
            if let Some(p) = found {
                owner.entry(p).or_insert_with(|| s.id.clone());
            }
        }

        let mut days: BTreeMap<(String, String, String, String), Tokens> = BTreeMap::new();
        let mut list = Vec::new();
        let mut live = HashMap::new();
        let mut recent: HashMap<String, (u64, u64)> = HashMap::new();
        let mut codex_limits: Option<(u64, serde_json::Value)> = None;
        let first_day = usage::local_day(since);
        for (path, u) in &files {
            if u.total.is_zero() {
                continue;
            }
            let repo = match st.repos.get(&u.cwd) {
                Some(r) => r.clone(),
                None => {
                    let r = repo_of(&u.cwd);
                    st.repos.insert(u.cwd.clone(), r.clone());
                    r
                }
            };
            for ((day, model), t) in &u.days {
                if *day >= first_day {
                    days.entry((day.clone(), repo.clone(), u.agent.clone(), model.clone()))
                        .or_default()
                        .add(t);
                }
            }
            let r = recent.entry(u.agent.clone()).or_default();
            for (ms, n) in &u.points {
                if now.saturating_sub(*ms) < 5 * HOUR_MS {
                    r.0 += n;
                }
                if now.saturating_sub(*ms) < 7 * 24 * HOUR_MS {
                    r.1 += n;
                }
            }
            if let Some(rl) = &u.rate_limits {
                if codex_limits.as_ref().is_none_or(|(ms, _)| *ms < u.last_ms) {
                    codex_limits = Some((u.last_ms, rl.clone()));
                }
            }
            let id = owner.get(path).cloned().unwrap_or_default();
            let task = if id.is_empty() {
                String::new()
            } else {
                board
                    .tasks
                    .values()
                    .find(|t| {
                        t.owner.as_ref().is_some_and(|o| {
                            o.kind == "session"
                                && o.machine == self.id
                                && wh_tasks::same_session(&id, &o.session)
                        })
                    })
                    .map(|t| t.id.clone())
                    .unwrap_or_default()
            };
            if !id.is_empty() {
                live.insert(id.clone(), (u.total, u.model.clone()));
            }
            // Per-model prices, summed: a session may have used more than one model.
            let mut cost = Some(0.0);
            for ((_, model), t) in &u.days {
                cost = match (cost, self.cost(model, t)) {
                    (Some(a), Some(b)) => Some(a + b),
                    _ => None,
                };
            }
            list.push(SessionUsage {
                id,
                agent_session: u.session.clone(),
                agent: u.agent.clone(),
                model: u.model.clone(),
                repo,
                task,
                tokens: u.total,
                cost_usd: cost,
                last_ms: u.last_ms,
                ..Default::default()
            });
        }
        list.sort_by_key(|s| std::cmp::Reverse(s.last_ms));

        // Totals of sessions we know by their terminal go in the log: when they change, at most
        // every ten minutes, and once more when the session has gone.
        if self.initialized() {
            if first_run && st.recorded.is_empty() {
                st.recorded = self
                    .store
                    .meta_get("usage-recorded")?
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
            }
            let mut wrote = false;
            for s in &list {
                let total = s.tokens.total();
                let (last_total, last_at) =
                    st.recorded.get(&s.agent_session).copied().unwrap_or((0, 0));
                let known = !s.id.is_empty();
                // A session we knew that is no longer live gets its final figure.
                let ended = !known && last_total > 0 && total != last_total;
                if total != last_total
                    && ((known
                        && now.saturating_sub(last_at)
                            >= RECORD_EVERY_MS.min(self.cfg.timing.usage.as_millis() as u64 * 10))
                        || ended)
                {
                    self.append(Author::daemon(), SESSION_USAGE, s)?;
                    st.recorded.insert(s.agent_session.clone(), (total, now));
                    wrote = true;
                }
            }
            if wrote {
                self.store
                    .meta_set("usage-recorded", &serde_json::to_string(&st.recorded)?)?;
            }
        }

        // Limits: what the provider reported, else an estimate from what we saw.
        if let Some((ms, rl)) = codex_limits {
            if st.reported.get("codex").is_none_or(|q| q.ts_ms < ms) {
                let login = st
                    .reported
                    .get("codex")
                    .map(|q| q.login.clone())
                    .unwrap_or_default();
                let mut q = codex_quota(&rl, ms);
                if login == "expired" {
                    q.login = login;
                }
                st.reported.insert("codex".into(), q);
            }
        }
        let mut quota = Vec::new();
        for agent in self.agents.keys() {
            let (r5, r7) = recent.get(agent).copied().unwrap_or_default();
            let mut q = match st.reported.get(agent) {
                Some(q) => {
                    let mut q = q.clone();
                    // A window that has reset since the report starts again from nothing we know.
                    q.windows.retain(|w| w.resets_ms == 0 || w.resets_ms > now);
                    if q.windows.is_empty() {
                        q.source = "estimate".into();
                        q.limited = false;
                    }
                    q
                }
                None => Quota {
                    agent: agent.clone(),
                    source: "estimate".into(),
                    ts_ms: now,
                    ..Default::default()
                },
            };
            q.recent_5h = r5;
            q.recent_7d = r7;
            quota.push(q);
        }
        quota.sort_by(|a, b| a.agent.cmp(&b.agent));

        let days = days
            .into_iter()
            .map(|((day, repo, agent, model), tokens)| UsageDay {
                cost_usd: self.cost(&model, &tokens),
                day,
                repo,
                agent,
                model,
                tokens,
                ..Default::default()
            })
            .collect();
        list.truncate(200);
        st.live = live;
        st.latest = Report {
            days,
            sessions: list,
            quota,
        };
        Ok(st.latest.clone())
    }

    /// This machine's limits for an agent, as last worked out.
    pub(crate) fn quota_of(&self, agent: &str) -> Option<Quota> {
        self.usage
            .lock()
            .unwrap()
            .latest
            .quota
            .iter()
            .find(|q| q.agent == agent)
            .cloned()
    }

    /// Every machine's limits, from what each last published.
    pub(crate) fn fleet_quota(&self) -> Result<Vec<Quota>> {
        Ok(self.usage_view()?.quota)
    }

    /// The spending limits the person last set.
    pub fn budget(&self) -> wh_core::api::Budget {
        self.store
            .events_by_kind("budget.set")
            .unwrap_or_default()
            .iter()
            .rev()
            .find(|e| e.author.kind == "human")
            .and_then(|e| e.payload_as().ok())
            .unwrap_or_default()
    }

    pub fn budget_set(&self, caller: &crate::tasks::Caller, b: &wh_core::api::Budget) -> Result<()> {
        self.human(caller, "change the spending limits", false)?;
        if !(b.day_usd >= 0.0 && b.month_usd >= 0.0 && b.day_usd.is_finite() && b.month_usd.is_finite()) {
            anyhow::bail!("a limit is a number of dollars, or 0 for none");
        }
        self.append(wh_core::Author::human(), "budget.set", b)?;
        Ok(())
    }

    pub fn usage_view(&self) -> Result<UsageView> {
        let now = wh_core::now_ms();
        let names: HashMap<String, String> = self
            .fleet_view()?
            .machines
            .into_iter()
            .map(|m| (m.id, m.name))
            .collect();
        let mut out = UsageView {
            now_ms: now,
            ..Default::default()
        };
        for (e, _) in self.store.state_all()? {
            if e.key != "usage" || !names.contains_key(&e.origin) {
                continue;
            }
            let Ok(r) = e.value_as::<Report>() else {
                continue;
            };
            let name = names[&e.origin].clone();
            out.days.extend(r.days.into_iter().map(|mut d| {
                (d.machine, d.machine_name) = (e.origin.clone(), name.clone());
                d
            }));
            out.sessions.extend(r.sessions.into_iter().map(|mut s| {
                (s.machine, s.machine_name) = (e.origin.clone(), name.clone());
                s
            }));
            out.quota.extend(r.quota.into_iter().map(|mut q| {
                (q.machine, q.machine_name) = (e.origin.clone(), name.clone());
                q
            }));
        }
        out.days.sort_by(|a, b| {
            b.day
                .cmp(&a.day)
                .then(a.machine_name.cmp(&b.machine_name))
                .then(b.tokens.total().cmp(&a.tokens.total()))
        });
        out.sessions.sort_by_key(|s| std::cmp::Reverse(s.last_ms));
        out.quota.sort_by(|a, b| {
            a.machine_name
                .cmp(&b.machine_name)
                .then(a.agent.cmp(&b.agent))
        });

        // Per task: the last figure recorded for each session that worked on it.
        let mut last: BTreeMap<(String, String), SessionUsage> = BTreeMap::new();
        for ev in self.store.events_by_kind(SESSION_USAGE)? {
            if let Ok(s) = ev.payload_as::<SessionUsage>() {
                last.insert((ev.origin.clone(), s.agent_session.clone()), s);
            }
        }
        let board = self.board()?;
        let mut tasks: BTreeMap<String, TaskUsage> = BTreeMap::new();
        for s in last.into_values().filter(|s| !s.task.is_empty()) {
            let t = tasks.entry(s.task.clone()).or_insert_with(|| TaskUsage {
                task: s.task.clone(),
                title: board
                    .tasks
                    .get(&s.task)
                    .map(|t| t.title.clone())
                    .unwrap_or_default(),
                cost_usd: Some(0.0),
                ..Default::default()
            });
            t.tokens.add(&s.tokens);
            t.sessions += 1;
            t.cost_usd = match (t.cost_usd, s.cost_usd) {
                (Some(a), Some(b)) => Some(a + b),
                _ => None,
            };
        }
        out.tasks = tasks.into_values().collect();
        out.tasks
            .sort_by_key(|t| std::cmp::Reverse(t.tokens.total()));
        out.budget = self.budget();
        out.today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let cost = |from: &str| out.days.iter().filter(|d| d.day.as_str() >= from && d.day <= out.today).filter_map(|d| d.cost_usd).sum::<f64>();
        out.spent_day_usd = cost(&out.today);
        out.spent_month_usd = cost(&format!("{}-01", &out.today[..7]));
        Ok(out)
    }
}

/// Ask Codex's own app server for the account's limits. Err("expired") when the login no longer works.
async fn codex_poll(bin: &str) -> std::result::Result<serde_json::Value, String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut child = tokio::process::Command::new(bin)
        .arg("app-server")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let mut lines = tokio::io::BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
    let talk = async {
        let init = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"clientInfo": {"name": "wheelhouse", "title": "Wheelhouse", "version": crate::VERSION}}});
        stdin
            .write_all(format!("{init}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if v["id"] == 1 {
                let more = "{\"jsonrpc\":\"2.0\",\"method\":\"initialized\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"account/rateLimits/read\"}\n";
                stdin
                    .write_all(more.as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
            } else if v["id"] == 2 {
                if let Some(msg) = v["error"]["message"].as_str() {
                    return Err(
                        if msg.contains("401") || msg.to_lowercase().contains("unauthorized") {
                            "expired".to_string()
                        } else {
                            msg.chars().take(200).collect()
                        },
                    );
                }
                let r = &v["result"];
                return Ok(if r["rateLimits"].is_object() {
                    r["rateLimits"].clone()
                } else {
                    r.clone()
                });
            }
        }
        Err("codex closed without answering".to_string())
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), talk)
        .await
        .map_err(|_| "codex did not answer in time".to_string())?
}

pub(crate) async fn scan(d: Arc<Daemon>) {
    let mut last_poll: Option<tokio::time::Instant> = None;
    loop {
        if d.cfg.codex_poll
            && last_poll.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(600))
        {
            if let Some(bin) = d.agents.get("codex") {
                last_poll = Some(tokio::time::Instant::now());
                match codex_poll(bin).await {
                    Ok(v) => {
                        d.usage
                            .lock()
                            .unwrap()
                            .reported
                            .insert("codex".into(), codex_quota(&v, wh_core::now_ms()));
                    }
                    Err(e) if e == "expired" => {
                        let mut st = d.usage.lock().unwrap();
                        let q = st.reported.entry("codex".into()).or_insert_with(|| Quota {
                            agent: "codex".into(),
                            source: "estimate".into(),
                            ts_ms: wh_core::now_ms(),
                            ..Default::default()
                        });
                        q.login = "expired".into();
                    }
                    Err(e) => tracing::debug!("asking codex for its limits: {e}"),
                }
            }
        }
        match d.usage_scan().await {
            Ok(report) if d.initialized() => {
                if let Err(e) = d.publish("usage", &report) {
                    tracing::warn!("usage: {e}");
                }
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("usage: {e}"),
        }
        tokio::time::sleep(d.cfg.timing.usage).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_providers_limit_objects() {
        let c = claude_quota(&serde_json::json!({"five_hour": {"used_percentage": 23.5, "resets_at": 1738425600u64}, "seven_day": {"used_percentage": 41.2, "resets_at": 1738857600u64}}), 5).unwrap();
        assert_eq!(c.windows.len(), 2);
        assert_eq!(c.used(), Some(41.2));
        assert_eq!(c.windows[0].resets_ms, 1738425600000);
        assert!(claude_quota(&serde_json::json!(null), 5).is_none());
        let x = codex_quota(
            &serde_json::json!({"primary": {"used_percent": 100.0, "window_minutes": 300, "resets_at": 1}, "secondary": {"used_percent": 3.0, "window_minutes": 10080, "resets_at": 2}, "plan_type": "plus", "rate_limit_reached_type": null}),
            5,
        );
        assert_eq!(
            (
                x.windows[0].name.as_str(),
                x.windows[1].name.as_str(),
                x.plan.as_str()
            ),
            ("5 hours", "7 days", "plus")
        );
        assert!(x.exhausted() && !x.limited);
    }
}
