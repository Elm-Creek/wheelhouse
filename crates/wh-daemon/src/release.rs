//! Knowing that a newer release is out.
//!
//! Once a day each daemon asks GitHub which release is the latest. It sends
//! nothing about the machine or the fleet: it is one request for a public
//! address, and the answer is the name of a release. The machine watching the
//! fleet raises one alert while any machine runs something older. Nothing is
//! downloaded or installed; that stays with `wheelhouse upgrade`.
//! `update_check = false` in the config file stops this machine asking.

use crate::Daemon;
use anyhow::{anyhow, Result};
use std::sync::Arc;
use std::time::Duration;

async fn latest(d: &Daemon) -> Result<String> {
    let resp = d.http.head(&d.cfg.update_url).send().await?;
    let url = resp.url().to_string();
    wh_core::release::tag_of(&url).ok_or_else(|| anyhow!("{url} does not name a release"))
}

pub(crate) async fn watch(d: Arc<Daemon>) {
    if !d.cfg.update_check {
        return;
    }
    let every = d.cfg.timing.release_check;
    // Let the machine finish starting, and its network come up, first.
    tokio::time::sleep(every.min(Duration::from_secs(60))).await;
    loop {
        let wait = match latest(&d).await {
            Ok(tag) => {
                let mut known = d.latest_release.lock().unwrap();
                if known.as_deref() != Some(tag.as_str()) {
                    tracing::info!("the latest release is {tag}; this machine runs {}", crate::VERSION);
                    *known = Some(tag);
                }
                every
            }
            Err(e) => {
                tracing::debug!("looking for a newer release: {e:#}");
                // A machine that was offline should not wait a day to ask again.
                every / 24
            }
        };
        tokio::time::sleep(wait).await;
    }
}
