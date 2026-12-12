//! `wheelhouse`: everything the desktop app does, from the terminal.

mod agents;
mod chat;
mod config;
mod ops;
mod dash;
mod fmt;
mod mcp;
mod memory;
mod service;
mod setup;
mod tasks;
mod upgrade;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use serde_json::json;
use wh_client::{Client, Identity};
use wh_core::api::{Handoff, Job, Task};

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
    /// Make this machine forget its fleet: its copy of the log is deleted and
    /// it gets a new identity, so it can join a fleet again. For a machine
    /// that was removed, or one moving to another fleet.
    Reset,
    /// Install this machine's build of Wheelhouse on the other machines and restart their daemons.
    /// With no names, every other machine that is up.
    UpdateFleet { machines: Vec<String> },
    /// Write a copy of the fleet's log to a file. The copy is not encrypted.
    Backup {
        /// The folder to write in. Default: the backups folder in this machine's data directory.
        dir: Option<String>,
    },
    /// Add back the entries of a backup file that this machine is missing.
    /// Each entry is checked as if it arrived from another machine.
    Restore { file: String },
    /// Find Wheelhouse daemons on the private network.
    Discover,
    /// Your computers on the private network: which are in the fleet, which
    /// run Wheelhouse and could be added, and which do not run it.
    Network,
    /// Work with the task board.
    Task {
        #[command(subcommand)]
        cmd: TaskCmd,
    },
    /// Move a session, and the task it holds, to another machine.
    Send {
        /// A task id (T-...) or a session id.
        what: String,
        #[arg(long)]
        to: String,
        /// Use this handoff note instead of asking the agent for one.
        #[arg(long)]
        note: Option<String>,
    },
    /// Handoff notes and history.
    Handoff {
        #[command(subcommand)]
        cmd: HandoffCmd,
    },
    /// Store a credential for an outside tracker in this machine's keystore.
    /// The secret is read from standard input.
    Provider {
        #[command(subcommand)]
        cmd: ProviderCmd,
    },
    /// Talk with agents and read what they say.
    Chat {
        #[command(subcommand)]
        cmd: ChatCmd,
    },
    /// Standing work a machine does when it has nothing else to do.
    Queue {
        #[command(subcommand)]
        cmd: QueueCmd,
    },
    /// Recurring jobs on a machine's schedule.
    Schedule {
        #[command(subcommand)]
        cmd: ScheduleCmd,
    },
    /// For the session running a job.
    Job {
        #[command(subcommand)]
        cmd: JobCmd,
    },
    /// Run by an agent's hooks to show it new messages. Reads the hook's input on standard input.
    Hook,
    /// Run by Claude Code for its status line: reports limits to the daemon, then shows your own status line
    Statusline,
    /// What needs your attention across the fleet
    Alerts {
        /// Also show alerts that ended in the last day
        #[arg(long)]
        all: bool,
        #[command(subcommand)]
        cmd: Option<AlertsCmd>,
    },
    /// Permission requests from agents that are waiting for you
    Approvals {
        /// Also show answered requests
        #[arg(long)]
        all: bool,
    },
    /// Allow what an agent asked permission for. Only you can do this
    Approve {
        id: String,
        /// Also stop asking about routine work inside the repository for the rest of the task (tier 1 only)
        #[arg(long)]
        rest_of_task: bool,
    },
    /// Refuse what an agent asked permission for
    Deny { id: String },
    /// What happened across the fleet, in order: sessions, commands, files, commits, tasks, handoffs, chat, alerts
    Timeline {
        #[arg(long)]
        machine: Option<String>,
        /// A session's short name
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        repo: Option<String>,
        /// session, command, file, commit, task, handoff, chat, job, alert, approval or fleet
        #[arg(long)]
        category: Option<String>,
        /// Only the last N hours
        #[arg(long)]
        hours: Option<f64>,
        #[arg(long, default_value_t = 60)]
        limit: usize,
        /// Words to look for
        search: Option<String>,
    },
    /// Where machines' skills, hooks, commands, MCP servers, settings and versions differ
    Drift {
        /// Also list items that are the same everywhere
        #[arg(long)]
        all: bool,
        #[command(subcommand)]
        cmd: Option<DriftCmd>,
    },
    /// Which credentials exist on which machine. Values are never shown.
    Keys {
        /// Only this kind: env, dotenv, login, ssh or cloud
        #[arg(long)]
        kind: Option<String>,
        #[command(subcommand)]
        cmd: Option<KeysCmd>,
    },
    /// Dev servers that sessions are running, and the links that share them
    Preview {
        #[command(subcommand)]
        cmd: Option<PreviewCmd>,
    },
    /// Shared memory: notes every agent on every machine is shown, once you approve them
    Memory {
        #[command(subcommand)]
        cmd: Option<MemoryCmd>,
    },
    /// Where each machine asks you to confirm that it is you (Touch ID or password)
    Confirm {
        #[command(subcommand)]
        cmd: Option<ConfirmCmd>,
    },
    /// The phone channel for alerts
    Notify {
        #[command(subcommand)]
        cmd: NotifyCmd,
    },
    /// Tokens used, estimated cost, and how much of each account's limit is left
    Usage {
        /// How many days to total
        #[arg(long, default_value_t = 7)]
        days: u32,
    },
    /// Serve the fleet's tools to an agent over MCP. Agents start this themselves.
    Mcp,
    /// Connect Claude Code and Codex on this machine to Wheelhouse.
    Agents {
        #[command(subcommand)]
        cmd: AgentsCmd,
    },
    /// Check what this machine still needs and walk through it: the daemon, the private network, a fleet, your agents.
    Setup {
        /// Only report; ask nothing and change nothing
        #[arg(long)]
        check: bool,
    },
    /// Start the daemon at login and keep it running.
    Install,
    /// Move this machine to the latest release: download it, check it, replace the programs and restart the daemon.
    Upgrade {
        /// Only say whether a newer release exists
        #[arg(long)]
        check: bool,
        /// A release to install instead of the latest, such as v0.1.0
        #[arg(long)]
        version: Option<String>,
    },
    /// Stop the daemon and stop starting it at login. Data is kept.
    Uninstall,
    /// Restart the daemon.
    Restart,
}

