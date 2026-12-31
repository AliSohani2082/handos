//! `handos doctor` (Task D5): checks what handOs needs, without a daemon. Prints one line per
//! check and exits 1 if a required check fails.

use std::{
    env,
    fmt::Write as _,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::{Duration, Instant},
};

use handos::{
    calibration::Calibration,
    packages::risky_combinations,
    paths,
    settings::{ConfigError, Settings},
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::scripts_cmd;

/// The camera probe runs for two seconds; give it time to start Python and open the device.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// Below this, MediaPipe is starved: usually the room is too dark and exposure grows.
const MIN_CAMERA_FPS: f64 = 24.0;

#[derive(Default)]
struct Report {
    failed: Vec<&'static str>,
}

impl Report {
    fn ok(&mut self, name: &str, detail: impl AsRef<str>) {
        println!("✓ {name}: {}", detail.as_ref());
    }
    fn fail(&mut self, name: &'static str, detail: impl AsRef<str>) {
        println!("✗ {name}: {}", detail.as_ref());
        self.failed.push(name);
    }
    fn warn(&mut self, name: &str, detail: impl AsRef<str>) {
        println!("! {name}: {}", detail.as_ref());
    }
    fn info(&mut self, name: &str, detail: impl AsRef<str>) {
        println!("· {name}: {}", detail.as_ref());
    }
}

pub fn run(
    config: &Path,
    settings: Result<Settings, ConfigError>,
    vulkan_driver: Option<String>,
) -> ExitCode {
    let mut r = Report::default();
    let parses = settings.is_ok();
    let settings = match settings {
        Ok(settings) => {
            let detail = if config.exists() {
                format!("{} parses", config.display())
            } else {
                format!("no {} (defaults)", config.display())
            };
            r.ok("settings", detail);
            settings
        }
        Err(err) => {
            r.fail("settings", err.to_string());
            Settings::default()
        }
    };

    desktop(&mut r, vulkan_driver);
    let tracker = tracker(&mut r, &settings);
    model(&mut r);
    camera(&mut r, &settings, tracker.as_deref());
    calibration(&mut r, &settings);
    // Settings that do not parse have failed above; loading scripts would only repeat it.
    if parses {
        scripts(&mut r, config);
    }
    secrets(&mut r, config);
    providers(&mut r, &settings);
    packages(&mut r, &settings);

    if r.failed.is_empty() {
        println!("all required checks passed");
        ExitCode::SUCCESS
    } else {
        println!("failed: {}", r.failed.join(", "));
        ExitCode::FAILURE
    }
}

fn desktop(r: &mut Report, vulkan_driver: Option<String>) {
    let wayland = if env::var_os("WAYLAND_DISPLAY").is_some() {
        handos_platform_wayland::probe::globals().map_err(|err| err.to_string())
    } else {
        Err("WAYLAND_DISPLAY is unset".into())
    };
    if let Ok(globals) = &wayland
        && global_version(globals, "zwlr_layer_shell_v1").is_some()
        && global_version(globals, "zwlr_virtual_pointer_manager_v1").is_some_and(|v| v >= 2)
    {
        wayland_checks(r, globals);
        vulkan(r, vulkan_driver);
        hyprland(r);
        return;
    }
    let display = if env::var_os("DISPLAY").is_some() {
        handos_platform_x11::probe().map_err(|err| err.to_string())
    } else {
        Err("DISPLAY is unset".into())
    };
    match display {
        Ok(probe) => x11_checks(r, probe),
        Err(x11) => match wayland {
            Ok(globals) => {
                wayland_checks(r, &globals);
                vulkan(r, vulkan_driver);
                hyprland(r);
            }
            Err(wayland) => {
                r.fail("wayland", wayland);
                r.fail("X11", format!("{x11}. The daemon can run with --headless"));
            }
        },
    }
}

fn x11_checks(r: &mut Report, probe: handos_platform_x11::Probe) {
    r.ok("X11", "display reachable");
    if probe.compositor {
        r.ok("compositing manager", "running");
    } else {
        r.warn(
            "compositing manager",
            "off. A compositor improves overlay transparency",
        );
    }
    if probe.xtest {
        r.ok("XTEST", "pointer and keyboard injection available");
    } else {
        r.fail("XTEST", "missing");
    }
    if probe.input_shape {
        r.ok("input shape", "SHAPE 1.1 makes the overlay click-through");
    } else {
        r.fail(
            "input shape",
            "SHAPE 1.1 is required for a click-through overlay",
        );
    }
    let keycodes = format!(
        "{} free for temporary Unicode mappings",
        probe.free_keycodes
    );
    if probe.free_keycodes == 0 {
        r.warn("keycodes", keycodes);
    } else {
        r.ok("keycodes", keycodes);
    }
    r.info("vulkan", "X11 uses the software renderer");
}

fn global_version(globals: &[(String, u32)], name: &str) -> Option<u32> {
    globals
        .iter()
        .filter(|(interface, _)| interface == name)
        .map(|&(_, version)| version)
        .max()
}

fn wayland_checks(r: &mut Report, globals: &[(String, u32)]) {
    r.ok("wayland", "display reachable");
    match global_version(globals, "zwlr_layer_shell_v1") {
        Some(v) => r.ok("layer shell", format!("zwlr_layer_shell_v1 v{v}")),
        None => r.fail(
            "layer shell",
            "zwlr_layer_shell_v1 missing: no overlay possible",
        ),
    }
    match global_version(globals, "zwlr_virtual_pointer_manager_v1") {
        Some(v) if v >= 2 => r.ok(
            "virtual pointer",
            format!("zwlr_virtual_pointer_manager_v1 v{v}"),
        ),
        Some(v) => r.fail(
            "virtual pointer",
            format!(
                "zwlr_virtual_pointer_manager_v1 v{v}; version 2 is needed for per-output motion"
            ),
        ),
        None => r.fail(
            "virtual pointer",
            "zwlr_virtual_pointer_manager_v1 missing: the pointer cannot be driven",
        ),
    }
}

fn vulkan(r: &mut Report, driver: Option<String>) {
    if let Some(driver) = driver {
        r.info("vulkan driver", driver);
    }
    match handos_render::probe_adapter() {
        Ok(name) => r.ok("vulkan adapter", name),
        Err(err) => r.fail("vulkan adapter", err.to_string()),
    }
}

/// `program` as the shell would find it.
pub(crate) fn which(program: &str) -> Option<PathBuf> {
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return is_executable(candidate).then(|| candidate.to_owned());
    }
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn tracker(r: &mut Report, settings: &Settings) -> Option<PathBuf> {
    let program = settings.tracker.command.first()?;
    match which(program) {
        Some(path) => {
            r.ok("tracker", path.display().to_string());
            Some(path)
        }
        None => {
            r.fail(
                "tracker",
                format!(
                    "`{program}` not found on PATH; install it with `uv tool install ./trackers/mediapipe-py`"
                ),
            );
            None
        }
    }
}

fn model(r: &mut Report) {
    let Some(path) = paths::model_file() else {
        r.warn("model", "set HOME to locate the model");
        return;
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(_) => {
            r.warn(
                "model",
                format!(
                    "{} missing; the tracker downloads it on first start",
                    path.display()
                ),
            );
            return;
        }
    };
    let digest = Sha256::digest(&bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        });
    if digest == paths::MODEL_SHA256 {
        r.ok("model", format!("{} (SHA-256 pinned)", path.display()));
    } else {
        r.fail(
            "model",
            format!(
                "{} has SHA-256 {digest}, expected {}; delete it to download again",
                path.display(),
                paths::MODEL_SHA256
            ),
        );
    }
}

