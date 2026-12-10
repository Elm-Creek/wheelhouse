//! Plain-text formatting shared by the list commands and the dashboard.

use wh_core::api::{FleetView, MachineView, SessionView};

pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

pub fn bytes(n: u64) -> String {
    const GB: f64 = 1_073_741_824.0;
    let g = n as f64 / GB;
    if g >= 100.0 {
        format!("{g:.0} GB")
    } else if g >= 1.0 {
        format!("{g:.1} GB")
    } else {
        format!("{:.0} MB", n as f64 / 1_048_576.0)
    }
}

pub fn pct(used: u64, total: u64) -> u64 {
    if total == 0 {
        0
    } else {
        used * 100 / total
    }
}

/// "12s", "4m", "3h", "2d".
pub fn ago(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

pub fn clock_time(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64)
        .map(|t| t.with_timezone(&chrono::Local).format("%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

/// Status is always an icon and a word, never colour alone.
pub fn machine_status(m: &MachineView) -> (&'static str, &'static str) {
    match m.status.as_str() {
        "online" => ("●", "online"),
        "degraded" => ("◐", "degraded"),
        _ => ("○", "offline"),
    }
}

pub fn session_state(state: &str) -> (&'static str, &'static str) {
    match state {
        "working" => ("▶", "working"),
        "waiting" => ("!", "waiting on you"),
        "done" => ("✓", "done"),
        "failed" => ("✗", "failed"),
        _ => ("·", "idle"),
    }
}

pub fn session_counts(m: &MachineView) -> String {
    let parts: Vec<String> = ["working", "waiting", "done", "failed", "idle"]
        .iter()
        .filter_map(|k| m.session_counts.get(*k).filter(|n| **n > 0).map(|n| format!("{n} {k}")))
        .collect();
    if parts.is_empty() {
        "no sessions".into()
    } else {
        parts.join(", ")
    }
}

pub fn seen(m: &MachineView) -> String {
    match (m.is_self, m.last_seen_ago_ms) {
        (true, _) => "this machine".into(),
        (_, Some(a)) => format!("seen {} ago", ago(a)),
        (_, None) => "never seen".into(),
    }
}

pub fn where_(s: &SessionView) -> String {
    match (s.session.repo.is_empty(), s.session.branch.is_empty()) {
        (false, false) => format!("{}@{}", s.session.repo, s.session.branch),
        (false, true) => s.session.repo.clone(),
        _ => s.session.cwd.rsplit('/').next().unwrap_or("").to_string(),
    }
}

pub fn machines(f: &FleetView) {
    if f.machines.is_empty() {
        println!("This machine is not in a fleet yet.");
        return;
    }
    println!("{:<14} {:<11} {:>5} {:>5} {:>5}  {:<9} {:<28} {}", "MACHINE", "STATUS", "CPU", "MEM", "DISK", "THERMAL", "SESSIONS", "TAGS");
    for m in &f.machines {
        let (icon, word) = machine_status(m);
        let (cpu, mem, disk, thermal) = match &m.metrics {
            Some(x) => (format!("{:.0}%", x.cpu_pct), format!("{}%", pct(x.mem_used, x.mem_total)), format!("{}%", pct(x.disk_used, x.disk_total)), x.thermal.clone()),
            None => ("-".into(), "-".into(), "-".into(), "-".into()),
        };
        println!("{:<14} {icon} {:<9} {cpu:>5} {mem:>5} {disk:>5}  {thermal:<9} {:<28} {}", clip(&m.name, 14), word, session_counts(m), m.tags.join(","));
        if !m.status_reason.is_empty() {
            println!("{:<14}   {}", "", m.status_reason);
        }
    }
}

pub fn sessions(f: &FleetView) {
    if f.sessions.is_empty() {
        println!("No agent sessions are running.");
        return;
    }
    println!("{:<16} {:<10} {:<12} {:<26} {:<8} {}", "STATE", "MACHINE", "AGENT", "REPOSITORY", "ACTIVE", "DOING");
    for s in &f.sessions {
        let (icon, word) = session_state(&s.session.state);
        let active = if s.session.last_activity_ms > 0 { ago(f.now_ms.saturating_sub(s.session.last_activity_ms)) } else { "-".into() };
        let doing = if s.session.msg.is_empty() { &s.session.title } else { &s.session.msg };
        println!("{icon} {:<14} {:<10} {:<12} {:<26} {:<8} {}", word, clip(&s.machine_name, 10), s.session.agent, clip(&where_(s), 26), active, clip(doing, 60));
    }
}
