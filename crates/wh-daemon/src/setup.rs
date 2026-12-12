//! What this machine still needs before Wheelhouse is useful on it, as the
//! daemon sees it. The daemon answers because its view is the one that
//! counts: it runs as a service with its own PATH, so a program the person
//! can run in a terminal may still be one the daemon cannot find.

use crate::Daemon;
use serde::{Deserialize, Serialize};

/// One thing checked. `state` is "ok", "todo" (the next step for the person),
/// "problem" (something is wrong) or "optional" (works without it).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Check {
    pub id: String,
    pub title: String,
    pub state: String,
    pub detail: String,
    /// What to do about it, as a sentence or a command. Empty when nothing is needed.
    #[serde(default)]
    pub fix: String,
}

impl Check {
    pub fn new(
        id: &str,
        title: &str,
        state: &str,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Check {
            id: id.into(),
            title: title.into(),
            state: state.into(),
            detail: detail.into(),
            fix: fix.into(),
        }
    }
}

/// The facts the checks are worked out from, so the rules can be tested
/// without a machine in any particular state.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub listen: String,
    pub private_network: bool,
    pub tailscale_found: bool,
    pub fleet_name: Option<String>,
    pub members: u32,
    pub removed: bool,
    pub agents: Vec<String>,
    /// The session layer in use: "rex", "tmux" or "none".
    pub sessions: String,
    pub notify: bool,
}

pub fn checks(f: &Facts) -> Vec<Check> {
    let mut out = Vec::new();
    out.push(if f.private_network {
        Check::new("network", "Private network", "ok", format!("Listening for your other machines on {}.", f.listen), "")
    } else if f.tailscale_found {
        Check::new("network", "Private network", "problem", "Tailscale is installed but this machine has no address on it, so other machines cannot reach it.", "Open Tailscale and sign in, then run: wheelhouse restart")
    } else {
        Check::new("network", "Private network", "problem", "Tailscale was not found. Wheelhouse uses it as the private network between your machines.", "Install Tailscale from https://tailscale.com/download and sign in, then run: wheelhouse restart")
    });
    out.push(if f.removed {
        Check::new("fleet", "Fleet", "problem", "This machine was removed from its fleet.", "To use it again run: wheelhouse reset   and then join with a new pairing code")
    } else {
        match (&f.fleet_name, f.members) {
            (None, _) => Check::new("fleet", "Fleet", "todo", "This machine is not in a fleet yet.", "Start one with: wheelhouse init \"My fleet\"   or join one with: wheelhouse join <code>"),
            (Some(name), 1) => Check::new("fleet", "Fleet", "todo", format!("\"{name}\" has only this machine so far."), "To add another: run  wheelhouse pair  here, and  wheelhouse join <code>  on the other machine"),
            (Some(name), n) => Check::new("fleet", "Fleet", "ok", format!("\"{name}\", {n} machines."), ""),
        }
    });
    out.push(if f.agents.is_empty() {
        Check::new("agents", "Agents", "problem", "The daemon found neither Claude Code nor Codex on this machine.", "Install one of them. If one is installed, the daemon's PATH is missing it: run  wheelhouse install  again from your usual terminal")
    } else {
        Check::new("agents", "Agents", "ok", format!("Found {}.", f.agents.join(" and ")), "")
    });
    out.push(match f.sessions.as_str() {
        "rex" => Check::new("sessions", "Live sessions", "ok", "Through Rex: sessions can be listed, started, watched and typed into.", ""),
        "tmux" => Check::new("sessions", "Live sessions", "ok", "Through tmux: agents running in tmux panes can be listed, started, watched and typed into. tmux cannot tell that an agent is waiting on you, so those sessions show as working or idle.", ""),
        _ => Check::new("sessions", "Live sessions", "optional", "Neither Rex nor tmux was found. Tasks, chat, memory, usage and drift work without them; listing, starting and watching sessions do not.", "Install tmux or Rex, run your agents inside it, then run: wheelhouse restart"),
    });
    out.push(if f.notify {
        Check::new(
            "notify",
            "Alerts to your phone",
            "ok",
            "A notification service is set.",
            "",
        )
    } else {
        Check::new(
            "notify",
            "Alerts to your phone",
            "optional",
            "Not set. Alerts still show in the app and as desktop notifications.",
            "Set one in the app under Settings, or in config.toml",
        )
    });
    out
}

