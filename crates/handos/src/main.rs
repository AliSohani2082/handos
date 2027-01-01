#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod bench;
mod calibrate;
mod cli;
mod client;
mod clock;
mod control;
mod daemon;
mod doctor;
mod film;
mod inspect_cmd;
mod layout_cmd;
mod logbook;
mod notice;
mod pkg_cmd;
mod render_cmd;
mod scripts_cmd;
mod studio;
mod trace_cmd;
mod tracker_proc;

use std::{io::IsTerminal as _, path::PathBuf, process::ExitCode, sync::Arc};

use anyhow::{Context, Result};
use clap::Parser;
use cli::{Cli, Command, OnOff, PkgCommand, TraceCommand};
use client::ClientError;
use handos::{
    calibration::Calibration, configure::configure, layout, paths, project::Project,
    settings::Settings,
};
use handos_host::Config;
use handos_platform_wayland::vulkan::Driver;
use handos_script::{Bundle, std_lib::STARTER};
use handos_services::HostServices;
use serde_json::Value;
use tracing_subscriber::{
    EnvFilter, Layer as _, layer::SubscriberExt as _, util::SubscriberInitExt as _,
};

/// `handos` exit codes (CLI spec): 0 ok, 1 error, 2 usage (clap), 3 daemon not running; the
/// script commands add 4 to 6 (`scripts_cmd`).
const NOT_RUNNING: u8 = 3;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let filter = EnvFilter::builder()
        .with_default_directive(tracing::Level::INFO.into())
        .with_env_var("HANDOS_LOG")
        .from_env_lossy();
    let colours = std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(colours)
        .with_filter(filter);
    if let Err(err) = tracing_subscriber::registry()
        .with(stderr)
        .with(logbook::Logbook)
        .try_init()
    {
        eprintln!("handos: logging: {err}");
    }
    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("handos: {}", scripts_cmd::clean(&format!("{err:#}")));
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

/// Picks the Vulkan driver for the overlay on Wayland; must run before any thread exists.
fn select_driver(settings: Option<&Settings>) -> Option<String> {
    std::env::var_os("WAYLAND_DISPLAY")?;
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

/// The host as the user's settings and calibration configure it.
fn user_config(settings: &Settings) -> Config {
    let calibration =
        paths::calibration_file().and_then(|path| Calibration::load(&path).ok().flatten());
    let arrangement = paths::layout_file().and_then(|path| layout::load(&path).ok().flatten());
    configure(settings, calibration.as_ref(), arrangement.as_ref()).0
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
            let path = path?;
            let settings = load_settings(&path)?;
            if !headless {
                select_driver(Some(&settings));
            }
            trace_cmd::replay(
                &file,
                &trace_cmd::ReplayOptions {
                    config: user_config(&settings),
                    bundle: Project::open(&path)?.bundle(&settings, None)?,
                    settings: settings.script_config(),
                    speed,
                    headless,
                    awake,
                },
            )?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Trace {
            command:
                TraceCommand::Render {
                    file,
                    scene,
                    out,
                    events,
                    script,
                    size,
                    desktop,
                    fps,
                    background,
                    camera,
                    captions,
                    awake,
                },
        } => {
            let path = path?;
            let settings = load_settings(&path)?;
            let project = Project::open(&path)?;
            let performance = render_cmd::Performance::read(&file, scene.as_deref())?;
            let bundle = match script.or_else(|| performance.script.clone()) {
                Some(script) => project.bundle(&settings, Some(&script))?,
                None if performance.scenario.is_some() => Bundle::from_source(STARTER),
                None => project.bundle(&settings, None)?,
            };
            let services = HostServices::new(settings.services(&project.paths));
            let (width, height) = bench::parse_size(&size)?;
            let size = [width as u32, height as u32];
            // A choreography is made for the defaults; a recording is of this user.
            let mut config = if performance.made_up {
                Config::default()
            } else {
                user_config(&settings)
            };
            if camera.is_some() {
                render_cmd::follow_picture(&mut config, size);
            }
            render_cmd::render(
                &performance,
                render_cmd::RenderOptions {
                    config,
                    bundle,
                    settings: settings.script_config(),
                    ceilings: settings.ceilings(),
                    awake,
                    size,
                    desktop_height: desktop as f32,
                    fps,
                    behind: match camera {
                        Some(film) => render_cmd::Behind::Camera(film),
                        None => render_cmd::Behind::Background(background),
                    },
                    captions,
                    services: Arc::new(services),
                    out: out.clone(),
                    events: events.clone(),
                },
            )?;
            for written in out.iter().chain(&events) {
                println!("{}", written.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Init { force } => scripts_cmd::init(&path?, force),
        Command::Check { path: script } => scripts_cmd::check(&path?, script.as_deref()),
        Command::Apply {
            path: script,
            watch,
        } => scripts_cmd::apply(&path?, script.as_deref(), watch),
        Command::Preview { path: script, stop } => scripts_cmd::preview(script.as_deref(), stop),
        Command::Rollback => scripts_cmd::rollback(),
        Command::Eval { code } => scripts_cmd::eval(&code),
        Command::Mode { name } => scripts_cmd::mode(name.as_deref()),
        Command::Hud { state } => scripts_cmd::hud(matches!(state, OnOff::On)),
        Command::Logs { follow, lines } => scripts_cmd::logs(follow, lines),
        Command::Inspect { json } => inspect_cmd::run(json),
        Command::Api { types, module } => scripts_cmd::api(types, module.as_deref()),
        Command::Pkg { command } => {
            let path = path?;
            match command {
                PkgCommand::Add { source } => pkg_cmd::add(&path, &source),
                PkgCommand::Remove { name } => pkg_cmd::remove(&path, &name),
                PkgCommand::Update { name } => pkg_cmd::update(&path, name.as_deref()),
                PkgCommand::List => pkg_cmd::list(&path),
            }
        }
        Command::Grant {
            package,
            capability,
        } => pkg_cmd::grant(&path?, &package, &capability),
        Command::Revoke {
            package,
            capability,
        } => pkg_cmd::revoke(&path?, &package, &capability),
    }
}
