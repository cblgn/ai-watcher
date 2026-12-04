mod cli;

use std::process::ExitCode;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use cli::{Cli, EXIT_INVALID_CONFIG, InvalidConfig, LogFormat};

fn main() -> ExitCode {
    let cli = Cli::parse();
    init_tracing(cli.log_format, cli.verbose);
    match cli::run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("erreur : {err:#}");
            let invalid_config = err.downcast_ref::<InvalidConfig>().is_some()
                || err
                    .downcast_ref::<observatory::config::ConfigError>()
                    .is_some();
            ExitCode::from(if invalid_config {
                EXIT_INVALID_CONFIG
            } else {
                1
            })
        }
    }
}

/// Logs sur stderr ; stdout est réservé aux résultats des commandes.
fn init_tracing(format: LogFormat, verbose: u8) {
    let default = match verbose {
        0 => "observatory=info",
        1 => "observatory=debug",
        _ => "observatory=trace",
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    match format {
        LogFormat::Text => builder.init(),
        LogFormat::Json => builder.json().init(),
    }
}