#[derive(Subcommand)]
enum AlertsCmd {
    /// Mark an alert as seen: its key, or "all"
    Ack { key: String },
}

#[derive(Subcommand)]
enum DriftCmd {
    /// Show what differs between two machines' copies of an item
    Diff { item: String, a: String, b: String },
    /// Copy one machine's version of an item over the others'. Only the human can.
    Copy {
        item: String,
        #[arg(long)]
        from: String,
        /// Machines to copy to; default is every other machine that is online
        #[arg(long)]
        to: Vec<String>,
    },
    /// Mark a machine's copy as the standard, or "none" to clear
    Standard { item: String, machine: String },
    /// Keep an item identical on every machine, or stop: add or remove
    Profile { action: String, item: String },
}

#[derive(Subcommand)]
enum KeysCmd {
    /// Copy one credential straight from one machine to another. Only the human can.
    Copy {
        name: String,
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        /// Where it is, when the name exists in more than one place (as listed under WHERE)
        #[arg(long = "where")]
        location: Option<String>,
    },
}

#[derive(Subcommand)]
enum PreviewCmd {
    /// Share a port a session is listening on
    Share {
        port: u16,
        /// The machine the server runs on; default is this one
        #[arg(long)]
        machine: Option<String>,
        /// An internet link for other people. Only the human can. Ends after 24 hours unless --hours says otherwise.
        #[arg(long)]
        public: bool,
        #[arg(long)]
        hours: Option<f64>,
        /// Ask for a password, read from standard input
        #[arg(long)]
        password: bool,
    },
    /// End a link
    Revoke { id: String },
}

#[derive(Subcommand)]
enum MemoryCmd {
    /// Add a note. From you it is shared at once; from an agent it waits for your review
    Add {
        text: String,
        /// The note is about this repository only
        #[arg(long)]
        repo: Option<String>,
        /// The note is about this machine only
        #[arg(long)]
        machine: Option<String>,
    },
    /// Notes agents have proposed that wait for your review
    Queue,
    /// Share a proposed note with every agent, optionally with better words
    Approve {
        id: String,
        #[arg(long)]
        text: Option<String>,
    },
    /// Turn a proposed note down
    Reject { id: String },
    /// Change a note's words or what it is about
    Edit {
        id: String,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        machine: Option<String>,
        /// Make it apply everywhere
        #[arg(long)]
        global: bool,
    },
    /// Remove a note from every machine
    Delete { id: String },
    /// The shared notes that match some words
    Search { words: Vec<String> },
}

