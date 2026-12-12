//! `wheelhouse setup`: look at what this machine still needs and walk the
//! person through it, one question at a time. `--check` only looks.

use anyhow::Result;
use serde_json::Value;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use wh_client::Client;

struct Row {
    id: String,
    title: String,
    state: String,
    detail: String,
    fix: String,
}

fn row(v: &Value) -> Row {
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Row {
        id: s("id"),
        title: s("title"),
        state: s("state"),
        detail: s("detail"),
        fix: s("fix"),
    }
}

fn mark(state: &str) -> &'static str {
    match state {
        "ok" => "ok      ",
        "todo" => "next    ",
        "problem" => "problem ",
        _ => "optional",
    }
}

fn show(rows: &[Row]) {
    for r in rows {
        println!("  {}  {}: {}", mark(&r.state), r.title, r.detail);
        if !r.fix.is_empty() && r.state != "ok" {
            println!("            {}", r.fix);
        }
    }
}

/// Ask a question on the terminal. `None` when there is nobody to ask.
fn ask(question: &str) -> Option<String> {
    if !std::io::stdin().is_terminal() {
        return None;
    }
    print!("{question} ");
    std::io::stdout().flush().ok()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok()?;
    Some(line.trim().to_string())
}

fn yes(question: &str, default_yes: bool) -> bool {
    match ask(&format!(
        "{question} [{}]",
        if default_yes { "Y/n" } else { "y/N" }
    )) {
        None => false,
        Some(a) if a.is_empty() => default_yes,
        Some(a) => a.eq_ignore_ascii_case("y") || a.eq_ignore_ascii_case("yes"),
    }
}

/// Whether the agents on this machine were given the Wheelhouse tools.
fn agents_row() -> Row {
    let skill = crate::agents::claude_dir()
        .join("skills/wheelhouse/SKILL.md")
        .is_file();
    if skill {
        Row {
            id: "tools".into(),
            title: "Agent tools".into(),
            state: "ok".into(),
            detail: "Claude Code and Codex were given the Wheelhouse tools.".into(),
            fix: String::new(),
        }
    } else {
        Row {
            id: "tools".into(),
            title: "Agent tools".into(),
            state: "todo".into(),
            detail: "Your agents do not have the Wheelhouse tools yet.".into(),
            fix: "Run: wheelhouse agents install".into(),
        }
    }
}

async fn daemon_rows(c: &Client) -> Result<Vec<Row>> {
    let v: Value = c.get("/v1/setup").await?;
    Ok(v["checks"]
        .as_array()
        .map(|a| a.iter().map(row).collect())
        .unwrap_or_default())
}

async fn all_rows(c: &Client) -> Result<Vec<Row>> {
    let mut rows = daemon_rows(c).await?;
    let at = rows
        .iter()
        .position(|r| r.id == "agents")
        .map(|i| i + 1)
        .unwrap_or(rows.len());
    rows.insert(at, agents_row());
    Ok(rows)
}

fn summary(rows: &[Row]) -> (usize, usize) {
    (
        rows.iter().filter(|r| r.state == "problem").count(),
        rows.iter().filter(|r| r.state == "todo").count(),
    )
}

pub async fn run(c: &Client, home: &Path, check_only: bool, json: bool) -> Result<()> {
    let interactive = !check_only && !json && std::io::stdin().is_terminal();

    // 1. The daemon.
    if c.status().await.is_err() {
        if json {
            println!("{}", serde_json::json!({"daemon": false, "checks": []}));
            return Ok(());
        }
        println!("The Wheelhouse daemon is not running on this machine.");
        if !interactive || !yes("Start it now, and at every login?", true) {
            println!("  Start it with: wheelhouse install");
            std::process::exit(1);
        }
        crate::service::install(home)?;
        if cfg!(target_os = "macos") {
            println!("If macOS asks to let wheelhoused use your keychain, answer Always Allow (it asks twice).");
        }
        let mut up = false;
        for _ in 0..120 {
            if c.status().await.is_ok() {
                up = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        if !up {
            println!(
                "The daemon did not answer within a minute. Look at its log: {}",
                wh_core::paths::log(home).display()
            );
            std::process::exit(1);
        }
        println!();
    }

    let mut rows = all_rows(c).await?;
    if json {
        let list: Vec<Value> = rows.iter().map(|r| serde_json::json!({"id": r.id, "title": r.title, "state": r.state, "detail": r.detail, "fix": r.fix})).collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({"daemon": true, "checks": list}))?
        );
        return Ok(());
    }
    let status = c.status().await?;
    println!("Wheelhouse on {} ({})", status.name, status.version);
    show(&rows);

    if interactive {
        let state = |rows: &[Row], id: &str| {
            rows.iter()
                .find(|r| r.id == id)
                .map(|r| r.state.clone())
                .unwrap_or_default()
        };

        // 2. Without the private network nothing else can work.
        if state(&rows, "network") == "problem" {
            println!("\nFix the private network first, then run `wheelhouse setup` again.");
            std::process::exit(1);
        }

        // 3. A fleet.
        if !status.initialized && state(&rows, "fleet") == "todo" {
            println!("\nThis machine is not in a fleet.");
            println!("  1  Start a new fleet here (this is your first machine)");
            println!("  2  Join a fleet you already have (you need a code from `wheelhouse pair` on a machine in it)");
            println!("  3  Not now");
            match ask("Choose 1, 2 or 3:").as_deref() {
                Some("1") => {
                    let name = ask("A name for the fleet [My fleet]:")
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| "My fleet".into());
                    match c.init(&name).await {
                        Ok(s) => println!(
                            "Created fleet \"{}\" with {} as its first machine.",
                            s.fleet_name, s.name
                        ),
                        Err(e) => println!("Could not create the fleet: {e}"),
                    }
                }
                Some("2") => {
                    let code = ask("The pairing code:").unwrap_or_default();
                    if code.is_empty() {
                        println!("No code given; skipped.");
                    } else {
                        match crate::join(c, &[code]).await {
                            Ok(r) => println!(
                                "Joined fleet \"{}\".",
                                r["fleet_name"].as_str().unwrap_or("")
                            ),
                            Err(e) => println!("Could not join: {e}"),
                        }
                    }
                }
                _ => println!("Skipped."),
            }
        }

        // 4. The agents' tools.
        if state(&rows, "tools") == "todo" && state(&rows, "agents") == "ok" {
            println!("\nYour agents can be given the Wheelhouse tools: the task board, chat and shared memory.");
            println!("This registers a tool server with Claude Code and Codex, installs a skill, and adds hooks and a");
            println!("status line wrapper to Claude Code's settings (the previous settings file is kept beside it).");
            if yes("Do that now?", false) {
                crate::agents::install()?;
            } else {
                println!("Skipped. Later: wheelhouse agents install");
            }
        }

        rows = all_rows(c).await?;
        println!("\nNow:");
        show(&rows);
    }

    let (problems, todo) = summary(&rows);
    println!();
    if problems > 0 {
        println!(
            "{problems} problem{} to fix.",
            if problems == 1 { "" } else { "s" }
        );
        std::process::exit(1);
    } else if todo > 0 {
        println!(
            "{todo} step{} left. Run `wheelhouse setup` again any time.",
            if todo == 1 { "" } else { "s" }
        );
    } else {
        println!("This machine is set up. Try `wheelhouse dash`, or open the Wheelhouse app.");
    }
    Ok(())
}
