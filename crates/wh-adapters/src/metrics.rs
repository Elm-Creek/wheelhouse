//! CPU, memory, disk, thermal state, and loaded local models.

use std::time::Duration;
use sysinfo::{Disks, System};
use wh_core::api::{LoadedModel, Metrics};

pub struct Sampler {
    sys: System,
    http: reqwest::Client,
}

impl Sampler {
    pub fn new() -> anyhow::Result<Self> {
        let mut sys = System::new().map_err(|e| anyhow::anyhow!("system information unavailable: {e}"))?;
        sys.refresh_cpu_usage();
        let http = reqwest::Client::builder().timeout(Duration::from_millis(400)).build()?;
        Ok(Self { sys, http })
    }

    /// CPU use is measured since the previous call, so the first sample after
    /// start covers only a short window.
    pub async fn sample(&mut self) -> Metrics {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let (disk_used, disk_total) = root_disk();
        Metrics {
            ts_ms: wh_core::now_ms(),
            cpu_pct: self.sys.global_cpu_usage(),
            load1: System::load_average().map(|l| l.one as f32).unwrap_or(0.0),
            mem_used: self.sys.used_memory(),
            mem_total: self.sys.total_memory(),
            disk_used,
            disk_total,
            thermal: thermal().await,
            models: self.models().await,
        }
    }

    /// Models held in memory by a local Ollama server, if one is running.
    async fn models(&self) -> Vec<LoadedModel> {
        #[derive(serde::Deserialize)]
        struct Ps {
            #[serde(default)]
            models: Vec<Model>,
        }
        #[derive(serde::Deserialize)]
        struct Model {
            name: String,
            #[serde(default)]
            size: u64,
        }
        let Ok(resp) = self.http.get("http://127.0.0.1:11434/api/ps").send().await else { return vec![] };
        let Ok(ps) = resp.json::<Ps>().await else { return vec![] };
        ps.models.into_iter().map(|m| LoadedModel { name: m.name, bytes: m.size }).collect()
    }
}

fn root_disk() -> (u64, u64) {
    let Ok(disks) = Disks::new_with_refreshed_list() else { return (0, 0) };
    // On macOS user data lives on the Data volume; it shares its container
    // with "/", so either gives the same totals.
    let pick = disks
        .iter()
        .find(|d| d.mount_point() == std::path::Path::new("/System/Volumes/Data"))
        .or_else(|| disks.iter().find(|d| d.mount_point() == std::path::Path::new("/")));
    match pick {
        Some(d) => (d.total_space().saturating_sub(d.available_space()), d.total_space()),
        None => (0, 0),
    }
}

/// macOS reports a CPU speed limit below 100 when it is throttling for heat.
async fn thermal() -> String {
    if !cfg!(target_os = "macos") {
        return "unknown".into();
    }
    let Ok(out) = crate::run("/usr/bin/pmset", &["-g", "therm"], Duration::from_secs(3)).await else { return "unknown".into() };
    for line in out.lines() {
        if let Some(rest) = line.trim().strip_prefix("CPU_Speed_Limit") {
            return match rest.trim_start_matches([' ', '\t', '=']).trim().parse::<u32>() {
                Ok(n) if n >= 100 => "nominal".into(),
                Ok(_) => "throttled".into(),
                Err(_) => "unknown".into(),
            };
        }
    }
    // No limit recorded means the machine has not been throttled since boot.
    "nominal".into()
}

/// A short description of the hardware, such as "Apple M4 · 16 GB".
pub async fn hardware() -> String {
    let Ok(mut sys) = System::new() else { return String::new() };
    sys.refresh_memory();
    let gb = (sys.total_memory() as f64 / 1_073_741_824.0).round() as u64;
    let chip = if cfg!(target_os = "macos") {
        crate::run("/usr/sbin/sysctl", &["-n", "machdep.cpu.brand_string"], Duration::from_secs(2)).await.map(|s| s.trim().to_string()).unwrap_or_default()
    } else {
        sys.refresh_cpu_all();
        sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default()
    };
    if chip.is_empty() {
        format!("{gb} GB")
    } else {
        format!("{chip} · {gb} GB")
    }
}