#[derive(Subcommand)]
enum ConfirmCmd {
    /// Ask on this machine for a machine that has no screen in use. Run it where you sit
    Here {
        /// The machine without a screen
        #[arg(long = "for")]
        machine: String,
    },
    /// Have a machine ask on its own screen again
    Own {
        #[arg(long = "for")]
        machine: String,
    },
}

#[derive(Subcommand)]
enum NotifyCmd {
    /// Send a test message to the phone channel in this machine's config
    Test,
    /// Store Pushover's application token and user key, read from standard input, one per line
    Pushover,
}

#[derive(Subcommand)]
enum TaskCmd {
    /// List open tasks.
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        machine: Option<String>,
        /// Only tasks this session holds.
        #[arg(long)]
        mine: bool,
        /// Only ready tasks this machine can take.
        #[arg(long)]
        available: bool,
        /// Include finished tasks.
        #[arg(long)]
        all: bool,
    },
    /// Show one task with its description, links and comments.
    Get { id: String },
    /// Create a task from a title, or from a ticket URL with --url.
    Create {
        title: Option<String>,
        #[arg(short, long)]
        description: Option<String>,
        /// Default: the repository of the current directory.
        #[arg(long)]
        repo: Option<String>,
        /// 0 urgent, 1 high, 2 normal, 3 low.
        #[arg(short, long)]
        priority: Option<u8>,
        /// A role tag a machine needs to take it (repeatable).
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        parent: Option<String>,
        /// Put it in the backlog instead of ready.
        #[arg(long)]
        backlog: bool,
        /// A GitHub, Linear, Jira, GitLab or Sentry URL, or any link.
        #[arg(long)]
        url: Option<String>,
        /// If the machine working on it goes offline, let another machine pick it up without asking.
        #[arg(long)]
        auto_reassign: bool,
        /// The day it is due, as YYYY-MM-DD.
        #[arg(long)]
        due: Option<String>,
        /// A task that must be done first. Repeat for several.
        #[arg(long)]
        after: Vec<String>,
    },
    Claim { id: String },
    Release { id: String },
    /// Finish a task with a summary of what was done.
    Complete {
        id: String,
        #[arg(short = 'm', long, default_value = "")]
        summary: String,
        #[arg(long)]
        failed: bool,
    },
    Comment { id: String, body: String },
    /// Change fields. Status: backlog, ready, in_progress, needs_review, done, failed.
    Update {
        id: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(short, long)]
        description: Option<String>,
        #[arg(long)]
        repo: Option<String>,
        #[arg(short, long)]
        priority: Option<u8>,
        #[arg(long)]
        parent: Option<String>,
        /// Whether another machine may pick it up if its machine goes offline: true or false.
        #[arg(long)]
        auto_reassign: Option<bool>,
        /// The day it is due, as YYYY-MM-DD; "" clears it.
        #[arg(long)]
        due: Option<String>,
        /// A task that must be done first. Repeat for several; "" clears them.
        #[arg(long)]
        after: Vec<String>,
    },
    /// Delete a task. Only the human can.
    Delete { id: String },
    /// Outside tickets and links.
    Link {
        #[command(subcommand)]
        cmd: LinkCmd,
    },
}

#[derive(Subcommand)]
enum LinkCmd {
    Add { id: String, url: String },
    /// Print the full description and comments of a task's outside ticket.
    Fetch { id: String, url: Option<String> },
}

#[derive(Subcommand)]
enum HandoffCmd {
    /// Deliver the handoff note an agent was asked for.
    Note { note: String },
    /// Recent handoffs.
    List,
}

#[derive(Subcommand)]
enum ProviderCmd {
    /// linear, jira (as email:token), gitlab, or sentry.
    Set { name: String },
}

#[derive(Subcommand)]
enum AgentsCmd {
    /// Register the tools with Claude Code and Codex and install the skill.
    Install,
    Uninstall,
}

