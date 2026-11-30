#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod bench;
mod calibrate;
mod cli;
mod client;
mod control;
mod daemon;
mod doctor;
mod layout_cmd;
mod trace_cmd;
mod tracker_proc;

use std::{path::PathBuf, process::ExitCode};

use anyhow::{Context, Result};
use clap::Parser;
use cli::{Cli, Command, TraceCommand};
use client::ClientError;
use handos::{calibration::Calibration, paths, pipeline::Config, settings::Settings};
use handos_platform_wayland::vulkan::Driver;
use serde_json::Value;
use tracing_subscriber::EnvFilter;

/// `handos` exit codes (CLI spec): 0 ok, 1 error, 2 usage (clap), 3 daemon not running.
const NOT_RUNNING: u8 = 3;

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Err(err) = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::builder()
                .with_default_directive(tracing::Level::INFO.into())
                .with_env_var("HANDOS_LOG")
                .from_env_lossy(),
        )
        .with_writer(std::io::stderr)
        .try_init()
    {
        eprintln!("handos: logging: {err}");
    }
    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("handos: {err:#}");
            match err.downcast_ref::<ClientError>() {
                Some(ClientError::NotRunning(_)) => ExitCode::from(NOT_RUNNING),
                _ => ExitCode::FAILURE,
            }
        }
    }
}

fn config_path(cli: &Cli) -> Result<PathBuf> {
    match &cli.config {
        Some(path) => Ok(path.clone()),
        None => Settings::default_path().context("set HOME or pass --config"),
    }
}

fn load_settings(path: &std::path::Path) -> Result<Settings> {
    Ok(Settings::load(path)?)
}

/// Picks the Vulkan driver; must run before any thread exists.
fn select_driver(settings: Option<&Settings>) -> Option<String> {
    let configured = settings.and_then(|s| s.overlay.vulkan_driver.as_deref());
    #[allow(
        unsafe_code,
        reason = "sets the Vulkan driver env var before threads exist"
    )]
    // SAFETY: called from `run` before anything spawns a thread (the tracing subscriber and
    // settings parsing start none).
    let driver = unsafe { handos_platform_wayland::vulkan::select_driver(configured) };
    Some(describe(&driver))
}

pub fn describe(driver: &Driver) -> String {
    match driver {
        Driver::Preset { var, value } => {
            format!("{var}={} (set by the user)", value.to_string_lossy())
        }
        Driver::Configured(path) => format!("{} (overlay.vulkan_driver)", path.display()),
        Driver::Detected(path) => path.display().to_string(),
        Driver::Undecided { .. } => "every installed driver (no single match)".into(),
    }
}

/// The pipeline as the user's settings and calibration configure it.
fn user_config(settings: &Settings) -> Config {
    let calibration =
        paths::calibration_file().and_then(|path| Calibration::load(&path).ok().flatten());
    let arrangement = paths::layout_file()
        .and_then(|path| handos::layout::Arrangement::load(&path).ok().flatten());
    Config::from_settings(settings, calibration.as_ref(), arrangement.as_ref()).0
}

fn print_mode(result: Value) -> ExitCode {
    match result.get("mode").and_then(Value::as_str) {
        Some(mode) => println!("{mode}"),
        None => println!("{result}"),
    }
    ExitCode::SUCCESS
}

fn run(cli: Cli) -> Result<ExitCode> {
    let path = config_path(&cli);
    match cli.command {
        Command::Daemon {
            record,
            tracker,
            headless,
            replay,
            speed,
        } => {
            let path = path?;
            let settings = load_settings(&path)?;
            let vulkan_driver = (!headless)
                .then(|| select_driver(Some(&settings)))
                .flatten();
            daemon::run(daemon::Options {
                settings,
                config_path: path,
                tracker,
                record,
                headless,
                replay,
                speed,
                vulkan_driver,
            })?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Status => {
            let status = client::call("status", Value::Null)?;
            println!("{}", serde_json::to_string_pretty(&status)?);
            Ok(ExitCode::SUCCESS)
        }
        Command::Toggle => Ok(print_mode(client::call("clutch.toggle", Value::Null)?)),
        Command::Sleep => Ok(print_mode(client::call("clutch.sleep", Value::Null)?)),
        Command::Wake => Ok(print_mode(client::call("clutch.wake", Value::Null)?)),
        Command::Pause => {
            client::call("tracker.pause", Value::Null)?;
            println!("paused");
            Ok(ExitCode::SUCCESS)
        }
        Command::Resume => {
            client::call("tracker.resume", Value::Null)?;
            println!("resumed");
            Ok(ExitCode::SUCCESS)
        }
        Command::Doctor => {
            let path = path?;
            let settings = Settings::load(&path);
            let driver = select_driver(settings.as_ref().ok());
            Ok(doctor::run(&path, settings, driver))
        }
        Command::Bench {
            seconds,
            jitter,
            windows,
            output,
        } => {
            match jitter {
                Some(trace) => {
                    let settings = load_settings(&path?)?;
                    bench::jitter(&trace, windows.as_deref(), &output, user_config(&settings))?;
                }
                None => bench::live(seconds)?,
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Calibrate { seconds, output } => {
            let settings = load_settings(&path?)?;
            calibrate::run(&settings, seconds, output)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Layout => {
            let mut client = client::Client::connect()?;
            layout_cmd::edit(&mut client)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Trace {
            command: TraceCommand::Record { file, seconds },
        } => {
            trace_cmd::record(&file, seconds)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Trace {
            command:
                TraceCommand::Replay {
                    file,
                    speed,
                    headless,
                    awake,
                },
        } => {
            let settings = load_settings(&path?)?;
            if !headless {
                select_driver(Some(&settings));
            }
            trace_cmd::replay(
                &file,
                &trace_cmd::ReplayOptions {
                    config: user_config(&settings),
                    speed,
                    headless,
                    awake,
                },
            )?;
            Ok(ExitCode::SUCCESS)
        }
    }
}