impl Daemon {
    pub fn setup_facts(&self) -> Facts {
        let members = self.members();
        let mut agents: Vec<String> = self
            .agents
            .keys()
            .map(|k| {
                if k == "claude-code" {
                    "Claude Code".to_string()
                } else if k == "codex" {
                    "Codex".to_string()
                } else {
                    k.clone()
                }
            })
            .collect();
        agents.sort();
        Facts {
            listen: self.listen.to_string(),
            private_network: !self.listen.ip().is_loopback() && !self.listen.ip().is_unspecified(),
            tailscale_found: wh_adapters::find_program("tailscale").is_some()
                || wh_adapters::find_program("Tailscale").is_some(),
            fleet_name: members.as_ref().map(|m| m.fleet_name.clone()),
            members: members
                .as_ref()
                .map(|m| m.active().count() as u32)
                .unwrap_or(0),
            removed: self.store.meta_get("removed").ok().flatten().is_some(),
            agents,
            sessions: self.sessions.name().to_string(),
            notify: !self.cfg.notify_url.is_empty(),
        }
    }

    pub fn setup_checks(&self) -> Vec<Check> {
        checks(&self.setup_facts())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(list: &[Check], id: &str) -> String {
        list.iter().find(|c| c.id == id).unwrap().state.clone()
    }

    #[test]
    fn a_new_machine_is_told_what_is_next() {
        let fresh = checks(&Facts {
            listen: "100.64.0.1:47600".into(),
            private_network: true,
            tailscale_found: true,
            agents: vec!["Claude Code".into()],
            ..Default::default()
        });
        assert_eq!(state(&fresh, "network"), "ok");
        assert_eq!(state(&fresh, "fleet"), "todo");
        assert_eq!(state(&fresh, "agents"), "ok");
        assert_eq!(
            state(&fresh, "sessions"),
            "optional",
            "no Rex is not a fault"
        );
        assert!(fresh
            .iter()
            .find(|c| c.id == "fleet")
            .unwrap()
            .fix
            .contains("wheelhouse init"));
    }

    #[test]
    fn faults_are_named_with_what_to_do() {
        let no_net = checks(&Facts {
            listen: "127.0.0.1:47600".into(),
            ..Default::default()
        });
        assert_eq!(state(&no_net, "network"), "problem");
        assert!(no_net[0].fix.contains("tailscale.com"));
        let signed_out = checks(&Facts {
            tailscale_found: true,
            ..Default::default()
        });
        assert!(signed_out[0].fix.contains("sign in"));
        assert_eq!(state(&no_net, "agents"), "problem");
        let removed = checks(&Facts {
            removed: true,
            fleet_name: Some("Lab".into()),
            members: 2,
            ..Default::default()
        });
        assert_eq!(state(&removed, "fleet"), "problem");
        assert!(removed
            .iter()
            .find(|c| c.id == "fleet")
            .unwrap()
            .fix
            .contains("wheelhouse reset"));
    }

    #[test]
    fn a_fleet_of_one_asks_for_a_second_machine() {
        let alone = checks(&Facts {
            private_network: true,
            fleet_name: Some("Lab".into()),
            members: 1,
            ..Default::default()
        });
        assert_eq!(state(&alone, "fleet"), "todo");
        let two = checks(&Facts {
            private_network: true,
            fleet_name: Some("Lab".into()),
            members: 2,
            sessions: "tmux".into(),
            notify: true,
            agents: vec!["Codex".into()],
            ..Default::default()
        });
        assert!(two.iter().all(|c| c.state == "ok"));
    }
}