#[derive(Subcommand)]
enum ChatCmd {
    /// Post a message. With no --to it goes to the fleet room.
    Post {
        body: String,
        /// "human", a machine name, a session's short name, or a task id (repeatable).
        #[arg(long)]
        to: Vec<String>,
        /// "fleet" or a task id.
        #[arg(long)]
        room: Option<String>,
    },
    /// Read a room: "fleet" (default), a task id, or a session's short name.
    Read {
        room: Option<String>,
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
    /// Messages addressed to you that you have not seen.
    Unread {
        /// Leave them unread.
        #[arg(long)]
        peek: bool,
    },
    /// Every room, with what is new.
    Rooms,
}

#[derive(clap::Args)]
struct JobSpec {
    /// What the agent should do.
    instructions: String,
    /// Repository name.
    #[arg(long)]
    repo: String,
    #[arg(long)]
    name: Option<String>,
    /// Stop the run when it has used this many tokens.
    #[arg(long, default_value_t = 200_000)]
    budget: u64,
    #[arg(long, default_value = "claude-code")]
    agent: String,
}

#[derive(Subcommand)]
enum QueueCmd {
    /// Add work for idle machines.
    Add {
        #[command(flatten)]
        spec: JobSpec,
        /// A machine allowed to run it (repeatable). Default: any.
        #[arg(long = "machine")]
        machines: Vec<String>,
        /// Least hours between runs.
        #[arg(long, default_value_t = 24.0)]
        every_hours: f64,
    },
    List,
    /// Run an entry now, on a named machine or whichever takes it first.
    Run {
        id: String,
        #[arg(long)]
        on: Option<String>,
    },
    Rm { id: String },
}

#[derive(Subcommand)]
enum ScheduleCmd {
    /// Add a recurring job to one machine's schedule.
    Add {
        #[command(flatten)]
        spec: JobSpec,
        /// The machine it runs on.
        #[arg(long)]
        on: String,
        /// "every 6h", "daily 07:30", "weekdays 07:30", or "mon,thu 07:30" (the machine's local time).
        #[arg(long)]
        when: String,
    },
    List {
        #[arg(long)]
        machine: Option<String>,
    },
    /// Run a job now. With --on, on another machine: use this for a missed run.
    Run {
        id: String,
        #[arg(long)]
        on: Option<String>,
    },
    Rm { id: String },
}

#[derive(Subcommand)]
enum JobCmd {
    /// Report the result of the job this session is running.
    Report { result: String },
}

#[derive(Subcommand)]
enum LogCmd {
    /// Fingerprint of the log. Equal on two machines exactly when their logs are identical.
    Digest,
    /// Re-check every signature and hash link held on this machine.
    Verify,
    /// Look for strings, read from standard input, anywhere in the log and shared state. For checking with planted test values that no secret was recorded.
    Scan,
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

/// Join a fleet with a pairing code, finding the machine that issued it on
/// the private network when no address is given.
pub(crate) async fn join(c: &Client, args: &[String]) -> Result<serde_json::Value> {
    let (addr, code) = match args {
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
        _ => bail!("give a pairing code, or an address and a code"),
    };
    Ok(c.join(&addr, &code).await?)
}

async fn run(cli: Cli) -> Result<()> {
    let home = cli.home.unwrap_or_else(wh_core::paths::home);
    // Inside an agent's session, act as that session; otherwise as the human.
    let c = Client::new(&home).acting_as(Identity::detect());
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
            let addr = args.first().cloned().unwrap_or_default();
            let r = join(&c, &args).await?;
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
        Cmd::Log { cmd: LogCmd::Scan } => config::log_scan(&c).await?,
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
        Cmd::UpdateFleet { machines } => {
            let rows: Vec<serde_json::Value> = c.post("/v1/update", &json!({"machines": machines})).await?;
            if json {
                return print_json(&rows);
            }
            for r in &rows {
                println!("{} {}: {}", if r["ok"] == true { "✓" } else { "✕" }, r["name"].as_str().unwrap_or(""), r["detail"].as_str().unwrap_or(""));
            }
            if rows.is_empty() {
                println!("There is no other machine to update.");
            }
        }
        Cmd::Backup { dir } => {
            let dir = dir.map(|d| std::path::absolute(&d).map(|p| p.display().to_string()).unwrap_or(d)).unwrap_or_default();
            let v: serde_json::Value = c.post("/v1/backups", &json!({"path": dir})).await?;
            if json {
                return print_json(&v);
            }
            println!("Wrote {} entries of {} to {}", v["events"], v["fleet_name"].as_str().unwrap_or(""), v["path"].as_str().unwrap_or(""));
            println!("The file is not encrypted. It holds task, chat and memory text, and no secret values.");
        }
        Cmd::Restore { file } => {
            let file = std::path::absolute(&file).map(|p| p.display().to_string()).unwrap_or(file);
            let v: serde_json::Value = c.post("/v1/backups/restore", &json!({"path": file})).await?;
            if json {
                return print_json(&v);
            }
            println!("Read {} entries; {} were missing here and have been added.", v["read"], v["added"]);
            for r in v["rejected"].as_array().into_iter().flatten() {
                println!("  refused: {}", r.as_str().unwrap_or(""));
            }
        }
        Cmd::Reset => {
            c.reset().await?;
            println!("This machine has forgotten its fleet and is restarting with a new identity.");
            println!("Join again with `wheelhouse join <code>`, or start a fleet with `wheelhouse init`.");
            println!("If another machine still lists this one, remove it there.");
        }
        Cmd::Network => {
            let v = c.network().await?;
            if json {
                return print_json(&v);
            }
            if !v.error.is_empty() {
                bail!("cannot read the private network: {}", v.error);
            }
            if v.hosts.is_empty() {
                println!("No other computers of yours are on the private network ({}).", v.network);
            }
            let w = v.hosts.iter().map(|h| h.host.len()).max().unwrap_or(0).max(8);
            for h in &v.hosts {
                let what = match h.state.as_str() {
                    "member" if h.online => "in this fleet".to_string(),
                    "member" => "in this fleet, off or asleep".to_string(),
                    "ready" => format!("can be added: runs Wheelhouse {}, in no fleet", h.version),
                    "other_fleet" if h.fleet_name.is_empty() => format!("runs Wheelhouse {}, in another fleet", h.version),
                    "other_fleet" => format!("runs Wheelhouse {}, in the fleet \"{}\"", h.version, h.fleet_name),
                    "removed" => "was removed from this fleet".to_string(),
                    "none" => "no Wheelhouse".to_string(),
                    _ => "off or asleep".to_string(),
                };
                println!("{:<w$}  {}", h.host, what);
            }
            for name in &v.missing {
                println!("{name:<w$}  in this fleet, but no longer on the private network");
            }
            if let Some(h) = v.hosts.iter().find(|h| h.state == "ready") {
                println!("\nTo add {}: run `wheelhouse pair` here, then `wheelhouse join <code>` on {}.", h.host, h.host);
            }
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
        Cmd::Task { cmd } => task(&c, cmd, json).await?,
        Cmd::Send { what, to, note } => {
            let h = tasks::send(&c, &what, &to, note, |step| eprintln!("  {step}")).await?;
            if json {
                return print_json(&h);
            }
            println!("Sent to {}. The new session is working in {}", h.to, h.worktree);
        }
        Cmd::Handoff { cmd: HandoffCmd::Note { note } } => {
            let _: serde_json::Value = c.post("/v1/handoff/note", &json!({"note": note})).await?;
            println!("note received; stop working now");
        }
        Cmd::Handoff { cmd: HandoffCmd::List } => {
            let list: Vec<Handoff> = c.get("/v1/handoffs").await?;
            if json {
                return print_json(&list);
            }
            if list.is_empty() {
                println!("No handoffs yet.");
            }
            for h in list.iter().take(20) {
                println!("{}", tasks::handoff_line(h));
            }
        }
        Cmd::Provider { cmd: ProviderCmd::Set { name } } => {
            let mut secret = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut secret)?;
            let _: serde_json::Value = c.post(&format!("/v1/providers/{}", tasks::enc(&name)), &json!({"secret": secret.trim()})).await?;
            println!("Stored the {name} credential in this machine's keystore.");
        }
        Cmd::Chat { cmd } => match cmd {
            ChatCmd::Post { body, to, room } => {
                let m = chat::post(&c, to, room, &body).await?;
                if json {
                    return print_json(&m);
                }
                println!("posted to {}{}", m.room, if m.to_names.is_empty() { String::new() } else { format!(" for {}", m.to_names.join(", ")) });
            }
            ChatCmd::Read { room, limit } => {
                let list = chat::read(&c, room.as_deref().unwrap_or("fleet"), limit).await?;
                if json {
                    return print_json(&list);
                }
                if list.is_empty() {
                    println!("No messages.");
                }
                list.iter().for_each(|m| println!("{}", chat::line(m)));
            }
            ChatCmd::Unread { peek } => {
                let (text, list) = chat::unread(&c, peek).await?;
                if json {
                    return print_json(&list);
                }
                match (list.is_empty(), c.identity().is_some()) {
                    (true, _) => println!("Nothing unread."),
                    (false, true) => println!("{text}"),
                    (false, false) => list.iter().for_each(|m| println!("{} [{}]", chat::line(m), m.room)),
                }
            }
            ChatCmd::Rooms => {
                let rooms: Vec<wh_core::api::ChatRoom> = c.get("/v1/chat/rooms").await?;
                if json {
                    return print_json(&rooms);
                }
                rooms.iter().for_each(|r| println!("{}", chat::room_line(r, wh_core::now_ms())));
            }
        },
        Cmd::Queue { cmd } => match cmd {
            QueueCmd::Add { spec, machines, every_hours } => {
                let j: Job = c.post("/v1/jobs", &json!({"kind": "idle", "name": spec.name, "repo": spec.repo, "instructions": spec.instructions, "agent": spec.agent, "machines": machines, "budget_tokens": spec.budget, "min_interval_s": (every_hours * 3600.0) as u64})).await?;
                show_job(&j, json)?
            }
            QueueCmd::List => list_jobs(&c, "idle", None, json).await?,
            QueueCmd::Run { id, on } => show_job(&c.post(&format!("/v1/jobs/{}/run", tasks::enc(&id)), &json!({"machine": on})).await?, json)?,
            QueueCmd::Rm { id } => remove_job(&c, &id).await?,
        },
        Cmd::Schedule { cmd } => match cmd {
            ScheduleCmd::Add { spec, on, when } => {
                let j: Job = c.post("/v1/jobs", &json!({"kind": "schedule", "name": spec.name, "repo": spec.repo, "instructions": spec.instructions, "agent": spec.agent, "machines": [on], "budget_tokens": spec.budget, "when": when})).await?;
                show_job(&j, json)?
            }
            ScheduleCmd::List { machine } => list_jobs(&c, "schedule", machine, json).await?,
            ScheduleCmd::Run { id, on } => show_job(&c.post(&format!("/v1/jobs/{}/run", tasks::enc(&id)), &json!({"machine": on})).await?, json)?,
            ScheduleCmd::Rm { id } => remove_job(&c, &id).await?,
        },
        Cmd::Job { cmd: JobCmd::Report { result } } => {
            let _: serde_json::Value = c.post("/v1/jobs/report", &json!({"result": result})).await?;
            println!("report received; stop now");
        }
        Cmd::Hook => chat::hook(&c).await,
        Cmd::Statusline => ops::statusline(&c).await,
        Cmd::Usage { days } => ops::usage(&c, days, json).await?,
        Cmd::Alerts { cmd: Some(AlertsCmd::Ack { key }), .. } => ops::alert_ack(&c, &key).await?,
        Cmd::Alerts { all, cmd: None } => ops::alerts(&c, all, json).await?,
        Cmd::Approvals { all } => ops::approvals(&c, all, json).await?,
        Cmd::Approve { id, rest_of_task } => ops::approve(&c, &id, if rest_of_task { "allow_task" } else { "allow" }).await?,
        Cmd::Deny { id } => ops::approve(&c, &id, "deny").await?,
        Cmd::Timeline { machine, session, task, repo, category, hours, limit, search } => ops::timeline(&c, ops::TimelineArgs { machine, session, task, repo, category, search, hours, limit }, json).await?,
        Cmd::Drift { all, cmd: None } => config::drift(&c, all, json).await?,
        Cmd::Drift { cmd: Some(DriftCmd::Diff { item, a, b }), .. } => config::drift_diff(&c, &item, &a, &b).await?,
        Cmd::Drift { cmd: Some(DriftCmd::Copy { item, from, to }), .. } => config::drift_copy(&c, &item, &from, to).await?,
        Cmd::Drift { cmd: Some(DriftCmd::Standard { item, machine }), .. } => config::drift_standard(&c, &item, &machine).await?,
        Cmd::Drift { cmd: Some(DriftCmd::Profile { action, item }), .. } => config::drift_profile(&c, &item, action != "remove").await?,
        Cmd::Keys { kind, cmd: None } => config::keys(&c, kind, json).await?,
        Cmd::Keys { cmd: Some(KeysCmd::Copy { name, from, to, location }), .. } => config::key_copy(&c, &name, location, &from, &to).await?,
        Cmd::Preview { cmd: None } => config::ports(&c, json).await?,
        Cmd::Preview { cmd: Some(PreviewCmd::Share { port, machine, public, hours, password }) } => config::preview_share(&c, machine, port, public, hours, password).await?,
        Cmd::Preview { cmd: Some(PreviewCmd::Revoke { id }) } => config::preview_revoke(&c, &id).await?,
        Cmd::Memory { cmd: None } => memory::list(&c, "all", json).await?,
        Cmd::Memory { cmd: Some(MemoryCmd::Queue) } => memory::list(&c, "held", json).await?,
        Cmd::Memory { cmd: Some(MemoryCmd::Add { text, repo, machine }) } => memory::add(&c, &text, repo, machine).await?,
        Cmd::Memory { cmd: Some(MemoryCmd::Approve { id, text }) } => memory::approve(&c, &id, text).await?,
        Cmd::Memory { cmd: Some(MemoryCmd::Reject { id }) } => memory::reject(&c, &id).await?,
        Cmd::Memory { cmd: Some(MemoryCmd::Edit { id, text, repo, machine, global }) } => memory::edit(&c, &id, text, repo, machine, global).await?,
        Cmd::Memory { cmd: Some(MemoryCmd::Delete { id }) } => memory::delete(&c, &id).await?,
        Cmd::Memory { cmd: Some(MemoryCmd::Search { words }) } => {
            let (_, list) = memory::search(&c, &words.join(" "), 20).await?;
            if list.is_empty() {
                println!("no shared memory matches");
            }
            for m in &list {
                println!("{}", memory::line(m));
            }
        }
        Cmd::Confirm { cmd: None } => config::confirm(&c, None).await?,
        Cmd::Confirm { cmd: Some(ConfirmCmd::Here { machine }) } => config::confirm(&c, Some((machine, true))).await?,
        Cmd::Confirm { cmd: Some(ConfirmCmd::Own { machine }) } => config::confirm(&c, Some((machine, false))).await?,
        Cmd::Notify { cmd: NotifyCmd::Test } => ops::notify_test(&c).await?,
        Cmd::Notify { cmd: NotifyCmd::Pushover } => ops::notify_pushover(&c).await?,
        Cmd::Mcp => mcp::serve(c).await?,
        Cmd::Agents { cmd: AgentsCmd::Install } => agents::install()?,
        Cmd::Agents { cmd: AgentsCmd::Uninstall } => agents::uninstall()?,
        Cmd::Setup { check } => setup::run(&c, &home, check, json).await?,
        Cmd::Install => service::install(&home)?,
        Cmd::Upgrade { check, version } => upgrade::run(check, version)?,
        Cmd::Uninstall => service::uninstall()?,
        Cmd::Restart => service::restart()?,
    }
    Ok(())
}

async fn task(c: &Client, cmd: TaskCmd, json: bool) -> Result<()> {
    let show = |t: Task, names: std::collections::HashMap<String, String>, full: bool| -> Result<()> {
        if json {
            return print_json(&t);
        }
        println!("{}", if full { tasks::detail(&t, &names) } else { tasks::line(&t, &names) });
        Ok(())
    };
    let names = tasks::machine_names(c).await;
    match cmd {
        TaskCmd::List { status, repo, machine, mine, available, all } => {
            let flag = |b: bool| if b { "true".to_string() } else { String::new() };
            let list = tasks::list(c, &[("status", status.unwrap_or_default()), ("repo", repo.unwrap_or_default()), ("machine", machine.unwrap_or_default()), ("mine", flag(mine)), ("available", flag(available)), ("all", flag(all))]).await?;
            if json {
                return print_json(&list);
            }
            if list.is_empty() {
                println!("No tasks.");
            }
            for t in &list {
                println!("{}", tasks::line(t, &names));
            }
        }
        TaskCmd::Get { id } => show(c.get(&format!("/v1/tasks/{}", tasks::enc(&id))).await?, names, true)?,
        TaskCmd::Create { title, description, repo, priority, tags, parent, backlog, url, auto_reassign, due, after } => {
            if title.is_none() && url.is_none() {
                bail!("give a title, or --url to create the task from a ticket");
            }
            let body = json!({
                "title": title.unwrap_or_default(), "description": description, "repo": repo.unwrap_or_else(tasks::current_repo),
                "priority": priority, "tags": if tags.is_empty() { None } else { Some(tags) }, "parent": parent,
                "status": if backlog { Some("backlog") } else { None }, "url": url, "auto_reassign": if auto_reassign { Some(true) } else { None },
                "due": due, "after": if after.is_empty() { None } else { Some(after) },
            });
            show(c.post("/v1/tasks", &body).await?, names, false)?
        }
        TaskCmd::Claim { id } => show(tasks::act(c, &id, "claim", json!({})).await?, names, true)?,
        TaskCmd::Release { id } => show(tasks::act(c, &id, "release", json!({})).await?, names, false)?,
        TaskCmd::Complete { id, summary, failed } => show(tasks::act(c, &id, "complete", json!({"summary": summary, "failed": failed})).await?, names, false)?,
        TaskCmd::Comment { id, body } => show(tasks::act(c, &id, "comment", json!({"body": body})).await?, names, false)?,
        TaskCmd::Update { id, status, title, description, repo, priority, parent, auto_reassign, due, after } => {
            show(tasks::act(c, &id, "update", json!({"status": status, "title": title, "description": description, "repo": repo, "priority": priority, "parent": parent, "auto_reassign": auto_reassign, "due": due, "after": if after.is_empty() { None } else { Some(after) }})).await?, names, false)?
        }
        TaskCmd::Delete { id } => {
            let _: serde_json::Value = c.delete(&format!("/v1/tasks/{}", tasks::enc(&id))).await?;
            println!("Deleted {id}.");
        }
        TaskCmd::Link { cmd: LinkCmd::Add { id, url } } => show(tasks::act(c, &id, "links", json!({"url": url})).await?, names, true)?,
        TaskCmd::Link { cmd: LinkCmd::Fetch { id, url } } => {
            let v: serde_json::Value = c.post(&format!("/v1/tasks/{}/links/fetch", tasks::enc(&id)), &json!({"url": url})).await?;
            println!("{}", v["text"].as_str().unwrap_or_default());
        }
    }
    Ok(())
}

fn show_job(j: &Job, json: bool) -> Result<()> {
    if json {
        return print_json(j);
    }
    println!("{}", chat::job_line(j, wh_core::now_ms()));
    Ok(())
}

async fn list_jobs(c: &Client, kind: &str, machine: Option<String>, json: bool) -> Result<()> {
    let want = machine.map(|m| m.to_lowercase());
    let list: Vec<Job> = c.get::<Vec<Job>>("/v1/jobs").await?.into_iter().filter(|j| j.kind == kind && want.as_ref().is_none_or(|m| j.machine_names.iter().any(|n| n.to_lowercase() == *m))).collect();
    if json {
        return print_json(&list);
    }
    if list.is_empty() {
        println!("Nothing {}.", if kind == "idle" { "in the idle queue" } else { "scheduled" });
    }
    for j in &list {
        println!("{}", chat::job_line(j, wh_core::now_ms()));
        if let Some(r) = j.runs.first().filter(|r| !r.result.is_empty()) {
            println!("    last result: {}", fmt::clip(&r.result.replace('\n', " "), 200));
        }
    }
    Ok(())
}

async fn remove_job(c: &Client, id: &str) -> Result<()> {
    let _: serde_json::Value = c.delete(&format!("/v1/jobs/{}", tasks::enc(id))).await?;
    println!("Removed {id}.");
    Ok(())
}
