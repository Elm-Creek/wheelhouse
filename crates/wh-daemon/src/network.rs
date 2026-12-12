//! Which of this person's computers are on the private network, and which of
//! them run Wheelhouse. Looking is all this does: a machine found here joins
//! the fleet only through a pairing code a person hands over.

use crate::Daemon;
use std::time::{Duration, Instant};
use wh_core::api::{NetworkHost, NetworkView};

const KEEP: Duration = Duration::from_secs(15);

impl Daemon {
    /// The network as of the last look, or a new look if that is stale.
    pub async fn network_view(&self, fresh: bool) -> NetworkView {
        if !fresh {
            if let Some((at, view)) = self.scan.lock().unwrap().clone() {
                if at.elapsed() < KEEP {
                    return view;
                }
            }
        }
        let view = self.look().await;
        *self.scan.lock().unwrap() = Some((Instant::now(), view.clone()));
        view
    }

    async fn look(&self) -> NetworkView {
        let mut view = NetworkView { network: self.network.name().into(), checked_ms: wh_core::now_ms(), ..Default::default() };
        let hosts = match self.network.hosts().await {
            Ok(h) => h,
            Err(e) => {
                view.error = e.to_string();
                return view;
            }
        };
        let members = self.members();
        let probes = hosts.into_iter().filter(|h| h.mine).map(|h| {
            let http = self.http.clone();
            // The port this daemon uses, then the usual one if that differs.
            let mut ports = vec![h.port.unwrap_or(self.cfg.port)];
            if h.port.is_none() && self.cfg.port != wh_core::paths::DEFAULT_PORT {
                ports.push(wh_core::paths::DEFAULT_PORT);
            }
            async move {
                let mut addr = format!("{}:{}", h.ip, ports[0]);
                let mut hello: Option<wh_sync::Hello> = None;
                for port in ports.into_iter().filter(|_| h.online) {
                    let at = format!("{}:{port}", h.ip);
                    if let Ok(r) = http.get(format!("http://{at}/peer/v1/hello")).timeout(Duration::from_millis(1500)).send().await {
                        if let Some(x) = r.json::<wh_sync::Hello>().await.ok().filter(|x| x.product == "wheelhouse") {
                            (addr, hello) = (at, Some(x));
                            break;
                        }
                    }
                }
                (h, addr, hello)
            }
        });
        let mut seen_members = std::collections::HashSet::new();
        for (h, addr, hello) in futures::future::join_all(probes).await {
            let mut out = NetworkHost { host: h.name.clone(), addr, os: h.os.clone(), online: h.online, ..Default::default() };
            // A member by its key where the daemon says it, by its name otherwise
            // (an older daemon, or a machine that is off).
            let by_name = |name: &str| {
                let m = members.as_ref()?;
                let mut hits: Vec<_> = m.all.iter().filter(|(id, mem)| *id != &self.id && mem.name.eq_ignore_ascii_case(name)).map(|(id, mem)| (id.clone(), mem.final_seq.is_some())).collect();
                // A machine that left and came back under a new key: the live one counts.
                hits.sort_by_key(|(_, removed)| *removed);
                hits.into_iter().next()
            };
            match hello {
                Some(x) => {
                    out.name = x.name.clone();
                    out.version = x.version;
                    out.machine_id = x.machine_id.clone();
                    let known = match &members {
                        Some(m) if !x.machine_id.is_empty() => m.all.get(&x.machine_id).map(|mem| (x.machine_id.clone(), mem.final_seq.is_some())),
                        Some(_) => by_name(&x.name),
                        None => None,
                    };
                    out.state = match known {
                        Some((id, false)) => {
                            seen_members.insert(id);
                            "member"
                        }
                        Some((_, true)) => "removed",
                        None if !x.initialized => "ready",
                        None => {
                            out.fleet_name = x.fleet_name.unwrap_or_default();
                            "other_fleet"
                        }
                    }
                    .into();
                }
                None if h.online => out.state = "none".into(),
                None => {
                    if let Some((id, false)) = by_name(&h.name) {
                        seen_members.insert(id);
                        out.state = "member".into();
                    } else {
                        out.state = "offline".into();
                    }
                }
            }
            view.hosts.push(out);
        }
        let rank = |s: &str| ["ready", "other_fleet", "removed", "member", "none", "offline"].iter().position(|x| *x == s).unwrap_or(9);
        view.hosts.sort_by(|a, b| rank(&a.state).cmp(&rank(&b.state)).then(a.host.cmp(&b.host)));
        if let Some(m) = &members {
            if self.network.name() != "fixed" {
                view.missing = m.active().filter(|(id, _)| *id != &self.id && !seen_members.contains(*id)).map(|(_, mem)| mem.name.clone()).collect();
            }
        }
        view
    }
}

