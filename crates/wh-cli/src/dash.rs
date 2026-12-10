//! The full-screen terminal dashboard: one card per machine, then every
//! session, with the ones waiting on the human at the top.

use crate::fmt;
use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Sparkline, Table};
use ratatui::Frame;
use std::time::{Duration, Instant};
use wh_client::Client;
use wh_core::api::{FleetView, MachineView};

// The Wheelhouse palette: a ship's bridge at night.
const SEA: Color = Color::Rgb(0x4a, 0x9c, 0xc9);
const BRASS: Color = Color::Rgb(0xc8, 0x96, 0x3e);
const FOG: Color = Color::Rgb(0x8a, 0x97, 0xa6);
const GREEN: Color = Color::Rgb(0x2e, 0x9e, 0x6b);
const AMBER: Color = Color::Rgb(0xe0, 0xa5, 0x26);
const RED: Color = Color::Rgb(0xd6, 0x45, 0x3d);

fn machine_color(status: &str) -> Color {
    match status {
        "online" => GREEN,
        "degraded" => AMBER,
        _ => RED,
    }
}

fn session_color(state: &str) -> Color {
    match state {
        "working" | "done" => GREEN,
        "waiting" => AMBER,
        "failed" => RED,
        _ => FOG,
    }
}

fn bar(label: &str, pct: u64, detail: &str, width: u16) -> Line<'static> {
    let room = width.saturating_sub(6 + 5 + detail.chars().count() as u16 + 1).clamp(4, 24) as usize;
    let filled = (pct.min(100) as usize * room + 50) / 100;
    Line::from(vec![
        Span::styled(format!("{label:<5}"), Style::new().fg(FOG)),
        Span::styled("█".repeat(filled), Style::new().fg(SEA)),
        Span::styled("░".repeat(room - filled), Style::new().fg(FOG).add_modifier(Modifier::DIM)),
        Span::raw(format!(" {pct:>3}% ")),
        Span::styled(detail.to_string(), Style::new().fg(FOG)),
    ])
}

fn card(f: &mut Frame, area: Rect, m: &MachineView) {
    let (icon, word) = fmt::machine_status(m);
    let color = machine_color(&m.status);
    let title = Line::from(vec![
        Span::styled(format!(" {} ", m.name), Style::new().fg(BRASS).add_modifier(Modifier::BOLD)),
        Span::styled(format!("{icon} {word} "), Style::new().fg(color)),
    ]);
    let block = Block::new().borders(Borders::ALL).border_style(Style::new().fg(FOG)).title(title);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [text, spark] = Layout::vertical([Constraint::Min(0), Constraint::Length(2)]).areas(inner);

    let mut lines: Vec<Line> = Vec::new();
    let why = if m.status_reason.is_empty() { fmt::seen(m) } else { m.status_reason.clone() };
    let hardware = if m.hardware.is_empty() { String::new() } else { format!("{} · ", m.hardware) };
    lines.push(Line::styled(fmt::clip(&format!("{hardware}{why}"), inner.width as usize), Style::new().fg(FOG)));
    match &m.metrics {
        Some(x) => {
            lines.push(bar("CPU", x.cpu_pct.round() as u64, &format!("load {:.1}", x.load1), inner.width));
            lines.push(bar("MEM", fmt::pct(x.mem_used, x.mem_total), &fmt::bytes(x.mem_total), inner.width));
            lines.push(bar("DISK", fmt::pct(x.disk_used, x.disk_total), &format!("{} free", fmt::bytes(x.disk_total.saturating_sub(x.disk_used))), inner.width));
            let heat = if x.thermal == "throttled" { Style::new().fg(AMBER) } else { Style::new() };
            lines.push(Line::from(vec![Span::styled("HEAT ", Style::new().fg(FOG)), Span::styled(x.thermal.clone(), heat)]));
            for model in x.models.iter().take(2) {
                lines.push(Line::from(vec![Span::styled("LLM  ", Style::new().fg(FOG)), Span::raw(fmt::clip(&format!("{} ({})", model.name, fmt::bytes(model.bytes)), inner.width.saturating_sub(5) as usize))]));
            }
        }
        None => lines.push(Line::styled("no metrics", Style::new().fg(FOG))),
    }
    lines.push(Line::from(vec![Span::styled("RUNS ", Style::new().fg(FOG)), Span::raw(fmt::session_counts(m))]));
    if !m.tags.is_empty() {
        lines.push(Line::from(vec![Span::styled("TAGS ", Style::new().fg(FOG)), Span::raw(m.tags.join(", "))]));
    }
    f.render_widget(Paragraph::new(lines), text);

    // CPU over the last 24 hours, newest at the right edge.
    let [label, graph] = Layout::horizontal([Constraint::Length(5), Constraint::Min(0)]).areas(spark);
    f.render_widget(Paragraph::new(vec![Line::styled("24h", Style::new().fg(FOG)), Line::styled("CPU", Style::new().fg(FOG))]), label);
    let take = graph.width as usize;
    let data: Vec<u64> = m.day.iter().rev().take(take).rev().map(|r| r.cpu_pct.round() as u64).collect();
    if data.is_empty() {
        f.render_widget(Paragraph::new(Line::styled("collecting…", Style::new().fg(FOG).add_modifier(Modifier::DIM))), graph);
    } else {
        f.render_widget(Sparkline::default().data(&data).max(100).style(Style::new().fg(SEA)), graph);
    }
}

