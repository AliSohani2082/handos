//! The real daemon with scripts, driven by the command line as a user would.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::{
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use common::{Home, stop, wait_for};
use serde_json::Value;

struct Daemon<'a> {
    home: &'a Home,
    child: Child,
}

impl Drop for Daemon<'_> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if thread::panicking() {
            eprintln!("{}", self.log());
        }
    }
}

impl<'a> Daemon<'a> {
    /// Starts it and waits until scripts run.
    fn start(home: &'a Home, args: &[&str]) -> Self {
        // A tracker that sees nobody and says nothing. It comes before one that is really installed.
        let tracker = home.path("bin/handos-tracker");
        fs::write(&tracker, "#!/bin/sh\nexec sleep 1000\n").unwrap();
        fs::set_permissions(&tracker, fs::Permissions::from_mode(0o700)).unwrap();
        let log = File::create(home.path("daemon.log")).unwrap();
        let child = home
            .command(&["daemon", "--headless"])
            .args(args)
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        let daemon = Self { home, child };
        daemon.until(|status| status["generation"].is_number());
        daemon
    }

    fn log(&self) -> String {
        fs::read_to_string(self.home.path("daemon.log")).unwrap_or_default()
    }

    fn status(&self) -> Value {
        let ran = self.home.run(&["status"]);
        serde_json::from_str(&ran.out).unwrap_or_default()
    }