impl Daemon {
    /// Take a machine out of the fleet. Its later events are refused everywhere.
    pub fn remove_machine(&self, caller: &crate::tasks::Caller, machine: &str) -> anyhow::Result<serde_json::Value> {
        use anyhow::bail;
        self.human(caller, &format!("remove the machine {machine} from the fleet"), true)?;
        let view = crate::view::fleet(self)?;
        let want = machine.trim().to_lowercase();
        let hits: Vec<_> = view.machines.iter().filter(|m| m.name.to_lowercase() == want || (want.len() >= 6 && m.id.starts_with(&want))).collect();
        let target = match hits.as_slice() {
            [one] => *one,
            [] => bail!("no machine named \"{machine}\" in this fleet"),
            _ => bail!("\"{machine}\" matches more than one machine; use its id"),
        };
        if target.is_self {
            bail!("a machine cannot remove itself; remove it from another machine");
        }
        let final_seq = self.store.head(&target.id)?.map(|h| h.0).unwrap_or(0);
        self.append(wh_core::Author::human(), wh_sync::KIND_MACHINE_REMOVED, &wh_sync::MachineRemoved { machine: target.id.clone(), final_seq })?;
        self.store.state_forget(&target.id)?;
        *self.scan.lock().unwrap() = None;
        Ok(serde_json::json!({"removed": target.name, "id": target.id, "final_seq": final_seq}))
    }
}

/// A picture is kept in the log, so it is small: a few hundred pixels across.
pub const PICTURE_MAX: usize = 160_000;

impl Daemon {
    /// The picture the human gave each machine: what names it, and the image
    /// as a data URL. Only the human's own choices count.
    pub fn pictures(&self) -> anyhow::Result<std::collections::HashMap<String, (String, String)>> {
        let mut out = std::collections::HashMap::new();
        for ev in self.store.events_by_kind("picture.set")? {
            if ev.author.kind != "human" {
                continue;
            }
            let Ok(p) = ev.payload_as::<serde_json::Value>() else { continue };
            let (Some(machine), Some(image)) = (p["machine"].as_str(), p["image"].as_str()) else { continue };
            if image.is_empty() {
                out.remove(machine);
            } else {
                out.insert(machine.to_string(), (ev.id.clone(), image.to_string()));
            }
        }
        Ok(out)
    }

    /// Give a machine a picture, or take it away with an empty one.
    pub fn picture_set(&self, caller: &crate::tasks::Caller, machine: &str, image: &str) -> anyhow::Result<()> {
        use anyhow::bail;
        use base64::Engine;
        self.human(caller, "change a machine's picture", false)?;
        let id = self.machine_id(machine)?;
        if !image.is_empty() {
            // Formats a browser draws without running anything; not SVG.
            let Some(data) = ["data:image/jpeg;base64,", "data:image/png;base64,", "data:image/webp;base64,"].iter().find_map(|p| image.strip_prefix(p)) else {
                bail!("a picture must be a JPEG, PNG or WebP image");
            };
            if image.len() > PICTURE_MAX {
                bail!("the picture is too large; it is kept on every machine, so it must be under {} KB", PICTURE_MAX * 3 / 4 / 1000);
            }
            if base64::engine::general_purpose::STANDARD.decode(data).is_err() {
                bail!("the picture is damaged");
            }
        }
        self.append(wh_core::Author::human(), "picture.set", &serde_json::json!({"machine": id, "image": image}))?;
        Ok(())
    }
}
