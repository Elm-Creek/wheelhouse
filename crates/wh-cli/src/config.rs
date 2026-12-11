//! Drift, keys and preview links, as text.

use crate::fmt::ago;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use wh_client::Client;
use wh_core::api::{DriftView, FileDiff, KeysView, Port, Preview};

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub async fn drift(c: &Client, all: bool, json: bool) -> Result<()> {
    let v: DriftView = c.get("/v1/drift").await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let names: Vec<&str> = v.machines.iter().filter(|m| m.reported).map(|m| m.name.as_str()).collect();
    if names.is_empty() {
        println!("No machine has reported its configuration yet. This fills in within a minute.");
        return Ok(());
    }
    for m in v.machines.iter().filter(|m| !m.reported) {
        println!("({} has not reported yet)", m.name);
    }
    let width = names.iter().map(|n| n.len()).max().unwrap_or(6).max(8) + 2;
    let shown: Vec<_> = v.rows.iter().filter(|r| all || r.status != "same" || r.in_profile).collect();
    println!("{:<46} {}", "ITEM", names.iter().map(|n| format!("{n:<width$}")).collect::<String>());
    for r in &shown {
        // Letters stand for distinct versions: machines with the same letter have the same content.
        let mut seen: Vec<&str> = Vec::new();
        let cells: String = r
            .cells
            .iter()
            .map(|cell| {
                let mark = if cell.hash.is_empty() {
                    "–".to_string()
                } else {
                    let i = seen.iter().position(|h| *h == cell.hash).unwrap_or_else(|| {
                        seen.push(&cell.hash);
                        seen.len() - 1
                    });
                    let mut m = ((b'A' + i.min(25) as u8) as char).to_string();
                    if r.standard == cell.machine {
                        m.push('*');
                    }
                    if cell.uses > 0 {
                        m.push_str(&format!(" ({}x)", cell.uses));
                    }
                    m
                };
                format!("{mark:<width$}")
            })
            .collect();
        let state = match r.status.as_str() {
            "differs" => "DIFFERS",
            "missing" => "missing",
            _ => "same",
        };
        println!("{:<46} {cells}{state}{}{}", format!("{}/{}/{}", r.agent, r.kind, r.name), if r.in_profile { " · kept in step" } else { "" }, if r.conflict.is_empty() { String::new() } else { format!("\n    conflict: {}", r.conflict) });
    }
    let same = v.rows.len() - v.rows.iter().filter(|r| r.status != "same").count();
    if !all {
        println!("{} items are the same everywhere (--all shows them). A letter marks a version, * the standard, – absent, (Nx) uses of a skill in 30 days.", same);
    }
    if !v.versions.is_empty() {
        println!("\n{:<46} {}", "VERSION", names.iter().map(|n| format!("{n:<width$}")).collect::<String>());
        for t in &v.versions {
            println!("{:<46} {}{}", t.tool, t.cells.iter().map(|x| format!("{:<width$}", if x.is_empty() { "–" } else { x })).collect::<String>(), if t.differs { "DIFFERS" } else { "" });
        }
    }
    println!("\nSee a difference:  wheelhouse drift diff <item> <machine> <machine>\nBring others in line:  wheelhouse drift copy <item> --from <machine>");
    Ok(())
}

pub async fn drift_diff(c: &Client, key: &str, a: &str, b: &str) -> Result<()> {
    let files: Vec<FileDiff> = c.get(&format!("/v1/drift/diff?key={}&a={}&b={}", enc(key), enc(a), enc(b))).await?;
    if files.is_empty() {
        println!("No difference.");
    }
    for f in files {
        println!("=== {} ({})\n{}", if f.path.is_empty() { key } else { &f.path }, f.state, f.diff);
    }
    Ok(())
}

pub async fn drift_copy(c: &Client, key: &str, from: &str, to: Vec<String>) -> Result<()> {
    let v: Value = c.post("/v1/drift/copy", &json!({"key": key, "from": from, "to": to})).await?;
    let list = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    if !list("copied").is_empty() {
        println!("Copied {key} from {from} to {}. What it replaced is kept in each machine's data folder under replaced/.", list("copied"));
    }
    if !list("failed").is_empty() {
        bail!("not copied: {}", list("failed"));
    }
    Ok(())
}

