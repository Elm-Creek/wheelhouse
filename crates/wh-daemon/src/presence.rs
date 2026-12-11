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
//! The Control app is asked once per run, since a window is clicked by a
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
        if let Some(agent) = wh_core::agent_type(&p.argv0).or_else(|| wh_core::agent_type(&p.exe)) {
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

/// Where the system cannot ask (anything but macOS for now): no question is put.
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

pub(crate) fn system() -> std::sync::Arc<dyn Presence> {
    #[cfg(target_os = "macos")]
    {
        std::sync::Arc::new(SystemPrompt)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::sync::Arc::new(Unasked)
    }
}

#[derive(Default)]
pub(crate) struct State {
    /// Runs of the Control app a person has confirmed.
    unlocked: HashSet<Peer>,
    /// Recent refusals, to stop a program from asking over and over.
    refused: Vec<Instant>,
}

const REFUSALS: usize = 3;
const QUIET: Duration = Duration::from_secs(600);

impl Daemon {
    /// Only the human may do `what`. Refuses an agent session, and otherwise
    /// has the system confirm that a person is asking. `sensitive` actions
    /// are confirmed every time; others once per run of the Control app.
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
            let reason = if app { format!("let Wheelhouse Control act for you until it is closed. It asks to {what}") } else { format!("{what}, asked by {}", peer.name) };
            let ok = self.presence.confirm(&reason)?;
            let mut st = self.presence_state.lock().unwrap();
            if !ok {
                st.refused.push(Instant::now());
                bail!("not confirmed: only the human can {what}, and nobody confirmed it at {}", self.name);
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
            _ => return None,
        };
        Some(Proc {
            parent,
            argv0: argv0.into(),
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
