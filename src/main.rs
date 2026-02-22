mod billboard;
mod monitor;
mod notify;
mod usb;

use anyhow::Result;
use clap::Parser;
use tracing::info;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

#[derive(Parser)]
#[command(about = "USB Billboard device notification daemon for Linux")]
struct Args {
    /// Enable verbose (debug) logging
    #[arg(short, long)]
    verbose: bool,

    /// Skip desktop notifications, log only
    #[arg(long)]
    no_notify: bool,

    /// Scan current devices once and exit
    #[arg(long)]
    oneshot: bool,
}

fn init_logging(verbose: bool) {
    let filter = if verbose {
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("debug"))
    } else {
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"))
    };

    let fmt_layer = fmt::layer().with_target(true).with_writer(std::io::stderr);

    let registry = tracing_subscriber::registry().with(filter).with(fmt_layer);

    if let Ok(journald_layer) = tracing_journald::layer() {
        registry.with(journald_layer).init();
    } else {
        registry.init();
    }
}

fn main() -> Result<()> {
    let args = Args::parse();

    init_logging(args.verbose);

    let notify_enabled = !args.no_notify;

    if args.oneshot {
        info!("scanning for Billboard devices");
        monitor::scan_existing(notify_enabled)?;
    } else {
        info!("starting Billboard device monitor");
        let _ = sd_notify::notify(true, &[sd_notify::NotifyState::Ready]);
        monitor::run(notify_enabled)?;
    }

    Ok(())
}
