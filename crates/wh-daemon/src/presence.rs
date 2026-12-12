//! Telling the human from a program.
//!
//! Every program on this machine runs as the same user, agents included, so
//! nothing a client sends can prove a person is behind it. Two things can:
//!
//! 1. The daemon looks at the process on the other end of its socket and at
//!    that process's ancestors. A call that descends from an agent is that
//!    agent's, whatever the call itself claims.
//! 2. For an action only the human may take, the daemon asks the system to
//!    confirm that a person is present (Touch ID, Apple Watch or the login
//!    password). The question appears on this machine's screen and names
//!    the action, so a program cannot answer it and a person can see what is
//!    being asked.
//!
//! The desktop app is asked once per run, since a window is clicked by a
//! person; the most sensitive actions ask every time, wherever they come from.

use crate::tasks::Caller;
use crate::Daemon;
use anyhow::{bail, Result};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// The program on the other end of the local socket.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Peer {
    pub pid: u32,
    /// When the process started, so a reused process id is not mistaken for it.
    pub start: u64,
    /// The file name of its executable.
    pub name: String,
}

impl Peer {
    pub(crate) fn header(&self) -> String {
        format!("{}:{}:{}", self.pid, self.start, self.name)
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        let mut it = s.splitn(3, ':');
        Some(Self {
            pid: it.next()?.parse().ok()?,
            start: it.next()?.parse().ok()?,
            name: it.next()?.to_string(),
        })
    }

    fn is_app(&self) -> bool {
        self.name == "wheelhouse-control"
    }
}

/// What the daemon learnt about a calling process.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub peer: Option<Peer>,
    /// The agent this call descends from: its type and process id.
    pub agent: Option<(String, u32)>,
}

/// One process: its parent, the first word of its command line, and its executable.
pub(crate) struct Proc {
    pub parent: u32,
    pub argv0: String,
    /// The whole command line, for an agent that is a script run by an interpreter.
    pub cmd: Vec<String>,
    pub exe: String,
    pub start: u64,
}

fn lookup(pid: u32) -> Option<Proc> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new().ok()?;
    let p = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[p]),
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );
    let pr = sys.process(p)?;
    let exe = pr
        .exe()
        .and_then(|e| e.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| pr.name().to_string_lossy().to_string());
    Some(Proc {
        parent: pr.parent().map(|x| x.as_u32()).unwrap_or(0),
        argv0: pr
            .cmd()
            .first()
            .map(|a| a.to_string_lossy().to_string())
            .unwrap_or_default(),
        cmd: pr.cmd().iter().map(|a| a.to_string_lossy().to_string()).collect(),
        exe,
        start: pr.start_time(),
    })
}

/// Walk from a process up through its ancestors, looking for an agent.
pub(crate) fn see_with(pid: u32, lookup: impl Fn(u32) -> Option<Proc>) -> Seen {
    let mut seen = Seen::default();
    let mut at = pid;
    for depth in 0..24 {
        let Some(p) = lookup(at) else { break };
        if depth == 0 {
            seen.peer = Some(Peer {
                pid,
                start: p.start,
                name: p.exe.clone(),
            });
        }
        if let Some(agent) = wh_core::agent_type(&p.argv0).or_else(|| wh_core::agent_type(&p.exe)).or_else(|| wh_core::agent_of_command(&p.cmd)) {
            seen.agent = Some((agent.to_string(), at));
            break;
        }
        if p.parent <= 1 {
            break;
        }
        at = p.parent;
    }
    seen
}

pub(crate) fn see(pid: u32) -> Seen {
    see_with(pid, lookup)
}

/// Asks whoever is at this machine to confirm an action.
pub trait Presence: Send + Sync {
    /// `reason` finishes the sentence "wheelhoused is trying to …". Blocks until answered.
    fn confirm(&self, reason: &str) -> Result<bool>;
}

/// Where the system cannot ask (neither macOS nor Linux): no question is put.
pub struct Unasked;

