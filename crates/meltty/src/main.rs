//! meltty: a fast, GPU-accelerated terminal emulator.
//!
//! The entry point: command line and logging. The application (which
//! loads and watches the configuration) lives in the `meltty_app` library
//! next to this file.
//!
//! The same binary is the image viewer: run as `icat` or `imgcat` (a link
//! to it) or as `meltty icat …`, it hands over to `meltty_icat` before
//! anything else (no logger, no window, no GPU, no application object, so
//! no Dock icon).

use std::process::ExitCode;
use std::time::Instant;

use meltty_app::{app, cli, config, editor, platform, settings, snapshot_mode};

fn main() -> ExitCode {
    let started = Instant::now();
    if let Some((flavor, args)) = meltty_icat::multicall(std::env::args_os()) {
        return ExitCode::from(meltty_icat::run(flavor, args));
    }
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
    if cli.check_config {
        let (report, ok) = config::check(cli.config.as_deref());
        print!("{report}");
        return if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    init_logging();
    if let Some(args) = &cli.settings_snapshot {
        let settings = config::load(cli.config.as_deref());
        return match settings::snapshot::run(args, &settings) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                log::error!("settings snapshot failed: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(args) = &cli.snapshot {
        let settings = config::load(cli.config.as_deref());
        return match snapshot_mode::run(&cli, args, &settings) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                log::error!("snapshot failed: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    // Through a link to meltty.app's binary, the windows would open
    // without the bundle (no icon in the Dock, no notification centre).
    platform::run_from_bundle();
    editor::warm_up();
    match app::run(&cli, started) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // On Wayland without a graphics API that draws there: again
            // under XWayland (does not return then).
            platform::restart_if_no_gpu(&e);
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
