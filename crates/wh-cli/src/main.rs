//! `wheelhouse`: everything the desktop app does, from the terminal.

mod dash;
mod fmt;
mod service;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use wh_client::Client;

#[derive(Parser)]
#[command(name = "wheelhouse", version, about = "See and run coding agents across your machines.")]
struct Cli {
    /// Data directory of the daemon to talk to. Default: this user's, or $WHEELHOUSE_HOME.
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show this machine's daemon and fleet membership.
    Status,
    /// Create a new fleet with this machine as its first member.
    Init {
        /// A name for the fleet.
        #[arg(default_value = "fleet")]
        name: String,
    },
    /// Show a one-time code that lets one new machine join.
    Pair,
    /// Join a fleet: `wheelhouse join <CODE>` finds the machine that issued
    /// the code on the private network; `wheelhouse join <ADDR> <CODE>` names it.
    Join {
        #[arg(num_args = 1..=2, value_names = ["ADDR", "CODE"])]
        args: Vec<String>,
    },
    /// List machines with load and session counts.
    Machines,
    /// List agent sessions across the fleet.
    Sessions,
    /// Full-screen live dashboard.
    Dash,
    /// Show recent events from the fleet's log.
    Events {
        /// Only kinds starting with this, such as "session." or "machine.".
        #[arg(long, default_value = "")]
        kind: String,
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: usize,
    },
    /// Inspect the replicated log.
    Log {
        #[command(subcommand)]
        cmd: LogCmd,
    },
    /// Change this machine's role tags, such as local-llm or preview-host.
    Tag {
        #[command(subcommand)]
        cmd: TagCmd,
    },
    /// Remove a machine from the fleet. Its later events are refused.
    Remove { machine: String },
    /// Find Wheelhouse daemons on the private network.
    Discover,
    /// Start the daemon at login and keep it running.
    Install,
    /// Stop the daemon and stop starting it at login. Data is kept.
    Uninstall,
    /// Restart the daemon.
    Restart,
}

#[derive(Subcommand)]
enum LogCmd {
    /// Fingerprint of the log. Equal on two machines exactly when their logs are identical.
    Digest,
    /// Re-check every signature and hash link held on this machine.
    Verify,
}

