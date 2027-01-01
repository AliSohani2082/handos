//! Binary-level tests: exit codes, settings errors, `doctor`, and the control socket against a
//! headless daemon replaying a trace (Tasks D1, D3, D5, D7).
#![allow(
    clippy::expect_used,
    unsafe_code,
    reason = "tests fail loudly on setup errors and call libc to signal the daemon"
)]

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// A private set of XDG directories, so no test touches the user's files or daemon.
struct Env {
    root: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp dir");
        for dir in ["run", "config", "state", "data"] {
            fs::create_dir(root.path().join(dir)).expect("mkdir");
        }
        Self { root }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn handos(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_handos"));
        cmd.env("XDG_RUNTIME_DIR", self.path("run"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("HOME", self.root.path())
            .env("HANDOS_LOG", "info")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.handos().args(args).output().expect("run handos")
    }

    fn control(&self) -> PathBuf {
        self.path("run/handos/control.sock")
    }
}

fn trace(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../traces")
        .join(name)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Daemon {
    fn start(env: &Env, args: &[&str]) -> Self {
        let child = env
            .handos()
            .arg("daemon")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start daemon");
        let daemon = Self(child);
        let deadline = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(env.control()).is_err() {
            assert!(
                Instant::now() < deadline,
                "the control socket never came up"
            );
            thread::sleep(Duration::from_millis(20));
        }
        daemon
    }

    fn terminate(mut self) -> std::process::ExitStatus {
        // SAFETY: the test owns this running child process.
        assert_eq!(
            unsafe { libc::kill(self.0.id() as libc::pid_t, libc::SIGTERM) },
            0
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.0.try_wait().expect("poll daemon") {
                return status;
            }
            assert!(Instant::now() < deadline, "daemon ignored SIGTERM");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A raw JSON-RPC client, independent of the CLI's.
struct Rpc {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    id: u64,
}

impl Rpc {
    fn connect(env: &Env) -> Self {
        let stream = UnixStream::connect(env.control()).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .expect("timeout");
        Self {
            reader: BufReader::new(stream.try_clone().expect("clone")),
            writer: stream,
            id: 0,
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let line = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        writeln!(self.writer, "{line}").expect("send");
        loop {
            let mut reply = String::new();
            self.reader.read_line(&mut reply).expect("reply");
            let value: Value = serde_json::from_str(&reply).expect("json reply");
            if value["id"] == json!(self.id) {
                return value;
            }
        }
    }

    /// Sends a request without waiting for its response.
    fn send(&mut self, method: &str, params: Value) {
        self.id += 1;
        let line = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        writeln!(self.writer, "{line}").expect("send");
    }

    fn next_line(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).expect("line");
        serde_json::from_str(&line).expect("json line")
    }
}

#[test]
fn client_commands_exit_3_without_a_daemon() {
    let env = Env::new();
    for command in [
        &["status"][..],
        &["toggle"],
        &["pause"],
        &["trace", "record", "x.htrace"],
    ] {
        let out = env.run(command);
        assert_eq!(
            out.status.code(),
            Some(3),
            "{command:?}: {}",
            text(&out.stderr)
        );
        assert!(
            text(&out.stderr).contains("not running"),
            "{}",
            text(&out.stderr)
        );
    }
    // Usage errors are clap's exit code 2.
    assert_eq!(env.run(&["frobnicate"]).status.code(), Some(2));
}

#[test]
fn a_bad_settings_file_stops_the_daemon_with_the_offending_line() {
    let env = Env::new();
    let bad = env.path("bad.yaml");
    fs::write(&bad, "pointer:\n  hand: right\n  scrol_gain: 2\n").expect("write");
    let out = env.run(&[
        "--config",
        bad.to_str().expect("utf-8"),
        "daemon",
        "--headless",
    ]);
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("scrol_gain"), "{stderr}");
    assert!(stderr.contains("bad.yaml"), "{stderr}");

    fs::write(&bad, "limits:\n  memory_mb: 64\n").expect("write");
    let out = env.run(&[
        "--config",
        bad.to_str().expect("utf-8"),
        "daemon",
        "--headless",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("memory_mb"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn doctor_fails_and_names_the_missing_display() {
    let env = Env::new();
    let config = env.path("config/handos/handos.yaml");
    fs::create_dir_all(config.parent().expect("parent")).expect("mkdir");
    fs::write(
        &config,
        "tracker:\n  command: [handos-tracker-that-does-not-exist]\n",
    )
    .expect("write");
    let out = env
        .handos()
        .arg("doctor")
        .env("WAYLAND_DISPLAY", "nonexistent")
        .output()
        .expect("run doctor");
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("✗ wayland"), "{stdout}");
    assert!(stdout.contains("✗ tracker"), "{stdout}");
    assert!(stdout.contains("✓ settings"), "{stdout}");
    assert!(stdout.contains("failed: "), "{stdout}");
}

#[test]
fn doctor_probes_the_camera_with_the_best_tracker_that_is_installed() {
    let env = Env::new();
    let bin = env.path("bin");
    fs::create_dir(&bin).expect("mkdir");
    let install = |name: &str, fps: u32| {
        let probe = format!("#!/bin/sh\necho '{{\"fps\": {fps}, \"brightness\": 90}}'\n");
        fs::write(bin.join(name), probe).expect("write");
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o700)).expect("chmod");
    };
    let doctor = |expected: &[&str]| {
        let mut command = env.handos();
        let out = command.arg("doctor").env("PATH", &bin).output();
        let said = text(&out.expect("run doctor").stdout);
        for line in expected {
            assert!(said.contains(line), "{line:?} is missing:\n{said}");
        }
    };
    doctor(&[
        "✗ tracker: `handos-tracker` not found on PATH; install it with `cargo install",
        "✗ camera: not probed",
    ]);
    install("handos-tracker-mp", 28);
    doctor(&[
        "/bin/handos-tracker-mp\n",
        "· tracker: `handos-tracker` needs much less memory",
        "✓ camera: /dev/video0 at 28.0 fps",
    ]);
    install("handos-tracker", 30);
    doctor(&["/bin/handos-tracker\n", "✓ camera: /dev/video0 at 30.0 fps"]);
}

#[test]
fn a_headless_daemon_answers_on_the_control_socket() {
    let env = Env::new();
    let palm = trace("palm-good.htrace");
    let daemon = Daemon::start(
        &env,
        &["--headless", "--replay", palm.to_str().expect("utf-8")],
    );

    let out = env.run(&["status"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let status: Value = serde_json::from_slice(&out.stdout).expect("status is JSON");
    assert_eq!(status["mode"], "sleep");
    assert_eq!(status["tracker"]["state"], "replay");
    assert_eq!(status["calibration"]["box"]["source"], "default");

    let mut rpc = Rpc::connect(&env);
    assert_eq!(
        rpc.call("subscribe", json!({"topics": ["mode.changed"]}))["result"]["topics"],
        json!(["mode.changed"])
    );
    let out = env.run(&["wake"]);
    assert_eq!(text(&out.stdout).trim(), "default");
    let note = rpc.next_line();
    assert_eq!(note["method"], "mode.changed");
    assert_eq!(note["params"]["mode"], "default");
    assert_eq!(text(&env.run(&["toggle"]).stdout).trim(), "sleep");

    assert_eq!(env.run(&["pause"]).status.code(), Some(0));
    assert_eq!(rpc.call("status", Value::Null)["result"]["paused"], true);
    assert_eq!(env.run(&["resume"]).status.code(), Some(0));

    assert_eq!(
        rpc.call("no.such.method", Value::Null)["error"]["code"],
        -32601
    );
    assert_eq!(
        rpc.call("calibrate.run", json!({"seconds": 99}))["error"]["code"],
        -32602
    );
    assert_eq!(
        rpc.call("trace.record", json!({"path": "relative.htrace"}))["error"]["code"],
        -32602
    );

    let status = daemon.terminate();
    assert!(status.success(), "{status}");
    assert!(!env.control().exists(), "control socket left behind");
}

#[test]
fn calibration_runs_hands_free_and_a_disconnect_cancels_it() {
    let env = Env::new();
    // The click recording rests the open right hand between clicks: a still hand for the
    // centre step. It never reaches the left edge, so the run stays at step 2.
    let clicks = trace("click-good.htrace");
    let _daemon = Daemon::start(
        &env,
        &["--headless", "--replay", clicks.to_str().expect("utf-8")],
    );
    let mut rpc = Rpc::connect(&env);
    // Headless: no outputs to number or draw on.
    let identified = rpc.call("calibrate.identify", Value::Null);
    assert_eq!(identified["result"]["outputs"], json!([]), "{identified}");
    assert_eq!(
        rpc.call("calibrate.run", json!({"output": "DP-9"}))["error"]["code"],
        -32602,
        "an unknown output is refused"
    );

    rpc.send("calibrate.run", json!({"seconds": 0.5}));
    let mut events = Vec::new();
    while !events.iter().any(|e: &Value| e["event"] == "captured") {
        let note = rpc.next_line();
        assert_eq!(note["method"], "calibrate.progress", "{note}");
        events.push(note["params"].clone());
    }
    assert_eq!(events[0]["event"], "step");
    assert_eq!(events[0]["step"], "centre");
    assert_eq!(events[0]["total"], 7);
    let captured = events.last().expect("captured");
    assert_eq!(captured["step"], "centre");
    let x = captured["value"].as_f64().expect("value");
    assert!((0.0..=1.0).contains(&x), "{captured}");

    // A second client cannot start another calibration meanwhile.
    let mut other = Rpc::connect(&env);
    assert_eq!(
        other.call("calibrate.identify", Value::Null)["error"]["code"],
        -32000
    );
    // Ctrl-C in `handos calibrate` closes its connection: the session ends.
    drop(rpc);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let reply = other.call("calibrate.identify", Value::Null);
        if reply.get("result").is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the session outlived its client: {reply}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn reload_applies_a_calibration_file() {
    let env = Env::new();
    let palm = trace("palm-good.htrace");
    let _daemon = Daemon::start(
        &env,
        &["--headless", "--replay", palm.to_str().expect("utf-8")],
    );
    let file = env.path("state/handos/calibration.yaml");
    fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    fs::write(
        &file,
        "version: 2\nbox: [[0.25, 0.2], [0.75, 0.7]]\npinch: {space: local, open_hu: 1.1, closed_hu: 0.12}\nmeasured_at: 0\n",
    )
    .expect("write calibration");
    let mut rpc = Rpc::connect(&env);
    let applied = rpc.call("calibrate.reload", Value::Null);
    assert_eq!(
        applied["result"]["box"]["source"], "calibration.yaml",
        "{applied}"
    );
    let open = applied["result"]["pinch"]["open_hu"]
        .as_f64()
        .expect("open_hu");
    assert!((open - 1.1).abs() < 1e-6, "{applied}");

    // A saved arrangement becomes the pointer's target once reloaded.
    fs::write(
        env.path("state/handos/layout.yaml"),
        "version: 1\nscreens:\n  - {name: HDMI-A-1, x: 0, y: 0, width: 597, height: 336}\n  - {name: eDP-1, x: 143, y: 336, width: 310, height: 174}\n",
    )
    .expect("write layout");
    let reloaded = rpc.call("layout.reload", Value::Null);
    assert_eq!(reloaded["result"]["arranged"], true, "{reloaded}");
    let status = rpc.call("status", Value::Null);
    assert_eq!(status["result"]["layout"]["target"], "all-outputs");
    assert_eq!(status["result"]["layout"]["screens"][1]["name"], "eDP-1");
    // The preview needs screens; headless, it draws nothing but holds the session.
    assert_eq!(
        rpc.call("layout.preview", json!({}))["error"]["code"],
        -32602
    );
    let preview = rpc.call(
        "layout.preview",
        json!({"screens": status["result"]["layout"]["screens"], "selected": "eDP-1"}),
    );
    assert!(preview["result"].is_null(), "{preview}");
}
