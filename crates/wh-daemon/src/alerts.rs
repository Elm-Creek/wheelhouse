//! Alerts. Each daemon watches its own machine; the first machine that is up
//! also watches the fleet (who has gone quiet, which jobs were missed). An
//! alert is an event, so every machine shows the same list; it is cleared
//! when its cause goes away and can be acknowledged by the human.
//! New alerts are shown on each machine's screen, and the machine that
//! raised one also sends it to the phone channel if one is configured.

use crate::tasks::Caller;
use crate::Daemon;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use wh_core::api::Alert;
use wh_core::Author;

pub const RAISED: &str = "alert.raised";
pub const CLEARED: &str = "alert.cleared";
pub const ACKED: &str = "alert.acked";
const DAY_MS: u64 = 24 * 3600 * 1000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Raise {
    #[serde(default)]
    pub key: String,
    pub kind: String,
    #[serde(default)]
    pub title: String,
    /// Older alerts carried their words here.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub task: String,
}

#[derive(Serialize, Deserialize)]
struct Key {
    key: String,
}

fn short(session: &str) -> String {
    crate::chat::handle(session)
}

impl Daemon {
    /// Every alert, oldest first. One is open from the event that raised it until one clears it.
    pub(crate) fn alerts_all(&self) -> Result<Vec<Alert>> {
        let names: HashMap<String, String> = self.members().map(|m| m.all.iter().map(|(id, m)| (id.clone(), m.name.clone())).collect()).unwrap_or_default();
        let mut out: Vec<Alert> = Vec::new();
        let mut open: HashMap<String, usize> = HashMap::new();
        for ev in self.store.events_by_kind("alert.")? {
            let ts = wh_core::clock::id_ms(&ev.id).unwrap_or(0);
            match ev.kind.as_str() {
                RAISED => {
                    let Ok(r) = ev.payload_as::<Raise>() else { continue };
                    let key = if r.key.is_empty() { format!("event:{}", ev.id) } else { r.key.clone() };
                    if open.contains_key(&key) {
                        continue;
                    }
                    open.insert(key.clone(), out.len());
                    let machine = if r.machine.is_empty() { ev.origin.clone() } else { r.machine };
                    out.push(Alert {
                        key,
                        kind: r.kind,
                        title: if r.title.is_empty() { r.text } else { r.title },
                        detail: r.detail,
                        machine_name: names.get(&machine).cloned().unwrap_or_default(),
                        machine,
                        session: r.session,
                        task: r.task,
                        raised_ms: ts,
                        raised_by: ev.origin.clone(),
                        id: ev.id.clone(),
                        ..Default::default()
                    });
                }
                CLEARED | ACKED => {
                    let Ok(k) = ev.payload_as::<Key>() else { continue };
                    let Some(i) = open.get(&k.key).copied() else { continue };
                    if ev.kind == CLEARED {
                        out[i].cleared_ms = ts;
                        open.remove(&k.key);
                    } else if ev.author.kind == "human" {
                        out[i].acked_ms = ts;
                        // Nothing else ever clears a one-off report, so acknowledging closes it.
                        if k.key.starts_with("event:") || k.key.starts_with("once:") {
                            out[i].cleared_ms = ts;
                            open.remove(&k.key);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// Open alerts, and those that ended in the last day, newest first.
    pub fn alerts(&self, all: bool) -> Result<Vec<Alert>> {
        let now = wh_core::now_ms();
        let mut list: Vec<Alert> = self.alerts_all()?.into_iter().filter(|a| a.open() || (all && now.saturating_sub(a.cleared_ms) < DAY_MS)).collect();
        list.sort_by_key(|a| (!a.open(), std::cmp::Reverse(a.raised_ms)));
        Ok(list)
    }

    pub fn alert_ack(&self, caller: &Caller, key: &str) -> Result<u32> {
        self.human(caller, "acknowledge an alert", false)?;
        let mut n = 0;
        for a in self.alerts(false)?.into_iter().filter(|a| a.acked_ms == 0 && (key == "all" || a.key == key)) {
            self.append(caller.author(), ACKED, &Key { key: a.key })?;
            n += 1;
        }
        if n == 0 && key != "all" {
            bail!("no open alert {key}");
        }
        Ok(n)
    }

    pub(crate) fn alert_raise(&self, r: &Raise) -> Result<()> {
        self.append(Author::daemon(), RAISED, r)?;
        Ok(())
    }

    /// What should be alerting right now, of the things this daemon is answerable for,
    /// and which kinds of key those are.
    fn alerts_wanted(&self, since: &mut HashMap<String, u64>) -> Result<(BTreeMap<String, Raise>, Vec<String>)> {
        let now = wh_core::now_ms();
        let view = self.fleet_view()?;
        let me = &self.id;
        let mut want: BTreeMap<String, Raise> = BTreeMap::new();
        let mut mine: Vec<String> = Vec::new();
        let mut add = |r: Raise| {
            want.insert(r.key.clone(), r);
        };

        // This machine.
        for p in ["session-failed", "waiting", "quota", "login", "disk", "memory"] {
            mine.push(format!("{p}:{me}"));
        }
        let sessions = self.sessions_now.lock().unwrap().clone();
        let mut seen = Vec::new();
        for s in &sessions {
            let b = s.id.split('#').next().unwrap_or(&s.id).to_string();
            let what = if s.repo.is_empty() { s.agent.clone() } else { format!("{} in {}", s.agent, s.repo) };
            if s.state == "failed" {
                add(Raise { key: format!("session-failed:{me}/{b}"), kind: "session_failed".into(), title: format!("A session failed on {}", self.name), detail: format!("{what} ({}){}", short(&s.id), if s.msg.is_empty() { String::new() } else { format!(": {}", s.msg) }), machine: me.clone(), session: s.id.clone(), ..Default::default() });
            }
            if s.state == "waiting" {
                let k = format!("waiting:{me}/{b}");
                let from = *since.entry(k.clone()).or_insert(now);
                seen.push(k.clone());
                if now.saturating_sub(from) >= self.cfg.alert_waiting.as_millis() as u64 {
                    let on = match s.waiting_on.as_str() {
                        "permission" => "permission",
                        "question" => "an answer",
                        "auth" => "a login",
                        _ => "input",
                    };
                    add(Raise { key: k, kind: "waiting".into(), title: format!("A session on {} is waiting on you", self.name), detail: format!("{what} ({}) needs {on}{}", short(&s.id), if s.msg.is_empty() { String::new() } else { format!(": {}", s.msg) }), machine: me.clone(), session: s.id.clone(), ..Default::default() });
                }
            }
        }
        if let Some(m) = view.machines.iter().find(|m| m.is_self).and_then(|m| m.metrics.clone()) {
            let disk = if m.disk_total > 0 { m.disk_used * 100 / m.disk_total } else { 0 };
            if disk >= 90 {
                add(Raise { key: format!("disk:{me}"), kind: "disk".into(), title: format!("{}'s disk is {disk}% full", self.name), machine: me.clone(), ..Default::default() });
            }
            let mem = if m.mem_total > 0 { m.mem_used * 100 / m.mem_total } else { 0 };
            let k = format!("memory:{me}");
            if mem >= 95 {
                seen.push(k.clone());
                // A brief spike is not worth a notification.
                if now.saturating_sub(*since.entry(k.clone()).or_insert(now)) >= 4 * self.cfg.timing.alert_check.as_millis() as u64 {
                    add(Raise { key: k, kind: "memory".into(), title: format!("{} is low on memory ({mem}% used)", self.name), machine: me.clone(), ..Default::default() });
                }
            }
        }
        since.retain(|k, _| seen.contains(k));
        for q in &self.usage.lock().unwrap().latest.quota {
            if q.login == "expired" {
                add(Raise { key: format!("login:{me}/{}", q.agent), kind: "login".into(), title: format!("The {} login on {} has expired", q.agent, self.name), detail: "Sign in again on that machine.".into(), machine: me.clone(), ..Default::default() });
            }
            if let Some(w) = q.windows.iter().filter(|w| w.used_pct >= 80.0).max_by(|a, b| a.used_pct.total_cmp(&b.used_pct)) {
                let reset = if w.resets_ms > now { format!("; it resets in {} minutes", (w.resets_ms - now) / 60_000) } else { String::new() };
                add(Raise { key: format!("quota:{me}/{}", q.agent), kind: "quota".into(), title: format!("{} on {} has used {:.0}% of its {} limit", q.agent, self.name, w.used_pct, w.name), detail: format!("Idle work and sends prefer other machines{reset}."), machine: me.clone(), ..Default::default() });
            }
        }

        // Tasks that failed here.
        mine.push(format!("task-failed:{me}/"));
        for t in self.board()?.tasks.values().filter(|t| t.status == "failed" && t.machine == *me) {
            add(Raise { key: format!("task-failed:{me}/{}", t.id), kind: "task_failed".into(), title: format!("Task {} failed", t.id), detail: format!("{}{}", t.title, if t.summary.is_empty() { String::new() } else { format!(": {}", t.summary) }), machine: me.clone(), task: t.id.clone(), ..Default::default() });
        }

        // Sync-profile items this machine will not overwrite by itself.
        mine.push(format!("drift:{me}/"));
        for (key, why) in self.drift.lock().unwrap().conflicts.iter() {
            add(Raise { key: format!("drift:{me}/{key}"), kind: "drift".into(), title: format!("{} is out of step on {}", key.rsplit('/').next().unwrap_or(key), self.name), detail: format!("{key}: {why}. Open the drift report, look at the difference, and copy the version you want."), machine: me.clone(), ..Default::default() });
        }

        // The fleet, watched by the first machine that is up.
        let leader = view.machines.iter().find(|m| m.status != "offline").is_some_and(|m| m.is_self);
        if leader {
            mine.extend(["offline:".to_string(), "job-missed:".to_string(), "job-failed:".to_string(), "spend:".to_string()]);
            let u = self.usage_view()?;
            for (what, spent, limit, key) in [("today", u.spent_day_usd, u.budget.day_usd, format!("spend:day/{}", u.today)), ("this month", u.spent_month_usd, u.budget.month_usd, format!("spend:month/{}", &u.today[..7]))] {
                if limit > 0.0 && spent >= limit {
                    add(Raise { key, kind: "spend".into(), title: format!("The fleet has used ${spent:.2} {what}, past your ${limit:.2} limit"), detail: "An estimate at API list prices. Nothing is stopped; this is a notice. Change the limit on Tokens and quota.".into(), ..Default::default() });
                }
            }
            // A newer release, until every machine that is up runs it. With the
            // check on but no answer yet, an alert already raised is left alone.
            let latest = self.latest_release.lock().unwrap().clone();
            if latest.is_some() || !self.cfg.update_check {
                mine.push("update:".to_string());
            }
            if let Some(tag) = latest {
                let new = wh_core::release::numbers(&tag);
                let behind: Vec<&str> = view.machines.iter().filter(|m| m.status != "offline" && wh_core::release::numbers(&m.version).is_some_and(|v| Some(v) < new)).map(|m| m.name.as_str()).collect();
                if !behind.is_empty() {
                    let who = if behind.len() == 1 { format!("{} runs", behind[0]) } else { format!("{} and {} run", behind[..behind.len() - 1].join(", "), behind[behind.len() - 1]) };
                    add(Raise { key: format!("update:{tag}"), kind: "update".into(), title: format!("Wheelhouse {} is out", tag.trim_start_matches('v')), detail: format!("{who} an older version. Run `wheelhouse upgrade` on a machine to move it to the new one; Settings lists each machine's version."), ..Default::default() });
                }
            }
            let state = self.store.state_all()?;
            for m in view.machines.iter().filter(|m| m.status == "offline" && !m.is_self && m.last_seen_ago_ms.is_some()) {
                if self.hears_the_fleet(&m.id, &state) {
                    add(Raise { key: format!("offline:{}", m.id), kind: "offline".into(), title: format!("{} is offline", m.name), detail: format!("No heartbeat for {} minutes. Its task claims lapse and return to ready.", m.last_seen_ago_ms.unwrap_or(0) / 60_000), machine: m.id.clone(), ..Default::default() });
                }
            }
            for j in self.jobs()? {
                let on = j.machine_names.first().cloned().unwrap_or_default();
                if j.missed {
                    add(Raise { key: format!("job-missed:{}", j.id), kind: "job_missed".into(), title: format!("Scheduled job \"{}\" missed its time on {on}", j.name), detail: "Run it now, there or on another machine, from Queue and schedules.".into(), machine: j.machines.first().cloned().unwrap_or_default(), ..Default::default() });
                }
                if let Some(r) = j.runs.first().filter(|r| r.state == "failed" && now.saturating_sub(r.ended_ms) < DAY_MS) {
                    add(Raise { key: format!("job-failed:{}", j.id), kind: "job_failed".into(), title: format!("Job \"{}\" failed on {}", j.name, r.machine_name), detail: if r.reason.is_empty() { r.result.clone() } else { r.reason.clone() }, machine: r.machine.clone(), ..Default::default() });
                }
            }
        }
        Ok((want, mine))
    }

    async fn alerts_round(&self, since: &mut HashMap<String, u64>, last_notified: &mut String) -> Result<()> {
        let (want, mine) = self.alerts_wanted(since)?;
        let all = self.alerts_all()?;
        let open: HashMap<&str, &Alert> = all.iter().filter(|a| a.open()).map(|a| (a.key.as_str(), a)).collect();
        for (key, r) in &want {
            if !open.contains_key(key.as_str()) {
                tracing::info!(%key, "alert: {}", r.title);
                self.alert_raise(r)?;
            }
        }
        for key in open.keys().filter(|k| mine.iter().any(|p| k.starts_with(p.as_str())) && !want.contains_key(**k)) {
            self.append(Author::daemon(), CLEARED, &Key { key: key.to_string() })?;
        }

        // Tell the human about alerts not yet shown here.
        let now = wh_core::now_ms();
        let fresh: Vec<Alert> = self.alerts_all()?.into_iter().filter(|a| a.id.as_str() > last_notified.as_str()).collect();
        for a in &fresh {
            if a.open() && now.saturating_sub(a.raised_ms) < 10 * 60 * 1000 {
                if self.cfg.desktop_notify {
                    desktop(&a.title, &a.detail).await;
                }
                if a.raised_by == self.id {
                    if let Err(e) = self.notify_phone(&a.title, &a.detail).await {
                        tracing::warn!("sending an alert to the phone channel: {e:#}");
                    }
                }
            }
        }
        if let Some(a) = fresh.iter().map(|a| &a.id).max() {
            *last_notified = a.clone();
            self.store.meta_set("alerts-notified", a)?;
        }
        Ok(())
    }

    /// Send one message to the configured phone channel. Ok(false) when none is set up.
    pub async fn notify_phone(&self, title: &str, detail: &str) -> Result<bool> {
        let url = self.cfg.notify_url.as_str();
        let req = match self.cfg.notify_kind.as_str() {
            "" => return Ok(false),
            "ntfy" => self.http.post(url).header("Title", title.replace(['\n', '\r'], " ")).header("Tags", "ship").body(if detail.is_empty() { title.to_string() } else { detail.to_string() }),
            "webhook" => self.http.post(url).json(&serde_json::json!({"title": title, "detail": detail, "machine": self.name})),
            "pushover" => {
                let (Some(token), Some(user)) = (self.keystore.get("notify-pushover-token")?, self.keystore.get("notify-pushover-user")?) else { bail!("Pushover needs its two keys: run `wheelhouse notify set pushover`") };
                self.http.post("https://api.pushover.net/1/messages.json").json(&serde_json::json!({"token": token, "user": user, "title": title, "message": if detail.is_empty() { title } else { detail }}))
            }
            other => bail!("unknown notify kind {other:?}; use ntfy, pushover or webhook"),
        };
        let resp = req.send().await?;
        if !resp.status().is_success() {
            bail!("the channel answered {}", resp.status());
        }
        Ok(true)
    }

    /// Keep the two Pushover keys in this machine's keystore. They are never written to the log.
    pub fn notify_set(&self, caller: &Caller, token: &str, user: &str) -> Result<()> {
        self.human(caller, "store the keys for phone notifications", true)?;
        self.keystore.set("notify-pushover-token", token.trim())?;
        self.keystore.set("notify-pushover-user", user.trim())?;
        Ok(())
    }
}

/// A notification on this machine's screen.
async fn desktop(title: &str, detail: &str) {
    if !cfg!(target_os = "macos") {
        return;
    }
    // The text is passed as arguments, never spliced into the script.
    let script = "on run argv\ndisplay notification (item 2 of argv) with title \"Wheelhouse\" subtitle (item 1 of argv)\nend run";
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), tokio::process::Command::new("/usr/bin/osascript").args(["-e", script, title, detail]).output()).await;
}

pub(crate) async fn watch(d: Arc<Daemon>) {
    let mut since = HashMap::new();
    // Alerts raised before this daemon first ran are not news.
    let mut last = d.store.meta_get("alerts-notified").ok().flatten().unwrap_or_default();
    // Give peers time to report in before judging anyone absent.
    tokio::time::sleep(d.cfg.timing.offline_after.min(std::time::Duration::from_secs(30))).await;
    loop {
        if d.initialized() {
            if let Err(e) = d.alerts_round(&mut since, &mut last).await {
                tracing::warn!("alerts: {e:#}");
            }
        }
        tokio::time::sleep(d.cfg.timing.alert_check).await;
    }
}