    #[track_caller]
    fn until(&self, done: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let status = self.status();
            if done(&status) {
                return status;
            }
            assert!(Instant::now() < deadline, "{status:#}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Waits for a line among what the scripts printed.
    #[track_caller]
    fn printed(&self, wanted: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let ran = self.home.run(&["logs", "-n", "1000"]);
            if ran.out.contains(wanted) {
                return ran.out;
            }
            assert!(Instant::now() < deadline, "no {wanted:?} in {}", ran.out);
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn signal(&self, name: &str) {
        let pid = self.child.id().to_string();
        assert!(
            Command::new("kill")
                .args([name, &pid])
                .status()
                .unwrap()
                .success()
        );
    }

    fn end(&mut self, signal: &str) {
        self.signal(signal);
        self.child.wait().unwrap();
    }
}

#[test]
fn scripts_are_applied_refused_and_rolled_back() {
    let home = Home::new();
    home.script("print('the first')");
    let daemon = Daemon::start(&home, &[]);
    daemon.printed("the first");

    home.script("print('the second')");
    let applied = home.run(&["apply"]);
    assert_eq!(applied.code, 0, "{}", applied.err);
    assert_eq!(applied.out, "applied generation 2: init\n");
    daemon.printed("the second");

    // It loads in `check`, which has no such window, and fails in the daemon.
    home.script("print('broken')\nerror('on ' .. handos.outputs()[1].name)");
    let refused = home.run(&["apply"]);
    assert_eq!(refused.code, 4, "{}{}", refused.out, refused.err);
    assert!(refused.err.contains("init.luau:2:"), "{}", refused.err);
    assert_eq!(daemon.status()["generation"], 2);

    let back = home.run(&["rollback"]);
    assert_eq!(back.code, 0, "{}", back.err);
    let log = daemon.printed("the second");
    assert_eq!(log.matches("the first").count(), 2, "{log}");
}

#[test]
fn a_broken_script_at_the_start_leaves_something_that_works() {
    let home = Home::new();
    home.script("local x = = 1");
    let daemon = Daemon::start(&home, &[]);
    let log = daemon.log();
    assert!(log.contains("init.luau:1:"), "{log}");
    // The starter, so that there is a pointer and a way to sleep.
    let state = home.run(&["inspect", "--json"]);
    let state: Value = serde_json::from_str(&state.out).unwrap();
    let triggers = state["triggers"].as_array().unwrap();
    let places: Vec<&str> = triggers
        .iter()
        .filter_map(|trigger| trigger["place"].as_str())
        .collect();
    assert!(
        places.iter().any(|place| place.contains("pointer")),
        "{places:?}"
    );
    drop(daemon);

    // Scripts that worked once are better than the starter.
    home.script("print('it works')");
    let mut daemon = Daemon::start(&home, &[]);
    daemon.printed("it works");
    daemon.end("-TERM");
    drop(daemon);
    home.script("local x = = 1");
    let daemon = Daemon::start(&home, &[]);
    daemon.printed("it works");
}

#[test]
fn a_crash_right_after_an_apply_brings_the_scripts_before_back() {
    let home = Home::new();
    home.script("print('the old ones')");
    let mut daemon = Daemon::start(&home, &[]);
    daemon.end("-TERM");
    drop(daemon);

    let mut daemon = Daemon::start(&home, &[]);
    home.script("print('the new ones')");
    assert_eq!(home.run(&["apply"]).code, 0);
    daemon.end("-KILL");
    drop(daemon);

    let daemon = Daemon::start(&home, &[]);
    let printed = daemon.printed("the old ones");
    assert!(!printed.contains("the new ones"), "{printed}");
    assert!(daemon.log().contains("ended abruptly"), "{}", daemon.log());
    // Applying is how to insist.
    assert_eq!(home.run(&["apply"]).code, 0);
    daemon.printed("the new ones");
}

#[test]
fn a_preview_ends_with_its_command() {
    let home = Home::new();
    home.script("print('mine')");
    let daemon = Daemon::start(&home, &[]);
    home.write(
        "try/init.luau",
        "handos.on_ready(function()
            print('trying')
            handos.desktop.key('ctrl+c')
        end)",
    );
    let mut preview = home
        .command(&["preview", "try"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for(&mut preview, &["trying", "ctrl+c"]);
    assert_eq!(daemon.status()["preview"], true);
    // One that does not load leaves the first alone, and with it who it belongs to.
    home.write(
        "wrong/init.luau",
        "error('on ' .. handos.desktop.outputs()[1].name)",
    );
    let refused = home.run(&["preview", "wrong"]);
    assert_eq!(refused.code, 5, "{}{}", refused.out, refused.err);
    assert_eq!(daemon.status()["preview"], true);
    stop(preview);
    daemon.until(|status| status["preview"] == false);
    assert_eq!(home.run(&["apply"]).code, 0);
}

#[test]
fn modes_and_code_from_the_command_line() {
    let home = Home::new();
    home.script("handos.mode.define('drawing', {})\nanswer = 42");
    let daemon = Daemon::start(&home, &[]);
    assert_eq!(home.run(&["mode"]).out, "sleep\n");
    let set = home.run(&["mode", "drawing"]);
    assert_eq!(set.code, 0, "{}", set.err);
    assert_eq!(home.run(&["mode"]).out, "drawing\n");
    assert_ne!(home.run(&["mode", "nothing"]).code, 0);
    assert_eq!(daemon.status()["mode"], "drawing");

    assert_eq!(home.run(&["eval", "6 * 7"]).out, "42\n");
    let wrong = home.run(&["eval", "error('no')"]);
    assert_eq!(wrong.code, 1, "{}", wrong.err);
    assert!(wrong.err.contains("no"), "{}", wrong.err);

    // Settings count from the next apply on.
    home.write(".config/handos/handos.yaml", "control: { eval: false }\n");
    assert_eq!(home.run(&["apply"]).code, 0);
    let off = home.run(&["eval", "6 * 7"]);
    assert_eq!(off.code, 1);
    assert!(off.err.contains("control.eval"), "{}", off.err);
    // The mode is still there after an apply.
    assert_eq!(home.run(&["mode"]).out, "drawing\n");
}

#[test]
fn recorded_hands_reach_a_script() {
    let home = Home::new();
    home.script(
        "local n = 0
        handos.on(handos.gesture.pinch({ hand = handos.hand.right }), function()
            n += 1
            print('pinch ' .. n)
        end)",
    );
    let trace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../traces/click-good.htrace");
    let trace = trace.to_str().unwrap();
    let daemon = Daemon::start(&home, &["--replay", trace, "--speed", "2"]);
    assert_eq!(home.run(&["wake"]).code, 0);
    // The first ones come after eight seconds of the recording.
    daemon.printed("pinch 3");
    let state = home.run(&["inspect", "--json"]);
    let state: Value = serde_json::from_str(&state.out).unwrap();
    assert_eq!(state["mode"], "default");
    assert!(
        state["hands"]
            .as_array()
            .is_some_and(|hands| !hands.is_empty())
    );
}

/// Whatever the computer does in the meantime, for a script the hands move as fast as they did.
#[test]
fn a_replay_waits_for_a_slow_computer() {
    let home = Home::new();
    home.write(
        "pinch.json",
        r#"{
            "title": "A long pinch", "about": "", "steps": [], "expect": [],
            "right": [
                { "t": 0.0, "at": [0.5, 0.6] },
                { "t": 1.0 },
                { "t": 1.4, "tip": [0.5, 0.5], "pose": "ready" },
                { "t": 1.5 },
                { "t": 1.6, "tip": [0.5, 0.5], "pose": "pinch" },
                { "t": 3.6 },
                { "t": 3.7, "tip": [0.5, 0.5], "pose": "ready" },
                { "t": 4.5 }
            ]
        }"#,
    );
    home.script(
        "handos.std.setup({ pointer = false, items = false }) -- the open hand wakes it
        local from, ticks = 0, 0
        handos.every(1 / 60, function() ticks += 1 end)
        handos.on(handos.gesture.pinch({ hand = 'right' }), {
            began = function()
                from, ticks = handos.time(), 0
                print('pinched')
            end,
            ended = function()
                print(string.format('let go after %.2f %d', handos.time() - from, ticks))
            end,
        })",
    );
    let daemon = Daemon::start(&home, &["--replay", "pinch.json"]);
    daemon.printed("pinched");
    daemon.signal("-STOP");
    thread::sleep(Duration::from_millis(2500));
    daemon.signal("-CONT");
    let log = daemon.printed("let go after");
    let (_, after) = log.split_once("let go after ").unwrap();
    let mut numbers = after.split_whitespace();
    let mut next = || numbers.next().unwrap().parse::<f32>().unwrap();
    let (seconds, ticks) = (next(), next());
    assert!((1.9..2.15).contains(&seconds), "{log}");
    assert!((ticks / seconds - 60.0).abs() < 2.0, "{log}");
}

/// One script that does not come back stops itself, not the daemon.
#[test]
fn a_script_that_hangs_is_cut_short() {
    let home = Home::new();
    home.script("handos.every(0.2, function() print('still here') end)");
    let daemon = Daemon::start(&home, &[]);
    home.write(
        "hang.luau",
        "handos.after(0.1, function() while true do end end)
        handos.every(0.2, function() print('and me') end)",
    );
    let applied = home.run(&["apply", "hang.luau"]);
    assert_eq!(applied.code, 0, "{}", applied.err);
    daemon.printed("and me");
    let log = daemon.log();
    assert!(log.contains("hang.luau:1:"), "{log}");
}