pub async fn drift_standard(c: &Client, key: &str, machine: &str) -> Result<()> {
    let machine = if machine == "none" { "" } else { machine };
    let _: Value = c.post("/v1/drift/standard", &json!({"key": key, "machine": machine})).await?;
    println!("{}", if machine.is_empty() { format!("{key} has no standard now.") } else { format!("{machine}'s copy of {key} is the standard.") });
    Ok(())
}

pub async fn drift_profile(c: &Client, key: &str, on: bool) -> Result<()> {
    let _: Value = c.post("/v1/drift/profile", &json!({"key": key, "on": on})).await?;
    println!("{}", if on { format!("{key} is now kept in step on every machine. A change on one follows to the others; changes on two are reported, not overwritten.") } else { format!("{key} is no longer kept in step.") });
    Ok(())
}

pub async fn keys(c: &Client, kind: Option<String>, json: bool) -> Result<()> {
    let v: KeysView = c.get("/v1/keys").await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let names: Vec<&str> = v.machines.iter().filter(|m| m.reported).map(|m| m.name.as_str()).collect();
    let width = names.iter().map(|n| n.len()).max().unwrap_or(6).max(10) + 2;
    println!("{:<8} {:<34} {:<30} {}", "KIND", "NAME", "WHERE", names.iter().map(|n| format!("{n:<width$}")).collect::<String>());
    for r in v.rows.iter().filter(|r| kind.as_deref().is_none_or(|k| r.kind == k)) {
        let cells: String = r
            .cells
            .iter()
            .map(|cell| {
                let mark = if !cell.present {
                    "–".to_string()
                } else if cell.status == "expired" {
                    "EXPIRED".to_string()
                } else if !cell.fingerprint.is_empty() {
                    cell.fingerprint.clone()
                } else {
                    "yes".to_string()
                };
                format!("{mark:<width$}")
            })
            .collect();
        println!("{:<8} {:<34} {:<30} {cells}{}", r.kind, crate::fmt::clip(&r.name, 34), crate::fmt::clip(&r.location, 30), if r.status == "differs" { "DIFFERS" } else { "" });
    }
    println!("\nEight characters are a fingerprint: the same on two machines means the same value. Values are never shown.\nCopy one:  wheelhouse keys copy <name> --from <machine> --to <machine> [--where <location>]");
    Ok(())
}

pub async fn key_copy(c: &Client, name: &str, location: Option<String>, from: &str, to: &str) -> Result<()> {
    let v: KeysView = c.get("/v1/keys").await?;
    let at = v.machines.iter().filter(|m| m.reported).position(|m| m.name.eq_ignore_ascii_case(from) || m.id.starts_with(from)).ok_or_else(|| anyhow::anyhow!("no machine called {from} has reported its keys"))?;
    let found: Vec<_> = v.rows.iter().filter(|r| r.name == name && location.as_deref().is_none_or(|l| r.location == l) && r.cells[at].present).collect();
    let row = match found.as_slice() {
        [r] => r,
        [] => bail!("{from} has no key called {name}"),
        many => bail!("{from} has {name} in more than one place; add --where with one of: {}", many.iter().map(|r| r.location.as_str()).collect::<Vec<_>>().join(", ")),
    };
    let _: Value = c.post("/v1/keys/copy", &json!({"id": row.cells[at].id, "from": from, "to": to})).await?;
    println!("Copied {name} ({}) from {from} to {to}. The value went straight between the two machines; the timeline records only that it happened.", row.location);
    Ok(())
}