#[derive(Subcommand)]
enum TagCmd {
    Add { tags: Vec<String> },
    Rm { tags: Vec<String> },
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli).await {
        eprintln!("wheelhouse: {e}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<()> {
    let home = cli.home.unwrap_or_else(wh_core::paths::home);
    let c = Client::new(&home);
    let json = cli.json;
    match cli.cmd.unwrap_or(Cmd::Status) {
        Cmd::Status => {
            let s = c.status().await?;
            if json {
                return print_json(&s);
            }
            println!("machine   {} ({})", s.name, &s.machine_id[..8]);
            println!("daemon    {} · peer API on {} · keys in {}", s.version, s.listen, s.keystore);
            if s.initialized {
                println!("fleet     {} ({}) · {} machine{}", s.fleet_name, &s.fleet_id[..8], s.members, if s.members == 1 { "" } else { "s" });
                println!("log       {} events", s.events);
            } else {
                println!("fleet     none yet: run `wheelhouse init` to start one, or `wheelhouse join` to join one");
            }
        }
        Cmd::Init { name } => {
            let s = c.init(&name).await?;
            if json {
                return print_json(&s);
            }
            println!("Created fleet \"{}\" with {} as its first machine.", s.fleet_name, s.name);
            println!("To add another machine, run `wheelhouse pair` here and `wheelhouse join <code>` there.");
        }
        Cmd::Pair => {
            let p = c.pair_code().await?;
            if json {
                return print_json(&p);
            }
            println!("Pairing code: {}", p.code);
            println!("On the new machine, within {} minutes, run:", p.expires_in_s / 60);
            match p.addrs.first() {
                Some(a) => println!("  wheelhouse join {a} {}", p.code),
                None => println!("  wheelhouse join <this machine's address> {}", p.code),
            }
        }
        Cmd::Join { args } => {
            let (addr, code) = match args.as_slice() {
                [addr, code] => (addr.clone(), code.clone()),
                [code] => {
                    let found = c.discover().await?;
                    let hosts: Vec<_> = found["daemons"].as_array().cloned().unwrap_or_default().into_iter().filter(|d| d["in_fleet"] == true).collect();
                    match hosts.as_slice() {
                        [one] => (one["addr"].as_str().unwrap_or_default().to_string(), code.clone()),
                        [] => bail!("found no Wheelhouse fleet on the private network; give the address: wheelhouse join <addr> <code>"),
                        many => {
                            let names: Vec<_> = many.iter().map(|d| format!("{} ({})", d["name"].as_str().unwrap_or("?"), d["addr"].as_str().unwrap_or("?"))).collect();
                            bail!("found several machines: {}. Say which one issued the code: wheelhouse join <addr> <code>", names.join(", "))
                        }
                    }
                }
                _ => unreachable!("clap limits this to one or two values"),
            };
            let r = c.join(&addr, &code).await?;
            if json {
                return print_json(&r);
            }
            println!("Joined fleet \"{}\" through {}.", r["fleet_name"].as_str().unwrap_or(""), r["sponsor"].as_str().unwrap_or(&addr));
        }
        Cmd::Machines => {
            let f = c.fleet().await?;
            if json {
                return print_json(&f.machines);
            }
            fmt::machines(&f);
        }
        Cmd::Sessions => {
            let f = c.fleet().await?;
            if json {
                return print_json(&f.sessions);
            }
            fmt::sessions(&f);
        }
        Cmd::Dash => dash::run(c).await?,
        Cmd::Events { kind, limit } => {
            let evs = c.events(&kind, limit).await?;
            if json {
                return print_json(&evs);
            }
            let names: std::collections::HashMap<String, String> = c.fleet().await?.machines.into_iter().map(|m| (m.id, m.name)).collect();
            for e in evs {
                let when = wh_core::clock::id_ms(&e.id).map(fmt::clock_time).unwrap_or_default();
                let who = names.get(&e.origin).cloned().unwrap_or_else(|| e.origin[..8].to_string());
                println!("{when}  {who:<12} {:<18} {}", e.kind, fmt::clip(e.payload.get(), 100));
            }
        }
        Cmd::Log { cmd: LogCmd::Digest } => {
            let d = c.digest().await?;
            if json {
                return print_json(&d);
            }
            println!("{}  {} events from {} machine{}", d.digest, d.events, d.heads.len(), if d.heads.len() == 1 { "" } else { "s" });
        }
        Cmd::Log { cmd: LogCmd::Verify } => {
            let v = c.verify().await?;
            if json {
                return print_json(&v);
            }
            if v["ok"] == true {
                println!("ok: {} events, every signature and hash link checks out", v["events"]);
            } else {
                bail!("log fails verification: {}", v["problem"].as_str().unwrap_or("unknown problem"));
            }
        }
        Cmd::Tag { cmd } => {
            let (add, rm) = match cmd {
                TagCmd::Add { tags } => (tags, vec![]),
                TagCmd::Rm { tags } => (vec![], tags),
            };
            let r = c.tags(&add, &rm).await?;
            if json {
                return print_json(&r);
            }
            let tags: Vec<_> = r["tags"].as_array().map(|a| a.iter().filter_map(|t| t.as_str()).collect()).unwrap_or_default();
            println!("tags: {}", if tags.is_empty() { "none".to_string() } else { tags.join(", ") });
        }
        Cmd::Remove { machine } => {
            let r = c.remove_machine(&machine).await?;
            if json {
                return print_json(&r);
            }
            println!("Removed {} from the fleet.", r["removed"].as_str().unwrap_or(&machine));
        }
        Cmd::Discover => {
            let r = c.discover().await?;
            if json {
                return print_json(&r);
            }
            let list = r["daemons"].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                println!("No other Wheelhouse daemons answered on {}.", r["network"].as_str().unwrap_or("the network"));
            }
            for d in list {
                println!("{:<16} {:<22} {}", d["name"].as_str().unwrap_or(""), d["addr"].as_str().unwrap_or(""), if d["in_fleet"] == true { "in a fleet" } else { "not in a fleet" });
            }
        }
        Cmd::Install => service::install(&home)?,
        Cmd::Uninstall => service::uninstall()?,
        Cmd::Restart => service::restart()?,
    }
    Ok(())
}
