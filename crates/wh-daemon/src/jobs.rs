//! Standing work: the idle queue and each machine's schedule.
//!
//! Both are jobs: a repository, instructions, an agent and a token budget.
//! An idle job runs on any allowed machine that has nothing to do, no more
//! often than its interval. A scheduled job runs on its own machine at set
//! times. Jobs and their runs are log entries, so every machine can show
//! every other machine's schedule.
//!
//! A machine takes a run by writing a claim, then looks whether an earlier
//! claim from another machine exists, exactly as tasks are claimed.

use crate::tasks::Caller;
use crate::Daemon;
use anyhow::{anyhow, bail, Context, Result};
use chrono::{Datelike, Duration as Span, Local, NaiveTime, TimeZone, Weekday};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;
use wh_core::api::{Job, JobRun};
use wh_core::Author;

const ADDED: &str = "job.added";
const REMOVED: &str = "job.removed";
const EDITED: &str = "job.edited";
const REQUESTED: &str = "job.run.requested";
const CLAIMED: &str = "job.run.claimed";
const STARTED: &str = "job.run.started";
const FINISHED: &str = "job.run.finished";

/// A run that has not ended after this long is taken to be abandoned.
const MAX_RUN_MS: u64 = 3 * 3_600_000;
/// A scheduled time this far in the past is no longer run late; it is missed.
const LATE_MS: u64 = 3_600_000;
/// A scheduled time counts as missed once it is this overdue.
const MISSED_AFTER_MS: u64 = 5 * 60_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NewJob {
    /// "idle" or "schedule".
    pub kind: String,
    #[serde(default)]
    pub name: String,
    pub repo: String,
    pub instructions: String,
    #[serde(default)]
    pub agent: String,
    /// Machine names or ids.
    #[serde(default)]
    pub machines: Vec<String>,
    #[serde(default)]
    pub budget_tokens: u64,
    #[serde(default)]
    pub min_interval_s: u64,
    #[serde(default)]
    pub when: String,
}

#[derive(Serialize, Deserialize)]
struct Added {
    id: String,
    #[serde(flatten)]
    job: NewJob,
}

#[derive(Serialize, Deserialize, Default)]
struct Claim {
    job: String,
    run: String,
    #[serde(default)]
    slot: u64,
    /// The "Run now" request this answers, if any.
    #[serde(default)]
    request: String,
}

#[derive(Serialize, Deserialize, Default)]
struct RunEvent {
    run: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    worktree: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    result: String,
    #[serde(default)]
    tokens: u64,
}

#[derive(Clone, Debug)]
struct Request {
    id: String,
    job: String,
    machine: String,
}

#[derive(Default)]
pub struct Jobs {
    pub jobs: BTreeMap<String, Job>,
    pub runs: Vec<JobRun>,
    requests: Vec<Request>,
    answered: Vec<String>,
}

impl Jobs {
    fn open(&self, job: &str, at_ms: u64) -> Option<&JobRun> {
        self.runs.iter().find(|r| r.job == job && r.ended_ms == 0 && at_ms.saturating_sub(r.started_ms) < MAX_RUN_MS)
    }

    fn last(&self, job: &str) -> Option<&JobRun> {
        self.runs.iter().rev().find(|r| r.job == job)
    }
}

// ---- when ----

enum When {
    Every(u64),
    At(Vec<Weekday>, NaiveTime),
}

fn parse_when(spec: &str) -> Result<When> {
    let s = spec.trim().to_lowercase();
    let bad = || anyhow!("cannot read the schedule \"{spec}\". Use \"every 6h\", \"every 30m\", \"daily 07:30\", \"weekdays 07:30\" or \"mon,thu 07:30\".");
    let (head, tail) = s.split_once(' ').ok_or_else(bad)?;
    if head == "every" {
        let (n, unit) = tail.trim().split_at(tail.trim().len().saturating_sub(1));
        let n: u64 = n.trim().parse().map_err(|_| bad())?;
        let ms = match unit {
            "s" => n * 1000,
            "m" => n * 60_000,
            "h" => n * 3_600_000,
            "d" => n * 86_400_000,
            _ => return Err(bad()),
        };
        if ms == 0 {
            return Err(bad());
        }
        return Ok(When::Every(ms));
    }
    let time = NaiveTime::parse_from_str(tail.trim(), "%H:%M").map_err(|_| bad())?;
    let all = [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat, Weekday::Sun];
    let days = match head {
        "daily" => all.to_vec(),
        "weekdays" => all[..5].to_vec(),
        list => list.split(',').map(|d| d.parse::<Weekday>().map_err(|_| bad())).collect::<Result<Vec<_>>>()?,
    };
    Ok(When::At(days, time))
}

