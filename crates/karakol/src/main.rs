//! `karakol` giriş noktası.

use std::process::ExitCode;

use clap::Parser;
use karakol::cli::{Cli, calistir_cli};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    let filtre =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("karakol=info,warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filtre)
        .with_target(false)
        .init();

    match calistir_cli(cli).await {
        Ok(kod) => kod,
        Err(hata) => {
            eprintln!("hata: {hata:#}");
            ExitCode::from(1)
        }
    }
}