impl Presence for Unasked {
    fn confirm(&self, _reason: &str) -> Result<bool> {
        Ok(true)
    }
}

#[cfg(target_os = "macos")]
pub struct SystemPrompt;

#[cfg(target_os = "macos")]
impl Presence for SystemPrompt {
    fn confirm(&self, reason: &str) -> Result<bool> {
        use block2::RcBlock;
        use objc2::runtime::Bool;
        use objc2_foundation::{NSError, NSString};
        use objc2_local_authentication::{LAContext, LAPolicy};
        // Touch ID or a paired watch where there is one, the login password otherwise.
        let policy = LAPolicy::DeviceOwnerAuthentication;
        let ctx = unsafe { LAContext::new() };
        if let Err(e) = unsafe { ctx.canEvaluatePolicy_error(policy) } {
            bail!(
                "this Mac cannot ask for Touch ID or a password just now ({})",
                e.localizedDescription()
            );
        }
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let reply = RcBlock::new(move |ok: Bool, _err: *mut NSError| {
            let _ = tx.send(ok.as_bool());
        });
        unsafe {
            ctx.evaluatePolicy_localizedReason_reply(policy, &NSString::from_str(reason), &reply)
        };
        match rx.recv_timeout(Duration::from_secs(120)) {
            Ok(ok) => Ok(ok),
            Err(_) => {
                unsafe { ctx.invalidate() };
                Ok(false)
            }
        }
    }
}

/// Linux has no one system question like the Mac's, so the daemon puts its
/// own: a dialog that names the action and asks for the login password, which
/// the system then checks. Knowing the password is the proof; a program can
/// raise or close the dialog, but it cannot answer it.
pub mod linux {
    use anyhow::{bail, Context, Result};
    use std::io::Write;
    use std::process::{Command, Stdio};

    /// The two things the question needs from the machine.
    pub trait Desk: Send + Sync {
        /// Show `text` and return what the person typed, or None if they closed it.
        fn ask_password(&self, text: &str) -> Result<Option<String>>;
        /// Whether `password` is this user's login password.
        fn check(&self, password: &str) -> Result<bool>;
    }

    pub const TRIES: usize = 3;

    pub fn confirm(desk: &dyn Desk, reason: &str) -> Result<bool> {
        let mut text = format!("wheelhoused is trying to {reason}.\n\nEnter your login password to allow it, or cancel to refuse.");
        for left in (0..TRIES).rev() {
            let Some(password) = desk.ask_password(&text)? else { return Ok(false) };
            if !password.is_empty() && desk.check(&password)? {
                return Ok(true);
            }
            text = format!("That password was not right ({left} more tries).\n\nwheelhoused is trying to {reason}.");
        }
        Ok(false)
    }

    pub struct System;

    fn which(names: &[&str]) -> Option<std::path::PathBuf> {
        let dirs = ["/usr/bin", "/bin", "/usr/sbin", "/sbin", "/usr/local/bin"];
        names.iter().flat_map(|n| dirs.iter().map(move |d| std::path::Path::new(d).join(n))).find(|p| p.is_file())
    }

    impl Desk for System {
        fn ask_password(&self, text: &str) -> Result<Option<String>> {
            if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
                bail!("this machine has no screen session to ask on. On a machine you sit at, run `wheelhouse confirm here <this machine>` so its questions are asked there");
            }
            // Fixed paths, so a program earlier on PATH cannot stand in for the dialog.
            let mut cmd = if let Some(z) = which(&["zenity"]) {
                let mut c = Command::new(z);
                c.args(["--entry", "--hide-text", "--title", "Wheelhouse", "--width", "460", "--text", text]);
                c
            } else if let Some(k) = which(&["kdialog"]) {
                let mut c = Command::new(k);
                c.args(["--title", "Wheelhouse", "--password", text]);
                c
            } else {
                bail!("install zenity or kdialog so Wheelhouse can ask you to confirm, or have this machine's questions asked on another machine");
            };
            let out = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output().context("showing the question")?;
            if !out.status.success() {
                return Ok(None);
            }
            Ok(Some(String::from_utf8_lossy(&out.stdout).trim_end_matches(['\n', '\r']).to_string()))
        }

