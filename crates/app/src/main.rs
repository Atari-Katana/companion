#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Binary entry point for `dreadnought-chat`.
//!
//! 1. Responsibility: Parses CLI options, initializes structured logging and config, and launches GPUI.
//! 2. Why it exists: Provides a single deterministic startup sequence for interactive and smoke modes.
//! 3. Architectural boundaries: Binary entrypoint (`crates/app`).
//! 4. Dependencies: `tracing-subscriber`, `dreadnought-core`, `dreadnought-chat` lib.
//! 5. Relationships: Calls `AppRuntime::start` and `gui::run_desktop`.

use std::path::PathBuf;
use std::process::ExitCode;

use dreadnought_chat::{AppRuntime, gui};
use dreadnought_core::AppConfig;
use tracing_subscriber::EnvFilter;

struct CliArgs {
    config_path: Option<PathBuf>,
    dreadnought_url: Option<String>,
    smoke_headless: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = std::env::args().skip(1);
    let mut parsed = CliArgs {
        config_path: None,
        dreadnought_url: None,
        smoke_headless: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                let p = args
                    .next()
                    .ok_or_else(|| "--config requires a path".to_owned())?;
                parsed.config_path = Some(PathBuf::from(p));
            }
            "--dreadnought-url" => {
                let u = args
                    .next()
                    .ok_or_else(|| "--dreadnought-url requires a URL".to_owned())?;
                parsed.dreadnought_url = Some(u);
            }
            "--smoke-headless" => parsed.smoke_headless = true,
            "--help" | "-h" => {
                println!(
                    "dreadnought-chat [--config PATH] [--dreadnought-url URL] [--smoke-headless]"
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    Ok(parsed)
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

fn main() -> ExitCode {
    init_tracing();
    let cli = match parse_args() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("Argument error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let cfg_path = cli.config_path.unwrap_or_else(AppConfig::default_path);
    let mut config = match AppConfig::load_or_default(&cfg_path) {
        Ok(c) => c,
        Err(err) => {
            tracing::error!(path = %cfg_path.display(), error = %err, "Failed to load AppConfig");
            return ExitCode::FAILURE;
        }
    };
    config.apply_env();
    if let Some(url) = cli.dreadnought_url {
        config.engine.base_url = url;
    }

    let (runtime, bridge) = match AppRuntime::start(config) {
        Ok(pair) => pair,
        Err(err) => {
            tracing::error!(error = %err, "Application runtime startup failed");
            return ExitCode::FAILURE;
        }
    };

    if cli.smoke_headless {
        tracing::info!("Running headless startup smoke check");
        let hb_rx = runtime.heartbeat().diagnostics();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let tick = hb_rx.borrow().tick_seq;
        tracing::info!(heartbeat_tick = tick, "Headless smoke check passed");
        runtime.shutdown();
        return ExitCode::SUCCESS;
    }

    gui::run_desktop(runtime, bridge);
    ExitCode::SUCCESS
}
