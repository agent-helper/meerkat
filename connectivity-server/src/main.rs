mod pki;

use clap::{Parser, Subcommand};
use meerkat_connectivity_server::{Config, PrivateRelay};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(subcommand_negates_reqs = true)]
struct Cli {
    #[arg(long, required = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Admin>,
}

#[derive(Subcommand)]
enum Admin {
    /// Create a private CA and a ready-to-run relay configuration.
    Init {
        #[arg(long)]
        origin: String,
        #[arg(long)]
        dir: PathBuf,
    },
    /// Export this relay's public CA and its exact HTTPS origin.
    ExportTrust {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        qr: bool,
        /// Use the control origin from the configuration's managed section.
        #[arg(long)]
        managed: bool,
    },
    /// Replace the server certificate when it has 30 days or less remaining.
    Renew {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        force: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match (cli.command, cli.config) {
        (Some(Admin::Init { dir, origin }), None) => pki::init(&dir, &origin),
        (Some(Admin::ExportTrust { dir, qr, managed }), None) => pki::export(&dir, qr, managed),
        (Some(Admin::Renew { dir, force }), None) => pki::renew(&dir, force),
        (None, Some(path)) => run(path).await.map_err(Into::into),
        _ => Err(anyhow::anyhow!(
            "choose either --config or one administrative command"
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(path: PathBuf) -> Result<(), meerkat_connectivity_server::Error> {
    let config = Config::load(&path)?;
    let mut relay = PrivateRelay::spawn(config).await?;
    // No tracing subscriber: upstream trace output can contain raw headers/URLs.
    eprintln!("private TLS relay listening on {}", relay.https_addr());
    if let Some(addr) = relay.control_addr() {
        eprintln!("managed HTTPS control listening on {addr}");
    }
    let result = tokio::select! {
        _ = shutdown_signal() => Ok(()),
        result = relay.wait() => result,
    };
    relay.shutdown().await?;
    result
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        if let Ok(mut term) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
