//! The private network the fleet runs on. Sync never touches this directly:
//! it only needs to know which address to listen on and which hosts might be
//! peers. Tailscale is the one implementation in version 1.

use anyhow::Result;
use async_trait::async_trait;
use serde::Deserialize;
use std::net::IpAddr;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Host {
    pub name: String,
    pub ip: IpAddr,
    pub online: bool,
    /// "macOS", "linux" or "windows".
    pub os: String,
    /// Signed in to the network as the same person as this machine.
    pub mine: bool,
    /// Where its daemon listens, when that is not the usual port.
    pub port: Option<u16>,
}

#[async_trait]
pub trait Network: Send + Sync {
    fn name(&self) -> &'static str;
    /// This machine's address on the private network.
    async fn self_ip(&self) -> Result<IpAddr>;
    /// Other hosts on the network that could be running a daemon.
    async fn hosts(&self) -> Result<Vec<Host>>;
}

pub struct Tailscale;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TsStatus {
    #[serde(rename = "Self")]
    this: TsNode,
    #[serde(default)]
    peer: std::collections::HashMap<String, TsNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TsNode {
    #[serde(default)]
    host_name: String,
    #[serde(default, rename = "DNSName")]
    dns_name: String,
    #[serde(default, rename = "TailscaleIPs")]
    tailscale_ips: Vec<IpAddr>,
    #[serde(default, rename = "OS")]
    os: String,
    #[serde(default)]
    online: bool,
    #[serde(default, rename = "UserID")]
    user_id: u64,
}

impl Tailscale {
    async fn status(&self) -> Result<TsStatus> {
        let bin = crate::find_program("tailscale").or_else(|| crate::find_program("Tailscale")).ok_or_else(|| anyhow::anyhow!("tailscale is not installed"))?;
        let out = crate::run(&bin.to_string_lossy(), &["status", "--json"], Duration::from_secs(5)).await?;
        Ok(serde_json::from_str(&out)?)
    }
}

fn v4(ips: &[IpAddr]) -> Option<IpAddr> {
    ips.iter().find(|ip| ip.is_ipv4()).copied()
}

#[async_trait]
impl Network for Tailscale {
    fn name(&self) -> &'static str {
        "tailscale"
    }

    async fn self_ip(&self) -> Result<IpAddr> {
        v4(&self.status().await?.this.tailscale_ips).ok_or_else(|| anyhow::anyhow!("tailscale has no IPv4 address; is it connected?"))
    }

    async fn hosts(&self) -> Result<Vec<Host>> {
        let st = self.status().await?;
        let me = st.this.user_id;
        Ok(st
            .peer
            .into_values()
            .filter(|p| matches!(p.os.as_str(), "macOS" | "linux" | "windows"))
            .filter_map(|p| {
                let label = p.dns_name.split('.').next().unwrap_or("").to_string();
                Some(Host { name: if label.is_empty() { p.host_name } else { label }, ip: v4(&p.tailscale_ips)?, online: p.online, mine: p.user_id == me, os: p.os, port: None })
            })
            .collect())
    }
}

/// A fixed address and no discovery: for tests and single-host setups.
pub struct Fixed(pub IpAddr);

#[async_trait]
impl Network for Fixed {
    fn name(&self) -> &'static str {
        "fixed"
    }
    async fn self_ip(&self) -> Result<IpAddr> {
        Ok(self.0)
    }
    async fn hosts(&self) -> Result<Vec<Host>> {
        Ok(vec![])
    }
}