/// The latest due time at or before `now`, and the first one after it.
/// Times of day are in this machine's time zone.
fn slots(spec: &str, created_ms: u64, now_ms: u64) -> Result<(Option<u64>, u64)> {
    match parse_when(spec)? {
        When::Every(ms) => {
            let n = now_ms.saturating_sub(created_ms) / ms;
            Ok(((n > 0).then(|| created_ms + n * ms), created_ms + (n + 1) * ms))
        }
        When::At(days, time) => {
            let now = Local.timestamp_millis_opt(now_ms as i64).single().ok_or_else(|| anyhow!("bad time"))?;
            let at = |offset: i64| {
                let date = now.date_naive() + Span::days(offset);
                days.contains(&date.weekday()).then(|| Local.from_local_datetime(&date.and_time(time)).earliest()).flatten().map(|t| t.timestamp_millis() as u64)
            };
            let last = (-7..=0).rev().filter_map(at).find(|t| *t <= now_ms && *t > created_ms);
            let next = (0..=8).filter_map(at).find(|t| *t > now_ms).ok_or_else(|| anyhow!("the schedule never comes due"))?;
            Ok((last, next))
        }
    }
}

fn new_id(prefix: &str) -> String {
    const ALPHABET: &[u8] = b"23456789abcdefghjkmnpqrstuvwxyz";
    let bytes = wh_core::random_bytes::<6>();
    format!("{prefix}-{}", bytes.iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect::<String>())
}