fn daemon_running() -> bool {
    paths::control_socket()
        .is_some_and(|path| std::os::unix::net::UnixStream::connect(path).is_ok())
}

fn camera(r: &mut Report, settings: &Settings, tracker: Option<&Path>) {
    let t = &settings.tracker;
    if daemon_running() {
        r.info(
            "camera",
            "skipped: the daemon is running and owns the camera (`handos pause` does not free it for a probe; stop the daemon to test)",
        );
        return;
    }
    if tracker.is_none() {
        r.fail("camera", "not probed: no tracker to probe with");
        return;
    }
    let mut command = Command::new(&t.command[0]);
    command
        .args(&t.command[1..])
        .args(["--probe", "--camera", &t.camera])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            r.fail("camera", format!("cannot run the probe: {err}"));
            return;
        }
    };
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let mut out = String::new();
    let mut err = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut err);
    }
    let Some(status) = status else {
        r.fail(
            "camera",
            format!("{} did not answer within {PROBE_TIMEOUT:?}", t.camera),
        );
        return;
    };
    if !status.success() {
        r.fail("camera", format!("{}: {}", t.camera, err.trim()));
        return;
    }
    let probe: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
    match (probe["fps"].as_f64(), probe["brightness"].as_f64()) {
        (Some(fps), Some(brightness)) if fps < MIN_CAMERA_FPS => r.warn(
            "camera",
            format!(
                "{} at {fps:.1} fps (brightness {brightness:.0}/255): below {MIN_CAMERA_FPS}, likely too dark",
                t.camera
            ),
        ),
        (Some(fps), Some(brightness)) => r.ok(
            "camera",
            format!("{} at {fps:.1} fps, brightness {brightness:.0}/255", t.camera),
        ),
        _ => r.fail("camera", format!("unexpected probe output: {}", out.trim())),
    }
}