pub async fn ports(c: &Client, json: bool) -> Result<()> {
    let ports: Vec<Port> = c.get("/v1/ports").await?;
    let links: Vec<Preview> = c.get("/v1/previews").await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&json!({"ports": ports, "links": links}))?);
        return Ok(());
    }
    if ports.is_empty() {
        println!("No session is running a server right now.");
    }
    for p in &ports {
        println!("{:<10} port {:<6} {:<14} {}{}{}", p.machine_name, p.port, p.command, if p.repo.is_empty() { String::new() } else { format!("{} ", p.repo) }, if p.task.is_empty() { String::new() } else { format!("[{}] ", p.task) }, if p.local_only { "(this machine only)" } else { "" });
    }
    let now = wh_core::now_ms();
    if !links.is_empty() {
        println!("\nShared now:");
    }
    for l in &links {
        println!("{}  {}  {} port {} · {}{}{}", l.id, l.url, l.machine_name, l.port, if l.public { "PUBLIC" } else { "private network" }, if l.password { " · password" } else { "" }, if l.expires_ms > 0 { format!(" · ends in {}", ago(l.expires_ms.saturating_sub(now))) } else { String::new() });
        for o in &l.opened {
            println!("      opened by {} {} times, last {} ago", o.who, o.count, ago(now.saturating_sub(o.last_ms)));
        }
    }
    println!("\nShare:  wheelhouse preview share <port> [--machine <name>] [--public [--hours 24] [--password]]\nEnd:    wheelhouse preview revoke <id>");
    Ok(())
}

pub async fn preview_share(c: &Client, machine: Option<String>, port: u16, public: bool, hours: Option<f64>, password: bool) -> Result<()> {
    let password = if password {
        // Read from standard input, so it never appears in the command or its history.
        eprintln!("Password for the link (then Enter):");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        Some(line.trim().to_string())
    } else {
        None
    };
    let p: Preview = c.post("/v1/previews", &json!({"machine": machine.unwrap_or_default(), "port": port, "public": public, "hours": hours, "password": password})).await?;
    println!("{}  {}", p.id, p.url);
    println!("{}{}{}", if p.public { "Anyone with this link can open it" } else { "Opens on your own devices on the private network" }, if p.password { ", with the password (leave the user name empty)" } else { "" }, if p.expires_ms > 0 { format!(". It ends in {}.", ago(p.expires_ms.saturating_sub(wh_core::now_ms()))) } else { ". It stays until revoked.".into() });
    Ok(())
}

pub async fn preview_revoke(c: &Client, id: &str) -> Result<()> {
    let _: Value = c.post(&format!("/v1/previews/{}/revoke", enc(id)), &json!({})).await?;
    println!("{id} has ended.");
    Ok(())
}

pub async fn log_scan(c: &Client) -> Result<()> {
    eprintln!("Strings to look for, one per line, then end of input (Ctrl-D):");
    let needles: Vec<String> = std::io::stdin().lines().map_while(|l| l.ok()).map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    if needles.iter().any(|n| n.len() < 6) {
        bail!("each string must be at least six characters");
    }
    let v: Value = c.post("/v1/log/scan", &json!({"needles": needles})).await?;
    let found = v["found"].as_array().cloned().unwrap_or_default();
    println!("Searched {} events and {} shared state entries for {} strings.", v["events"], v["state"], needles.len());
    if found.is_empty() {
        println!("None found.");
        return Ok(());
    }
    for f in &found {
        println!("FOUND in {}", f.as_str().unwrap_or_default());
    }
    bail!("{} places hold one of the strings", found.len())
}

/// Where each machine asks the person to confirm, and changing it.
pub async fn confirm(c: &Client, set: Option<(String, bool)>) -> Result<()> {
    let rows: Vec<Value> = match set {
        Some((machine, here)) => c.post("/v1/presence", &json!({"machine": machine, "here": here})).await?,
        None => c.get("/v1/presence").await?,
    };
    for r in &rows {
        let (name, at) = (r["name"].as_str().unwrap_or(""), r["at_name"].as_str().unwrap_or(""));
        println!("{name:<12} asks on {}", if r["machine"] == r["at"] { "its own screen".to_string() } else { at.to_string() });
    }
    println!("\nFor a machine with no screen in use, run on the machine you sit at:  wheelhouse confirm here --for <machine>\nBack to its own screen:  wheelhouse confirm own --for <machine>");
    Ok(())
}