impl Daemon {
    /// Jobs and runs as the log records them.
    pub(crate) fn jobs_fold(&self) -> Result<Jobs> {
        let mut out = Jobs::default();
        let mut events = self.store.events_by_kind("job.")?;
        events.sort_by(|a, b| a.id.cmp(&b.id));
        for ev in events {
            let ts = wh_core::clock::id_ms(&ev.id).unwrap_or(0);
            match ev.kind.as_str() {
                ADDED | EDITED => {
                    let Ok(a) = ev.payload_as::<Added>() else { continue };
                    let j = a.job;
                    // A change to a job that is gone changes nothing; one that stands keeps its age.
                    let ts = match (ev.kind.as_str(), out.jobs.get(&a.id)) {
                        (EDITED, None) => continue,
                        (EDITED, Some(old)) => old.created_ms,
                        _ => ts,
                    };
                    out.jobs.insert(a.id.clone(), Job { id: a.id, kind: j.kind, name: j.name, repo: j.repo, instructions: j.instructions, agent: j.agent, machines: j.machines, budget_tokens: j.budget_tokens, min_interval_s: j.min_interval_s, when: j.when, created_ms: ts, ..Default::default() });
                }
                REMOVED => {
                    if let Some(id) = ev.payload_as::<serde_json::Value>().ok().and_then(|v| v["job"].as_str().map(|s| s.to_string())) {
                        out.jobs.remove(&id);
                    }
                }
                REQUESTED => {
                    let Ok(v) = ev.payload_as::<serde_json::Value>() else { continue };
                    out.requests.push(Request { id: ev.id.clone(), job: v["job"].as_str().unwrap_or_default().into(), machine: v["machine"].as_str().unwrap_or_default().into() });
                }
                CLAIMED => {
                    let Ok(c) = ev.payload_as::<Claim>() else { continue };
                    // The first claim stands; one made while it is open, or for the same due time or request, does not.
                    let taken = out.open(&c.job, ts).is_some()
                        || (c.slot > 0 && out.runs.iter().any(|r| r.job == c.job && r.slot_ms == c.slot))
                        || (!c.request.is_empty() && out.answered.contains(&c.request));
                    if !out.jobs.contains_key(&c.job) || taken {
                        continue;
                    }
                    if !c.request.is_empty() {
                        out.answered.push(c.request);
                    }
                    out.runs.push(JobRun { id: c.run, job: c.job, machine: ev.origin.clone(), started_ms: ts, state: "starting".into(), slot_ms: c.slot, ..Default::default() });
                }
                STARTED | FINISHED => {
                    let Ok(e) = ev.payload_as::<RunEvent>() else { continue };
                    let Some(r) = out.runs.iter_mut().find(|r| r.id == e.run && r.machine == ev.origin && r.ended_ms == 0) else { continue };
                    if ev.kind == STARTED {
                        r.state = "running".into();
                        r.session = e.session;
                        r.worktree = e.worktree;
                    } else {
                        r.state = e.state;
                        r.reason = e.reason;
                        r.result = e.result;
                        r.tokens = e.tokens;
                        r.ended_ms = ts;
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// Jobs for the interfaces: names filled in, recent runs, what is due and what was missed.
    pub fn jobs(&self) -> Result<Vec<Job>> {
        let fold = self.jobs_fold()?;
        let names: HashMap<String, String> = self.fleet_view()?.machines.into_iter().map(|m| (m.id, m.name)).collect();
        let name = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.chars().take(8).collect());
        let now = wh_core::now_ms();
        let mut out = Vec::new();
        for mut j in fold.jobs.values().cloned() {
            j.machine_names = j.machines.iter().map(|m| name(m)).collect();
            j.runs = fold.runs.iter().rev().filter(|r| r.job == j.id).take(5).cloned().collect();
            for r in &mut j.runs {
                r.machine_name = name(&r.machine);
                if r.ended_ms == 0 && now.saturating_sub(r.started_ms) >= MAX_RUN_MS {
                    r.state = "failed".into();
                    r.reason = "its machine never reported the end of this run".into();
                }
            }
            if j.kind == "schedule" {
                if let Ok((last, next)) = slots(&j.when, j.created_ms, now) {
                    j.next_ms = next;
                    // A job that repeats quickly is missed sooner than one that runs daily.
                    let grace = MISSED_AFTER_MS.min((next - last.unwrap_or(j.created_ms)) / 2);
                    j.missed = last.is_some_and(|slot| now.saturating_sub(slot) > grace && !fold.runs.iter().any(|r| r.job == j.id && r.started_ms >= slot));
                }
            } else {
                j.next_ms = fold.last(&j.id).map(|r| r.started_ms + j.min_interval_s * 1000).unwrap_or(0);
            }
            out.push(j);
        }
        out.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.created_ms.cmp(&b.created_ms)));
        Ok(out)
    }

    fn job(&self, id: &str) -> Result<Job> {
        let want = id.trim().to_lowercase();
        let all = self.jobs()?;
        let hits: Vec<_> = all.iter().filter(|j| j.id.to_lowercase() == want || j.id.to_lowercase().starts_with(&want) || j.name.to_lowercase() == want).collect();
        match hits.len() {
            1 => Ok(hits[0].clone()),
            0 => bail!("no job {id}"),
            _ => bail!("{id} matches several jobs"),
        }
    }

    fn human_only(&self, caller: &Caller, what: &str) -> Result<()> {
        self.human(caller, what, false)
    }

    pub fn job_add(&self, caller: &Caller, mut new: NewJob) -> Result<Job> {
        self.human_only(caller, "add standing work")?;
        if !self.initialized() {
            bail!("this machine is not in a fleet yet");
        }
        if new.instructions.trim().is_empty() || new.repo.trim().is_empty() {
            bail!("a job needs a repository and instructions");
        }
        self.job_settle(&mut new)?;
        let id = new_id("J");
        self.append(caller.author(), ADDED, &Added { id: id.clone(), job: new })?;
        self.job(&id)
    }

    /// Check a job as a person wrote it and fill in what they left out.
    fn job_settle(&self, new: &mut NewJob) -> Result<()> {
        new.machines = new.machines.iter().map(|m| self.machine_id(m)).collect::<Result<_>>()?;
        new.machines.dedup();
        match new.kind.as_str() {
            "idle" => {
                if new.min_interval_s == 0 {
                    new.min_interval_s = 86_400;
                }
                new.when.clear();
            }
            "schedule" => {
                if matches!(parse_when(&new.when)?, When::Every(ms) if ms < 60_000) && self.cfg.timing.job_check >= Duration::from_secs(1) {
                    bail!("a schedule cannot repeat more often than once a minute");
                }
                if new.machines.len() != 1 {
                    bail!("a scheduled job belongs to exactly one machine");
                }
            }
            other => bail!("unknown kind of job: {other}"),
        }
        if new.agent.is_empty() {
            new.agent = "claude-code".into();
        }
        if new.budget_tokens == 0 {
            new.budget_tokens = 200_000;
        }
        if new.name.trim().is_empty() {
            new.name = new.instructions.trim().chars().take(48).collect();
        }
        Ok(())
    }

    /// Change a job's words, budget, timing or machine. Its runs so far stay with it.
    pub fn job_edit(&self, caller: &Caller, id: &str, mut new: NewJob) -> Result<Job> {
        self.human_only(caller, "change standing work")?;
        let old = self.job(id)?;
        if new.kind.is_empty() {
            new.kind = old.kind.clone();
        }
        if new.kind != old.kind {
            bail!("a job stays an idle job or a scheduled one; remove it and add the other kind");
        }
        if new.instructions.trim().is_empty() || new.repo.trim().is_empty() {
            bail!("a job needs a repository and instructions");
        }
        self.job_settle(&mut new)?;
        self.append(caller.author(), EDITED, &Added { id: old.id.clone(), job: new })?;
        self.job(id)
    }

    pub fn job_remove(&self, caller: &Caller, id: &str) -> Result<()> {
        self.human_only(caller, "remove standing work")?;
        let j = self.job(id)?;
        self.append(caller.author(), REMOVED, &serde_json::json!({"job": j.id}))?;
        Ok(())
    }

    /// "Run now": ask a machine to run a job without waiting for it to be idle or due.
    pub fn job_run(&self, caller: &Caller, id: &str, machine: Option<&str>) -> Result<Job> {
        self.human_only(caller, "start a job by hand")?;
        let j = self.job(id)?;
        let machine = match machine {
            Some(m) => self.machine_id(m)?,
            None if j.kind == "schedule" => j.machines[0].clone(),
            // Any allowed machine may take it; the first to claim does.
            None => String::new(),
        };
        if let Some(r) = j.runs.first().filter(|r| r.ended_ms == 0 && r.state != "failed") {
            bail!("{} is already running on {}", j.id, r.machine_name);
        }
        self.append(caller.author(), REQUESTED, &serde_json::json!({"job": j.id, "machine": machine}))?;
        self.job_wake.notify_waiters();
        self.job(&j.id)
    }

    /// The session running a job says what it found.
    pub fn job_report(&self, session: &str, result: &str) -> Result<()> {
        if result.trim().is_empty() {
            bail!("the report is empty");
        }
        self.job_reports.lock().unwrap().insert(session.split('#').next().unwrap_or(session).to_string(), result.trim().to_string());
        self.job_wake.notify_waiters();
        Ok(())
    }

    fn can_run(&self, j: &Job) -> bool {
        (j.machines.is_empty() || j.machines.contains(&self.id)) && self.agents.contains_key(&j.agent) && self.sessions.name() != "none"
    }

    /// Claim a run and, if the claim stands once the other machines have been heard, start it.
    async fn try_run(&self, j: &Job, slot: u64, request: &str) -> Result<bool> {
        let run = new_id("R");
        self.append(Author::daemon(), CLAIMED, &Claim { job: j.id.clone(), run: run.clone(), slot, request: request.to_string() })?;
        self.sync_now(Duration::from_millis(1500)).await;
        if !self.jobs_fold()?.runs.iter().any(|r| r.id == run && r.machine == self.id) {
            return Ok(false);
        }
        if let Err(e) = self.start_run(j, &run).await {
            tracing::warn!(job = %j.id, "could not start: {e:#}");
            self.finish_run(j, &run, "failed", &format!("could not start: {e:#}"), "", 0)?;
        }
        Ok(true)
    }

    async fn start_run(&self, j: &Job, run: &str) -> Result<()> {
        let program = self.agents.get(&j.agent).ok_or_else(|| anyhow!("{} is not installed here", j.agent))?.clone();
        let repo = self.find_repo(&j.repo, "").await.ok_or_else(|| anyhow!("no repository named {} in {}", j.repo, self.cfg.repos_dir.display()))?;
        // Its own worktree, so the job never touches work in progress.
        let worktree = self.cfg.repos_dir.join(".worktrees").join(format!("{}-{}", j.repo, run.to_lowercase()));
        let wt = worktree.to_string_lossy().into_owned();
        crate::handoff::git(&repo, &["worktree", "add", "-q", "-b", &format!("wheelhouse/{}", run.to_lowercase()), &wt, "HEAD"], &[]).await.context("making a worktree for the job")?;
        let prompt = format!(
            "[Wheelhouse job {} \"{}\", started because {}] {}\n\nYou are working unattended in a fresh worktree of {}. Token budget: {}. When you are finished, report the result in a few sentences with the job_report tool (or run: wheelhouse job report \"...\"), then stop. Create tasks with task_create for anything that needs follow-up. Do not push, open pull requests or change anything outside this directory unless the instructions above say so.",
            j.id,
            j.name,
            if j.kind == "schedule" { "it is on this machine's schedule" } else { "this machine is idle" },
            j.instructions.trim(),
            j.repo,
            j.budget_tokens
        );
        let mut argv = vec![program];
        argv.extend(self.cfg.agent_args.get(&j.agent).cloned().unwrap_or_default());
        argv.push(prompt);
        let started = self.sessions.start(&worktree, &argv, &format!("{} job", j.name)).await;
        let block = match started {
            Ok(b) => b,
            Err(e) => {
                let _ = crate::handoff::git(&repo, &["worktree", "remove", "--force", &wt], &[]).await;
                return Err(e.context("starting the agent"));
            }
        };
        self.append(Author::daemon(), STARTED, &RunEvent { run: run.to_string(), session: block, worktree: wt, ..Default::default() })?;
        Ok(())
    }

    fn finish_run(&self, j: &Job, run: &str, state: &str, reason: &str, result: &str, tokens: u64) -> Result<()> {
        let result: String = result.trim().chars().take(4000).collect();
        self.append(Author::daemon(), FINISHED, &RunEvent { run: run.to_string(), state: state.into(), reason: reason.into(), result: result.clone(), tokens, ..Default::default() })?;
        // Tell the fleet room, so the human sees results where they read everything else.
        let outcome = match state {
            "done" => "finished".to_string(),
            "stopped" => format!("was stopped ({reason})"),
            _ => format!("failed ({reason})"),
        };
        let said = if result.is_empty() { "It reported nothing.".to_string() } else { format!("It reported: {result}") };
        let text = format!("Job {} \"{}\" on {} {outcome} after {tokens} tokens. {said}", j.id, j.name, self.name);
        if let Err(e) = self.chat_post(&Caller::human().as_daemon(), crate::chat::Post { room: Some("fleet".into()), to: vec!["human".into()], body: text }) {
            tracing::warn!("announcing the result: {e}");
        }
        Ok(())
    }
}

/// What the runner remembers about a run between rounds.
#[derive(Default)]
struct Watch {
    seen_working: bool,
    missing: u32,
    warned_at: Option<tokio::time::Instant>,
}

/// Start jobs that are due, and watch the ones running here.
pub(crate) async fn runner(d: Arc<Daemon>) {
    let mut watch: HashMap<String, Watch> = HashMap::new();
    let mut busy_at = tokio::time::Instant::now();
    loop {
        let _ = tokio::time::timeout(d.cfg.timing.job_check, d.job_wake.notified()).await;
        if !d.initialized() {
            continue;
        }
        if let Err(e) = round(&d, &mut watch, &mut busy_at).await {
            tracing::warn!("jobs: {e:#}");
        }
    }
}

async fn round(d: &Arc<Daemon>, watch: &mut HashMap<String, Watch>, busy_at: &mut tokio::time::Instant) -> Result<()> {
    let fold = d.jobs_fold()?;
    let now = wh_core::now_ms();
    let sessions = d.sessions_now.lock().unwrap().clone();

    // Runs in progress on this machine.
    let mine: Vec<&JobRun> = fold.runs.iter().filter(|r| r.machine == d.id && r.ended_ms == 0 && now.saturating_sub(r.started_ms) < MAX_RUN_MS).collect();
    for r in &mine {
        let Some(j) = fold.jobs.get(&r.job) else {
            // The job was removed while it ran: stop the run and close its record.
            if let Some(s) = sessions.iter().find(|s| wh_tasks::same_session(&s.id, &r.session)) {
                let _ = d.sessions.stop(&s.id).await;
            }
            d.append(Author::daemon(), FINISHED, &RunEvent { run: r.id.clone(), state: "stopped".into(), reason: "the job was removed".into(), ..Default::default() })?;
            tidy(d, &r.worktree).await;
            continue;
        };
        if r.state != "running" {
            // Claimed but never started: the daemon stopped in between.
            if now.saturating_sub(r.started_ms) > 120_000 {
                d.finish_run(j, &r.id, "failed", "the daemon restarted before the job began", "", 0)?;
            }
            continue;
        }
        let w = watch.entry(r.id.clone()).or_default();
        let session = sessions.iter().find(|s| wh_tasks::same_session(&s.id, &r.session));
        let usage = match session {
            Some(s) => d.sessions.usage(s, r.started_ms.saturating_sub(5_000)).await.unwrap_or_default(),
            None => Default::default(),
        };
        let report = d.job_reports.lock().unwrap().remove(r.session.split('#').next().unwrap_or(&r.session));
        let end = |state: &str, reason: &str, result: &str| d.finish_run(j, &r.id, state, reason, result, usage.tokens);
        let Some(s) = session else {
            w.missing += 1;
            if let Some(report) = report {
                end("done", "", &report)?;
                watch.remove(&r.id);
                tidy(d, &r.worktree).await;
            } else if w.missing >= 3 && now.saturating_sub(r.started_ms) > 20_000 {
                end("failed", "its session ended without a report", "")?;
                watch.remove(&r.id);
                tidy(d, &r.worktree).await;
            }
            continue;
        };
        w.missing = 0;
        w.seen_working |= s.state == "working";
        let finished = if let Some(report) = report {
            Some(("done", String::new(), report))
        } else if w.warned_at.is_some_and(|t| t.elapsed() > d.cfg.timing.job_grace || (matches!(s.state.as_str(), "done" | "idle") && t.elapsed() > d.cfg.timing.job_check)) {
            // Told to wrap up, and either it has, or its time to do so ran out.
            Some(("stopped", "token budget reached".to_string(), usage.last_text.clone()))
        } else if s.state == "failed" {
            Some(("failed", "the agent reported an error".to_string(), usage.last_text.clone()))
        } else if w.warned_at.is_none() && (s.state == "done" || (s.state == "idle" && (w.seen_working || now.saturating_sub(r.started_ms) > 6 * d.cfg.timing.job_check.as_millis() as u64))) {
            // A quick job can finish between two looks, so "done" is believed even if it was never
            // seen working; "idle" might only mean the agent is still starting, so that waits a while.
            // It stopped without calling the report tool: its last words are the report.
            Some(("done", String::new(), usage.last_text.clone()))
        } else if now.saturating_sub(r.started_ms) > MAX_RUN_MS - 600_000 {
            Some(("stopped", "time limit reached".to_string(), usage.last_text.clone()))
        } else {
            None
        };
        if let Some((state, reason, result)) = finished {
            end(state, &reason, &result)?;
            watch.remove(&r.id);
            if let Err(e) = d.sessions.stop(&s.id).await {
                tracing::warn!("closing the job's session: {e}");
            }
            tidy(d, &r.worktree).await;
        } else if usage.tokens >= j.budget_tokens && w.warned_at.is_none() {
            tracing::info!(job = %j.id, tokens = usage.tokens, "token budget reached");
            w.warned_at = Some(tokio::time::Instant::now());
            let _ = d.sessions.send(&s.id, "[Wheelhouse] This job has reached its token budget. Stop now, and report what you have so far in one short message with job_report (or: wheelhouse job report \"...\").").await;
        }
    }
    if !mine.is_empty() {
        *busy_at = tokio::time::Instant::now();
        return Ok(());
    }

    // Asked for by hand.
    for req in fold.requests.iter().filter(|q| !fold.answered.contains(&q.id) && (q.machine == d.id || q.machine.is_empty())) {
        let Some(j) = fold.jobs.get(&req.job) else { continue };
        if now.saturating_sub(wh_core::clock::id_ms(&req.id).unwrap_or(0)) < 6 * 3_600_000 && (req.machine == d.id || d.can_run(j)) && d.try_run(j, 0, &req.id).await? {
            return Ok(());
        }
    }
    // Due on this machine's schedule.
    for j in fold.jobs.values().filter(|j| j.kind == "schedule" && j.machines.first() == Some(&d.id)) {
        let Ok((Some(slot), _)) = slots(&j.when, j.created_ms, now) else { continue };
        let ran = fold.runs.iter().any(|r| r.job == j.id && r.started_ms >= slot);
        if !ran && now.saturating_sub(slot) < LATE_MS && fold.open(&j.id, now).is_none() && d.try_run(j, slot, "").await? {
            return Ok(());
        }
    }
    // Spare capacity: nothing working and the processor quiet for long enough.
    let cpu = d.store.state_all()?.into_iter().find(|(e, _)| e.origin == d.id && e.key == "metrics").and_then(|(e, _)| e.value_as::<wh_core::api::Metrics>().ok()).map(|m| m.cpu_pct).unwrap_or(0.0);
    if sessions.iter().any(|s| s.state == "working") || cpu >= d.cfg.idle_cpu {
        *busy_at = tokio::time::Instant::now();
    }
    if busy_at.elapsed() < d.cfg.timing.idle_for {
        return Ok(());
    }
    let fleet_quota = d.fleet_quota().unwrap_or_default();
    for j in fold.jobs.values().filter(|j| j.kind == "idle" && d.can_run(j)) {
        // Quota feeds routing: never start on an account at its limit, and when this one is
        // nearly used up while another machine that may run the job has room, give that one first go.
        if let Some(mine) = d.quota_of(&j.agent) {
            if mine.exhausted() || mine.login == "expired" {
                continue;
            }
            let roomier = fleet_quota.iter().any(|q| q.machine != d.id && q.agent == j.agent && (j.machines.is_empty() || j.machines.contains(&q.machine)) && !q.exhausted() && q.used().is_some_and(|u| u < 80.0));
            if mine.used().is_some_and(|u| u >= 80.0) && roomier && busy_at.elapsed() < d.cfg.timing.idle_for * 3 {
                continue;
            }
        }
        let rested = fold.last(&j.id).is_none_or(|r| now.saturating_sub(r.started_ms) >= j.min_interval_s * 1000);
        if rested && fold.open(&j.id, now).is_none() && d.find_repo(&j.repo, "").await.is_some() && d.try_run(j, 0, "").await? {
            *busy_at = tokio::time::Instant::now();
            return Ok(());
        }
    }
    Ok(())
}

/// Remove a job's worktree if the job left nothing in it.
async fn tidy(d: &Daemon, worktree: &str) {
    let wt = std::path::Path::new(worktree);
    let git = |args: &'static [&'static str]| crate::handoff::git(wt, args, &[]);
    let (Ok(status), Ok(ahead), Ok(branch)) = (git(&["status", "--porcelain"]).await, git(&["log", "--oneline", "HEAD", "--not", "--exclude=wheelhouse/*", "--branches", "--remotes"]).await, git(&["symbolic-ref", "--short", "HEAD"]).await) else { return };
    if !status.is_empty() || !ahead.is_empty() {
        return;
    }
    let Ok(common) = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).await else { return };
    let repo = std::path::Path::new(&common).parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let _ = crate::handoff::git(&repo, &["worktree", "remove", "--force", worktree], &[]).await;
    let _ = crate::handoff::git(&repo, &["branch", "-D", &branch], &[]).await;
    let _ = d;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_parse_and_come_due() {
        let h = 3_600_000;
        assert_eq!(slots("every 6h", 1000, 1000 + 13 * h).unwrap(), (Some(1000 + 12 * h), 1000 + 18 * h));
        assert_eq!(slots("every 6h", 1000, 1000 + h).unwrap(), (None, 1000 + 6 * h));
        assert!(parse_when("every 0m").is_err());
        assert!(parse_when("sometimes").is_err());
        assert!(parse_when("mon,thu 07:30").is_ok());
        // Daily: the last due time is within the past day, the next within the coming day.
        let now = 1_800_000_000_000u64;
        let (last, next) = slots("daily 07:30", 0, now).unwrap();
        let last = last.unwrap();
        assert!(last <= now && now - last < 24 * h + h && next > now && next - last >= 23 * h && next - last <= 25 * h);
        // A job created after today's time has not missed it.
        assert_eq!(slots("daily 07:30", last + 1, now).unwrap().0, None);
        // Weekdays skip the weekend.
        let (_, n1) = slots("weekdays 07:30", 0, now).unwrap();
        let day = Local.timestamp_millis_opt(n1 as i64).unwrap().weekday();
        assert!(!matches!(day, Weekday::Sat | Weekday::Sun));
    }
}