fn draw(f: &mut Frame, view: Option<&FleetView>, error: Option<&str>) {
    let [head, cards, list, foot] = Layout::vertical([Constraint::Length(1), Constraint::Length(13), Constraint::Min(3), Constraint::Length(1)]).areas(f.area());
    let Some(v) = view else {
        f.render_widget(Paragraph::new(error.unwrap_or("connecting…").to_string()), f.area());
        return;
    };
    let up = v.machines.iter().filter(|m| m.status != "offline").count();
    let waiting = v.sessions.iter().filter(|s| s.session.state == "waiting").count();
    let mut title = vec![
        Span::styled("WHEELHOUSE CONTROL", Style::new().fg(BRASS).add_modifier(Modifier::BOLD)),
        Span::styled(format!("  {} · {up} of {} machines up · {} sessions", v.fleet_name, v.machines.len(), v.sessions.len()), Style::new().fg(FOG)),
    ];
    if waiting > 0 {
        title.push(Span::styled(format!(" · ! {waiting} waiting on you"), Style::new().fg(AMBER).add_modifier(Modifier::BOLD)));
    }
    f.render_widget(Paragraph::new(Line::from(title)), head);

    if v.machines.is_empty() {
        f.render_widget(Paragraph::new("This machine is not in a fleet yet. Run `wheelhouse init` or `wheelhouse join`."), cards);
    } else {
        let n = v.machines.len().min((cards.width / 34).max(1) as usize);
        // Cards share the width but stop growing past what their text needs.
        let each = (cards.width / n as u16).min(52);
        let cols = Layout::horizontal(vec![Constraint::Length(each); n]).split(cards);
        for (m, area) in v.machines.iter().zip(cols.iter()) {
            card(f, *area, m);
        }
    }

    let rows = v.sessions.iter().map(|s| {
        let (icon, word) = fmt::session_state(&s.session.state);
        let active = if s.session.last_activity_ms > 0 { fmt::ago(v.now_ms.saturating_sub(s.session.last_activity_ms)) } else { "-".into() };
        let doing = if s.session.msg.is_empty() { s.session.title.clone() } else { s.session.msg.clone() };
        Row::new(vec![
            Cell::from(format!("{icon} {word}")).style(Style::new().fg(session_color(&s.session.state))),
            Cell::from(s.machine_name.clone()),
            Cell::from(s.session.agent.clone()),
            Cell::from(fmt::where_(s)),
            Cell::from(active),
            Cell::from(doing).style(Style::new().fg(FOG)),
        ])
    });
    let widths = [Constraint::Length(16), Constraint::Length(12), Constraint::Length(12), Constraint::Length(28), Constraint::Length(7), Constraint::Min(10)];
    let table = Table::new(rows, widths)
        .header(Row::new(["STATE", "MACHINE", "AGENT", "REPOSITORY", "ACTIVE", "DOING"]).style(Style::new().fg(FOG)))
        .block(Block::new().borders(Borders::TOP).border_style(Style::new().fg(FOG)).title(Span::styled(" Sessions ", Style::new().fg(BRASS))));
    f.render_widget(table, list);
    if v.sessions.is_empty() {
        let [_, msg] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(list);
        f.render_widget(Paragraph::new(Line::styled("No agent sessions are running.", Style::new().fg(FOG))), msg);
    }

    let note = match error {
        Some(e) => Line::styled(format!("{e}: showing the last view received"), Style::new().fg(RED)),
        None => Line::styled("q quit", Style::new().fg(FOG)),
    };
    f.render_widget(Paragraph::new(note), foot);
}

pub async fn run(client: Client) -> Result<()> {
    let mut view = client.fleet().await.ok();
    let mut error: Option<String> = None;
    let mut terminal = ratatui::init();
    let mut last = Instant::now();
    let result = loop {
        if let Err(e) = terminal.draw(|f| draw(f, view.as_ref(), error.as_deref())) {
            break Err(e.into());
        }
        // Keys are checked ten times a second; the fleet is fetched once a second.
        let key = tokio::task::spawn_blocking(|| -> std::io::Result<Option<Event>> {
            if event::poll(Duration::from_millis(100))? {
                Ok(Some(event::read()?))
            } else {
                Ok(None)
            }
        })
        .await?;
        match key {
            Ok(Some(Event::Key(k))) if k.kind == KeyEventKind::Press => {
                let ctrl_c = k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL);
                if ctrl_c || matches!(k.code, KeyCode::Char('q') | KeyCode::Esc) {
                    break Ok(());
                }
            }
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
        if last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            match client.fleet().await {
                Ok(v) => {
                    view = Some(v);
                    error = None;
                }
                Err(e) => error = Some(e.to_string()),
            }
        }
    };
    ratatui::restore();
    result
}