        fn check(&self, password: &str) -> Result<bool> {
            // The helper pam_unix itself uses to check the calling user's own password.
            let helper = which(&["unix_chkpwd"]).context("this system has no unix_chkpwd to check a password with")?;
            let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).context("cannot tell which user this is")?;
            let mut child = Command::new(helper).args([user.as_str(), "nonull"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
            {
                let mut stdin = child.stdin.take().context("no way to hand over the password")?;
                stdin.write_all(password.as_bytes())?;
                stdin.write_all(&[0])?;
            }
            Ok(child.wait()?.success())
        }
    }

    impl super::Presence for System {
        fn confirm(&self, reason: &str) -> Result<bool> {
            confirm(self, reason)
        }
    }
}

pub(crate) fn system() -> std::sync::Arc<dyn Presence> {
    #[cfg(target_os = "macos")]
    {
        std::sync::Arc::new(SystemPrompt)
    }
    #[cfg(target_os = "linux")]
    {
        std::sync::Arc::new(linux::System)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        std::sync::Arc::new(Unasked)
    }
}

#[derive(Default)]
pub(crate) struct State {
    /// Runs of the desktop app a person has confirmed.
    unlocked: HashSet<Peer>,
    /// Recent refusals, to stop a program from asking over and over.
    refused: Vec<Instant>,
}

const REFUSALS: usize = 3;
const QUIET: Duration = Duration::from_secs(600);

impl Daemon {
    /// Only the human may do `what`. Refuses an agent session, and otherwise
    /// has the system confirm that a person is asking. `sensitive` actions
    /// are confirmed every time; others once per run of the desktop app.
    ///
    /// `what` finishes "only the human can …" and "wheelhoused is trying to …".
    pub(crate) fn human(&self, caller: &Caller, what: &str, sensitive: bool) -> Result<()> {
        if caller.session.is_some() {
            bail!("only the human can {what}");
        }
        // The daemon's own work, and a request another machine's daemon already checked.
        let Some(peer) = &caller.peer else {
            return Ok(());
        };
        let app = peer.is_app() && !sensitive;
        if app && self.presence_state.lock().unwrap().unlocked.contains(peer) {
            return Ok(());
        }
        let slow = || -> Result<()> {
            let _one_at_a_time = self.presence_ask.lock().unwrap();
            {
                let mut st = self.presence_state.lock().unwrap();
                if app && st.unlocked.contains(peer) {
                    return Ok(());
                }
                st.refused.retain(|t| t.elapsed() < QUIET);
                if st.refused.len() >= REFUSALS {
                    bail!("not confirmed: the question was refused {REFUSALS} times, so it is not asked again for ten minutes");
                }
            }
            let reason = if app { format!("let the Wheelhouse app act for you until it is closed. It asks to {what}") } else { format!("{what}, asked by {}", peer.name) };
            let ok = self.ask(&reason)?;
            let mut st = self.presence_state.lock().unwrap();
            if !ok {
                st.refused.push(Instant::now());
                bail!("not confirmed: only the human can {what}, and nobody confirmed it at {}", self.asked_at());
            }
            if app {
                st.unlocked.insert(peer.clone());
            }
            Ok(())
        };
        // The question can stay open for minutes; keep the other requests moving meanwhile.
        let multi = tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread).unwrap_or(false);
        if multi {
            tokio::task::block_in_place(slow)
        } else {
            slow()
        }
    }
}

/// A machine with no screen in use has its questions asked on another.
pub(crate) const ROUTE: &str = "presence.route";

#[derive(serde::Serialize, serde::Deserialize)]
struct Route {
    /// The machine whose questions these are.
    machine: String,
    /// The machine that asks them; empty for its own screen.
    at: String,
}

/// One machine and where the person is asked on its behalf.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct Asked {
    pub machine: String,
    pub name: String,
    pub at: String,
    pub at_name: String,
}