fn hyprland(r: &mut Report) {
    if env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        r.info(
            "hyprland",
            "not running under Hyprland: the focused-monitor target falls back to the first output",
        );
        return;
    }
    let output = Command::new("hyprctl")
        .args(["getoption", "ecosystem:enforce_permissions", "-j"])
        .stderr(Stdio::null())
        .output();
    let Some(output) = output.ok().filter(|o| o.status.success()) else {
        r.info("hyprland permissions", "could not ask hyprctl");
        return;
    };
    let value: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    let on = value["bool"]
        .as_bool()
        .or_else(|| value["int"].as_i64().map(|i| i != 0));
    match on {
        Some(true) => r.info(
            "hyprland permissions",
            "enforce_permissions is on: Hyprland asks you when a script first takes a picture of \
             the screen, unless a `screencopy` rule allows it to handos",
        ),
        Some(false) => r.ok("hyprland permissions", "enforce_permissions is off"),
        None => r.info("hyprland permissions", "unknown reply from hyprctl"),
    }
}

fn calibration(r: &mut Report, settings: &Settings) {
    let Some(path) = paths::calibration_file() else {
        return;
    };
    match Calibration::load(&path) {
        Ok(Some(c)) => {
            let [[l, t], [rr, b]] = c.hand_box;
            let mut detail = format!(
                "box [{l:.2}, {t:.2}]–[{rr:.2}, {b:.2}], pinch open {:.2} / closed {:.2} hu",
                c.pinch.open_hu, c.pinch.closed_hu
            );
            if settings.mapping.hand_box.is_some() {
                detail.push_str("; mapping.box in handos.yaml overrides the box");
            }
            r.ok("calibration", detail);
        }
        Ok(None) => r.info(
            "calibration",
            "none yet; run `handos calibrate` for your reach and pinch",
        ),
        Err(err) => r.warn(
            "calibration",
            format!("{err}; run `handos calibrate` again"),
        ),
    }
}

fn scripts(r: &mut Report, config: &Path) {
    match scripts_cmd::load(config, None) {
        Ok(loaded) => r.ok("scripts", scripts_cmd::describe(&loaded).join("; ")),
        Err(message) => r.fail("scripts", message),
    }
}

fn secrets(r: &mut Report, config: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let path = config.with_file_name("secrets.yaml");
    match path.metadata() {
        Ok(details) => {
            let mode = details.permissions().mode() & 0o777;
            if mode & 0o077 == 0 {
                r.ok("secrets", format!("{} has mode {mode:o}", path.display()));
            } else {
                r.fail(
                    "secrets",
                    format!(
                        "{0} has mode {mode:o} and others can read it; run `chmod 600 {0}`",
                        path.display()
                    ),
                );
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            r.info("secrets", "no secrets.yaml");
        }
        Err(err) => r.fail("secrets", format!("{}: {err}", path.display())),
    }
}

fn providers(r: &mut Report, settings: &Settings) {
    for (name, provider) in &settings.providers {
        let Some(program) = provider.command.first() else {
            continue;
        };
        match which(program) {
            Some(path) => r.ok("provider", format!("{name}: {}", path.display())),
            None => r.fail("provider", format!("{name}: `{program}` not found on PATH")),
        }
    }
}

fn packages(r: &mut Report, settings: &Settings) {
    match which("git") {
        Some(path) => r.ok("git", path.display().to_string()),
        None => r.warn("git", "not found; `handos pkg` needs it"),
    }
    for (name, listed) in &settings.packages {
        // What is granted is what can happen.
        for risk in risky_combinations(&listed.allow) {
            r.warn("package", format!("{name} is granted {risk}"));
        }
    }
}
