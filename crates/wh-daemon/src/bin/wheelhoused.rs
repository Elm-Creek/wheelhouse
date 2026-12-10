use clap::Parser;
use std::path::PathBuf;

/// The Wheelhouse daemon. One runs on every machine in the fleet.
#[derive(Parser)]
#[command(name = "wheelhoused", version)]
struct Args {
    /// Data directory. Default: the per-user Wheelhouse directory, or $WHEELHOUSE_HOME.
    #[arg(long)]
    home: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let filter = std::env::var("WHEELHOUSE_LOG").unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_ansi(false).init();
    let home = args.home.unwrap_or_else(wh_core::paths::home);
    let cfg = wh_daemon::Config::load(&home)?;
    wh_daemon::start(cfg, wh_daemon::Overrides::default()).await?.wait().await;
    Ok(())
}