impl Daemon {
    /// For each machine with a route, the machine that asks its questions.
    fn presence_routes(&self) -> std::collections::HashMap<String, String> {
        let mut out = std::collections::HashMap::new();
        for ev in self.store.events_by_kind(ROUTE).unwrap_or_default() {
            if let Ok(r) = ev.payload_as::<Route>() {
                if r.at.is_empty() || r.at == r.machine {
                    out.remove(&r.machine);
                } else {
                    out.insert(r.machine, r.at);
                }
            }
        }
        out
    }

    fn machine_name(&self, id: &str) -> String {
        self.fleet_view().ok().and_then(|v| v.machines.into_iter().find(|m| m.id == id).map(|m| m.name)).unwrap_or_else(|| id.chars().take(8).collect())
    }

    fn asked_at(&self) -> String {
        match self.presence_routes().get(&self.id) {
            Some(at) => self.machine_name(at),
            None => self.name.clone(),
        }
    }

    /// Put the question to the person: on the machine this one's questions
    /// are routed to, or on this machine's own screen when there is no route
    /// or that machine cannot be reached.
    fn ask(&self, reason: &str) -> Result<bool> {
        if let Some(at) = self.presence_routes().get(&self.id).cloned() {
            let multi = tokio::runtime::Handle::try_current().ok().filter(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
            if let Some(h) = multi {
                let body = serde_json::to_vec(&serde_json::json!({ "reason": reason }))?;
                let got: Result<serde_json::Value> = h.block_on(crate::peer::call_machine_raw(self, &at, "/peer/v1/presence/ask", body, Duration::from_secs(150)));
                match got {
                    Ok(v) => return Ok(v["confirmed"] == true),
                    // It answered, and the answer was an error: that is final.
                    Err(e) if e.to_string().contains(" answered ") => bail!("{} could not ask: {e:#}", self.machine_name(&at)),
                    Err(e) => tracing::info!("asking on this machine instead: {e:#}"),
                }
            }
        }
        self.presence.confirm(reason)
    }

    /// A fellow machine has its question asked here.
    pub(crate) async fn presence_asked(&self, from: &str, reason: &str) -> Result<bool> {
        if self.presence_routes().get(from).map(String::as_str) != Some(self.id.as_str()) {
            bail!("that machine's questions are not asked here");
        }
        let reason = format!("{reason}, on {}", self.machine_name(from));
        let presence = self.presence.clone();
        tokio::task::spawn_blocking(move || presence.confirm(&reason)).await?
    }

    /// Ask `machine`'s questions on this machine (`here`), or on its own screen again.
    pub fn presence_route_set(&self, caller: &Caller, machine: &str, here: bool) -> Result<()> {
        let m = self.machine_id(machine)?;
        let name = self.machine_name(&m);
        if here {
            if m == self.id {
                bail!("run this on the machine you sit at, naming the machine without a screen");
            }
            if self.presence_routes().contains_key(&self.id) {
                bail!("{}'s own questions are asked on another machine, so it cannot ask for others", self.name);
            }
            self.human(caller, &format!("answer here the questions that confirm it is you acting on {name}"), true)?;
            self.append(wh_core::Author::human(), ROUTE, &Route { machine: m, at: self.id.clone() })?;
        } else {
            self.human(caller, &format!("have {name} ask on its own screen again"), true)?;
            self.append(wh_core::Author::human(), ROUTE, &Route { machine: m, at: String::new() })?;
        }
        Ok(())
    }

    pub fn presence_view(&self) -> Result<Vec<Asked>> {
        let routes = self.presence_routes();
        Ok(self
            .fleet_view()?
            .machines
            .into_iter()
            .map(|m| {
                let at = routes.get(&m.id).cloned().unwrap_or_else(|| m.id.clone());
                Asked { at_name: self.machine_name(&at), at, machine: m.id, name: m.name }
            })
            .collect())
    }
}

#[cfg(test)]
mod linux_tests {
    use super::linux::{confirm, Desk};
    use std::sync::Mutex;

