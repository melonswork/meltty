//! meltty: a fast, GPU-accelerated terminal emulator.
//!
//! The entry point: command line, logging, configuration. The application
//! itself lives in the `meltty_app` library next to this file.

use std::process::ExitCode;
use std::time::Instant;

use meltty_app::{app, cli, config, snapshot_mode};

fn main() -> ExitCode {
    let started = Instant::now();
    let cli = match cli::parse(std::env::args_os().skip(1)) {
        Ok(cli) => cli,
        Err(e) => {
            eprintln!("meltty: {e}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    if cli.help {
        print!("{}", cli::USAGE);
        return ExitCode::SUCCESS;
    }
    if cli.version {
        println!("meltty {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if cli.print_default_config {
        print!("{}", meltty_config::default_config_toml());
        return ExitCode::SUCCESS;
    }
    init_logging();
    let settings = config::load(cli.config.as_deref());
    if let Some(args) = &cli.snapshot {
        return match snapshot_mode::run(&cli, args, &settings) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                log::error!("snapshot failed: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    log::info!(
        "meltty {} (config {:?}, theme {}, font {} {} pt)",
        env!("CARGO_PKG_VERSION"),
        settings.path,
        settings.config.theme,
        settings.config.font.family,
        settings.config.font.size,
    );
    match app::run(&cli, settings, started) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

/// `RUST_LOG` filters as usual; without it meltty logs its own info
/// messages and warnings from everything else.
fn init_logging() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,meltty=info"))
        .format_timestamp_millis()
        .init();
}
