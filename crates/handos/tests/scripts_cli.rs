//! The script and package commands as a user runs them: the real binary with its own HOME, and a
//! fake daemon on the control socket.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver},
    },
    thread,
    time::Duration,
};

use common::{Home, stop, wait_for};
use serde_json::{Value, json};

/// Something on the control socket that answers as told.
fn fake_daemon(
    home: &Home,
    answer: impl Fn(&str, &Value) -> Reply + Send + Sync + 'static,
) -> Daemon {
    let listener = UnixListener::bind(home.path("run/handos/control.sock")).unwrap();
    let (sender, requests) = mpsc::channel();
    let answer = Arc::new(answer);
    let sender = Arc::new(Mutex::new(sender));
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let (answer, sender) = (answer.clone(), sender.clone());
            thread::spawn(move || {
                let reader = BufReader::new(stream.try_clone().unwrap());
                for line in reader.lines().map_while(Result::ok) {
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let method = request["method"].as_str().unwrap().to_owned();
                    let params = request["params"].clone();
                    let reply = answer(&method, &params);
                    let _ = sender.lock().unwrap().send((method, params));
                    let mut out = String::new();
                    for (method, params) in reply.notes {
                        out += &json!({"jsonrpc": "2.0", "method": method, "params": params})
                            .to_string();
                        out.push('\n');
                    }
                    let mut message = json!({"jsonrpc": "2.0", "id": request["id"]});
                    match reply.result {
                        Ok(result) => message["result"] = result,
                        Err(error) => message["error"] = error,
                    }
                    out += &message.to_string();
                    out.push('\n');
                    if stream.write_all(out.as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
    });
    Daemon { requests }
}

struct Reply {
    notes: Vec<(&'static str, Value)>,
    result: Result<Value, Value>,
}

fn ok(result: Value) -> Reply {
    Reply {
        notes: Vec::new(),
        result: Ok(result),
    }
}

fn error(code: i64, message: &str, data: Value) -> Reply {
    Reply {
        notes: Vec::new(),
        result: Err(json!({"code": code, "message": message, "data": data})),
    }
}

struct Daemon {
    requests: Receiver<(String, Value)>,
}

impl Daemon {
    fn next(&self) -> (String, Value) {
        self.requests
            .recv_timeout(Duration::from_secs(10))
            .expect("the command sent nothing")
    }

    fn received(&self) -> Vec<(String, Value)> {
        self.requests.try_iter().collect()
    }
}

#[test]
fn init_writes_a_project_once_and_it_checks() {
    let home = Home::new();
    let first = home.run(&["init"]);
    assert_eq!(first.code, 0, "{}", first.err);
    for file in [
        "init.luau",
        "handos.yaml",
        "types/handos.d.luau",
        ".luaurc",
        ".vscode/settings.json",
    ] {
        assert!(home.config(file).is_file(), "{file}");
    }
    home.script("-- mine");
    let again = home.run(&["init"]);
    assert!(
        again.out.contains("kept") && !again.out.contains("wrote"),
        "{}",
        again.out
    );
    assert_eq!(
        fs::read_to_string(home.config("init.luau")).unwrap(),
        "-- mine"
    );
    assert_eq!(home.run(&["init", "--force"]).code, 0);
    assert_ne!(
        fs::read_to_string(home.config("init.luau")).unwrap(),
        "-- mine"
    );

    // With the written settings; what the starter does is the standard library's to test.
    home.script("");
    let checked = home.run(&["check"]);
    assert_eq!(checked.code, 0, "{}{}", checked.out, checked.err);
    assert!(checked.out.contains("init: "), "{}", checked.out);
    assert!(checked.out.ends_with("ok\n"), "{}", checked.out);
}

#[test]
fn check_says_where_a_script_is_wrong() {
    let home = Home::new();
    home.script("local h = handos\nlocal x = = 1\n");
    let ran = home.run(&["check"]);
    assert_eq!(ran.code, 4, "{}{}", ran.out, ran.err);
    assert!(ran.err.contains("init.luau:2:"), "{}", ran.err);

    home.script("require('nothing')");
    let ran = home.run(&["check"]);
    assert_eq!(ran.code, 4);
    assert!(
        ran.err.contains("init.luau:1:") && ran.err.contains("modules/nothing.luau"),
        "{}",
        ran.err
    );

    let ran = home.run(&["check", "missing.luau"]);
    assert_eq!(ran.code, 4);
    assert!(ran.err.contains("missing.luau"), "{}", ran.err);

    home.script("");
    home.write(".config/handos/handos.yaml", "pointer: {hnd: left}\n");
    let ran = home.run(&["check"]);
    assert_eq!(ran.code, 4);
    assert!(ran.err.contains("hnd"), "{}", ran.err);
}

#[test]
fn check_lists_what_each_package_declares() {
    let home = Home::new();
    home.write(
        ".local/share/handos/packages/notes/package.yaml",
        "name: notes\nversion: 1\napi: 1\nentry: init.luau\ncapabilities: [audio.record]\n",
    );
    let binding = "handos.on(handos.gesture.pinch({ hand = handos.hand.right, \
                   finger = 'index' }), function() end)\n";
    home.write(".local/share/handos/packages/notes/init.luau", binding);
    home.write(
        ".config/handos/handos.yaml",
        "packages:\n  notes: {source: x}\n  off: {source: y, enabled: false}\n",
    );
    home.script(&format!("{binding}{binding}"));
    let ran = home.run(&["check"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(
        ran.out
            .contains("notes: 1 binding, 0 flows, modes: default; not granted: audio.record"),
        "{}",
        ran.out
    );
    assert!(ran.out.contains("init: 2 bindings"), "{}", ran.out);
    assert!(ran.out.contains("off: disabled"), "{}", ran.out);
}

#[test]
fn type_mistakes_fail_the_check_when_luau_lsp_is_installed() {
    let home = Home::new();
    home.script("local x = 1");
    home.write(
        "bin/luau-lsp",
        "#!/bin/sh\necho \"init.luau(1,1): TypeError: $1 $2\"\nexit 1\n",
    );
    fs::set_permissions(home.path("bin/luau-lsp"), fs::Permissions::from_mode(0o755)).unwrap();
    let ran = home.run(&["check"]);
    assert_eq!(ran.code, 4, "{}", ran.out);
    assert!(
        ran.err.contains("TypeError: analyze --platform=standard"),
        "{}",
        ran.err
    );
}

#[test]
fn commands_that_need_the_daemon_say_when_it_is_not_running() {
    let home = Home::new();
    for args in [
        &["apply"][..],
        &["apply", "--watch"],
        &["preview"],
        &["preview", "--stop"],
        &["rollback"],
        &["eval", "1"],
        &["mode"],
        &["hud", "on"],
        &["logs"],
        &["inspect", "--json"],
    ] {
        let ran = home.run(args);
        assert_eq!(ran.code, 3, "{args:?}: {}", ran.err);
        assert!(ran.err.contains("not running"), "{args:?}: {}", ran.err);
    }
    assert_eq!(home.run(&["hud", "maybe"]).code, 2);
    assert_eq!(home.run(&["preview", "x", "--stop"]).code, 2);
}

#[test]
fn apply_checks_first_and_reports_what_the_daemon_refuses() {
    let home = Home::new();
    let daemon = fake_daemon(&home, |_, params| {
        if params["path"].is_string() {
            error(
                -32001,
                "scripts did not load",
                json!({"package": "init", "message": "init.luau:12: boom",
                       "traceback": "init.luau:12 in the main chunk"}),
            )
        } else {
            ok(json!({"generation": 3, "packages": ["voice-notes", "init"]}))
        }
    });

    home.script("this is not Luau");
    let ran = home.run(&["apply"]);
    assert_eq!(ran.code, 4, "{}", ran.err);
    assert!(daemon.received().is_empty(), "nothing broken is sent");

    home.script("");
    let ran = home.run(&["apply"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(ran.out, "applied generation 3: voice-notes, init\n");
    assert_eq!(daemon.next(), ("scripts.apply".into(), json!({})));

    home.write("work/init.luau", "");
    let ran = home.run(&["apply", "work"]);
    assert_eq!(ran.code, 5, "{}", ran.err);
    assert!(
        ran.err
            .starts_with("init.luau:12: boom\ninit.luau:12 in the main chunk\n"),
        "{}",
        ran.err
    );
    let (_, params) = daemon.next();
    assert_eq!(params["path"], home.path("work").to_str().unwrap());
}

#[test]
fn watching_applies_again_after_a_change() {
    let home = Home::new();
    let daemon = fake_daemon(&home, |_, _| {
        ok(json!({"generation": 1, "packages": ["init"]}))
    });
    home.script("-- one");
    let child = home
        .command(&["apply", "--watch"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    assert_eq!(daemon.next().0, "scripts.apply");
    home.write(".config/handos/modules/new.luau", "return 1");
    assert_eq!(daemon.next().0, "scripts.apply");
    // A broken save is not sent, and the watch goes on to the next one.
    home.script("broken(");
    thread::sleep(Duration::from_millis(1500));
    assert!(daemon.received().is_empty());
    home.script("-- three, mended");
    assert_eq!(daemon.next().0, "scripts.apply");
    stop(child);
}

#[test]
fn the_daemons_answers_are_printed() {
    let home = Home::new();
    let daemon = fake_daemon(&home, |method, params| match method {
        "scripts.rollback" => ok(json!({"generation": 5})),
        "scripts.eval" => match params["code"].as_str().unwrap() {
            "1+1" => ok(json!({"value": "2"})),
            "denied" => error(-32002, "eval:1: capability_denied: no", Value::Null),
            "off" => error(-32003, "`control.eval` is off", Value::Null),
            _ => error(-32002, "eval:1: nope", Value::Null),
        },
        "mode.get" => ok(json!({"mode": "default"})),
        "mode.set" => ok(json!({"mode": params["name"]})),
        "hud.set" => ok(json!({"on": params["on"]})),
        "logs.get" => ok(json!({"lines": [
            {"t": 61.0, "level": "info", "package": "init", "text": "hi\u{1b}[2J"}
        ]})),
        "inspect.get" => ok(json!({"mode": "default", "generation": 2})),
        _ => error(-32601, "unknown method", Value::Null),
    });
    for (args, code, out, err) in [
        (&["rollback"][..], 0, "generation 5", ""),
        (&["eval", "1+1"], 0, "2\n", ""),
        (&["eval", "error"], 1, "", "eval:1: nope"),
        (&["eval", "denied"], 6, "", "capability_denied"),
        (&["eval", "off"], 1, "", "control.eval"),
        (&["mode"], 0, "default\n", ""),
        (&["mode", "draw"], 0, "draw\n", ""),
        (&["hud", "off"], 0, "hud off\n", ""),
        (
            &["logs", "-n", "7"],
            0,
            "00:01:01Z info  init: hi?[2J\n",
            "",
        ),
        (&["inspect", "--json"], 0, "\"generation\": 2", ""),
        (&["inspect"], 0, "mode default | generation 2", ""),
    ] {
        let ran = home.run(args);
        assert_eq!(ran.code, code, "{args:?}: {}", ran.err);
        assert!(ran.out.contains(out), "{args:?}: {:?}", ran.out);
        assert!(ran.err.contains(err), "{args:?}: {:?}", ran.err);
    }
    let sent = daemon.received();
    assert!(
        sent.contains(&("logs.get".into(), json!({"lines": 7}))),
        "{sent:?}"
    );
    assert!(
        sent.contains(&("hud.set".into(), json!({"on": false}))),
        "{sent:?}"
    );
}

#[test]
fn preview_and_followed_logs_print_what_arrives() {
    let home = Home::new();
    let daemon = fake_daemon(&home, |method, _| match method {
        "scripts.preview" => ok(json!({"generation": 4})),
        "logs.get" => ok(json!({"lines": []})),
        "mode.get" => Reply {
            notes: vec![
                (
                    "script.log",
                    json!({"level": "info", "package": "init", "text": "pinched"}),
                ),
                (
                    "script.error",
                    json!({"package": "init", "message": "init.luau:3: oh", "traceback": ""}),
                ),
            ],
            result: Ok(json!({"mode": "default"})),
        },
        _ => ok(json!({})),
    });
    for (args, first) in [
        (&["preview"][..], "scripts.preview"),
        (&["logs", "-f"], "logs.get"),
    ] {
        let mut child = home.command(args).stdout(Stdio::piped()).spawn().unwrap();
        wait_for(&mut child, &["pinched", "error init: init.luau:3: oh"]);
        stop(child);
        let (method, params) = daemon.next();
        assert_eq!(method, "subscribe");
        assert_eq!(params["topics"], json!(["script.log", "script.error"]));
        assert_eq!(daemon.next().0, first);
        daemon.received();
    }
    let ran = home.run(&["preview", "--stop"]);
    assert_eq!(ran.out, "preview stopped\n", "{}", ran.err);
    assert_eq!(
        daemon.next(),
        ("scripts.preview".into(), json!({"stop": true}))
    );
}

#[test]
fn the_api_is_printed_without_a_daemon() {
    let home = Home::new();
    for args in [
        &["api"][..],
        &["api", "--types"],
        &["api", "--std", "pointer"],
    ] {
        assert_eq!(home.run(args).code, 0, "{args:?}");
    }
    let ran = home.run(&["api", "--std", "nope"]);
    assert_eq!(ran.code, 2);
    assert!(ran.err.contains("pointer, clutch"), "{}", ran.err);
}

fn repository(dir: &Path, capabilities: &str) -> String {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("package.yaml"),
        format!(
            "name: notes\nversion: 1.0\napi: 1\nentry: init.luau\n\
             description: \"Notes \\e[31m\"\ncapabilities: {capabilities}\n"
        ),
    )
    .unwrap();
    fs::write(dir.join("init.luau"), "").unwrap();
    for args in [
        &["init", "--quiet"][..],
        &["add", "--all"],
        &["commit", "--quiet", "-m", "one"],
    ] {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    dir.to_str().unwrap().to_owned()
}

#[test]
fn a_package_is_added_granted_listed_and_removed() {
    let home = Home::new();
    let repo = repository(&home.path("notes"), "['net:example.com', input.keyboard]");

    let added = home.run(&["pkg", "add", &repo]);
    assert_eq!(added.code, 0, "{}", added.err);
    for part in [
        "installed notes 1.0",
        "Notes ?[31m",
        "dangerous combination",
        "handos grant notes 'net:example.com'",
    ] {
        assert!(added.out.contains(part), "{part:?}: {}", added.out);
    }
    assert!(!added.out.contains("handos apply"), "no daemon is running");

    let granted = home.run(&["grant", "notes", "input.keyboard"]);
    assert_eq!(granted.code, 0, "{}", granted.err);
    let refused = home.run(&["grant", "notes", "audio.record"]);
    assert_eq!(refused.code, 1);
    assert!(refused.err.contains("does not request"), "{}", refused.err);

    let listed = home.run(&["pkg", "list"]);
    assert!(listed.out.contains("notes 1.0"), "{}", listed.out);
    assert!(
        listed.out.contains("allowed: input.keyboard"),
        "{}",
        listed.out
    );
    assert!(
        listed.out.contains("not granted: net:example.com"),
        "{}",
        listed.out
    );
    let updated = home.run(&["pkg", "update"]);
    assert!(
        updated.out.contains("notes: up to date"),
        "{}{}",
        updated.out,
        updated.err
    );
    assert_eq!(home.run(&["check"]).code, 0);

    fake_daemon(&home, |_, _| ok(json!({})));
    let revoked = home.run(&["revoke", "notes", "input.keyboard"]);
    assert!(revoked.out.contains("handos apply"), "{}", revoked.out);
    assert_eq!(home.run(&["pkg", "remove", "notes"]).code, 0);
    assert!(home.run(&["pkg", "list"]).out.contains("no packages"));
    assert_eq!(home.run(&["pkg", "remove", "notes"]).code, 1);
}

#[test]
fn doctor_reports_secrets_providers_packages_and_scripts() {
    let home = Home::new();
    home.write(".config/handos/secrets.yaml", "KEY: value\n");
    fs::set_permissions(
        home.config("secrets.yaml"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    home.write(
        ".config/handos/handos.yaml",
        "tracker: {command: [no-such-tracker]}\n\
         providers: {stt: {command: [sh]}, llm: {command: [no-such-program]}}\n",
    );
    home.script("nope(");
    let ran = home.run(&["doctor"]);
    assert_eq!(ran.code, 1);
    for part in [
        "✗ scripts: init.luau:1:",
        "✗ secrets:",
        "chmod 600",
        "✓ provider: stt:",
        "✗ provider: llm: `no-such-program` not found",
        "✓ git:",
    ] {
        assert!(ran.out.contains(part), "{part:?}:\n{}", ran.out);
    }
}