    /// A person who types these answers in turn; None closes the dialog.
    struct Typed(Mutex<Vec<Option<&'static str>>>, Mutex<Vec<String>>);
    impl Desk for Typed {
        fn ask_password(&self, text: &str) -> anyhow::Result<Option<String>> {
            self.1.lock().unwrap().push(text.to_string());
            Ok(self.0.lock().unwrap().remove(0).map(str::to_string))
        }
        fn check(&self, password: &str) -> anyhow::Result<bool> {
            Ok(password == "right")
        }
    }
    fn typed(a: &[Option<&'static str>]) -> Typed {
        Typed(Mutex::new(a.to_vec()), Mutex::new(vec![]))
    }

    #[test]
    fn the_password_is_the_proof_and_the_question_names_the_action() {
        let d = typed(&[Some("right")]);
        assert!(confirm(&d, "delete task T-1").unwrap());
        assert!(d.1.lock().unwrap()[0].contains("delete task T-1"));
        // Closing the dialog refuses; so do an empty answer and three wrong ones.
        assert!(!confirm(&typed(&[None]), "x").unwrap());
        assert!(!confirm(&typed(&[Some("no"), Some(""), Some("nope")]), "x").unwrap());
        let d = typed(&[Some("no"), Some("right")]);
        assert!(confirm(&d, "copy a key").unwrap());
        assert!(d.1.lock().unwrap()[1].contains("not right") && d.1.lock().unwrap()[1].contains("copy a key"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(pid: u32) -> Option<Proc> {
        let (parent, argv0, exe) = match pid {
            // a terminal, a shell, and the CLI run by a person
            10 => (1, "/Applications/Rex.app/Contents/MacOS/rex", "rex"),
            11 => (10, "-zsh", "zsh"),
            12 => (11, "wheelhouse", "wheelhouse"),
            // an agent in the same terminal, and things it starts
            20 => (11, "claude", "node"),
            21 => (20, "/bin/zsh", "zsh"),
            22 => (21, "python3", "python3"),
            // something an agent started and cut loose
            30 => (1, "python3", "python3"),
            // an agent that is a script, and the CLI it runs
            40 => (11, "node /opt/lib/node_modules/@google/gemini-cli/dist/index.js", "node"),
            41 => (40, "wheelhouse", "wheelhouse"),
            // a script that is not an agent
            50 => (11, "node server.js", "node"),
            51 => (50, "wheelhouse", "wheelhouse"),
            _ => return None,
        };
        Some(Proc {
            parent,
            cmd: argv0.split_whitespace().map(str::to_string).collect(),
            argv0: argv0.split_whitespace().next().unwrap_or("").into(),
            exe: exe.into(),
            start: 7,
        })
    }

    #[test]
    fn a_call_that_descends_from_an_agent_is_the_agents() {
        let s = see_with(22, table);
        assert_eq!(s.agent, Some(("claude-code".to_string(), 20)));
        assert_eq!(s.peer.unwrap().name, "python3");
        // The person's own shell in the same terminal is not.
        let s = see_with(12, table);
        assert!(s.agent.is_none());
        assert_eq!(
            s.peer,
            Some(Peer {
                pid: 12,
                start: 7,
                name: "wheelhouse".into()
            })
        );
        // An agent that is a script run by node is still an agent; another script is not.
        assert_eq!(see_with(41, table).agent, Some(("gemini".to_string(), 40)));
        assert!(see_with(51, table).agent.is_none());
        // A detached program has no agent above it, and is not the app either: it is asked.
        let s = see_with(30, table);
        assert!(s.agent.is_none() && !s.peer.unwrap().is_app());
    }

    #[test]
    fn a_peer_survives_the_header() {
        let p = Peer {
            pid: 5,
            start: 99,
            name: "wheelhouse-control".into(),
        };
        assert_eq!(Peer::parse(&p.header()), Some(p));
        assert_eq!(Peer::parse("x"), None);
    }
}
