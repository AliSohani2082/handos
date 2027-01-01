//! The real daemon and the tracker process it looks after.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    unsafe_code,
    reason = "tests fail loudly on setup errors and call libc to signal the daemon"
)]

mod common;

use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

use common::Home;
use serde_json::Value;

struct Daemon(Child);

impl Daemon {
    fn start(home: &Home, tracker: &Path, args: &[&str]) -> Self {
        let child = home
            .command(&["daemon", "--headless", "--tracker"])
            .arg(tracker)
            .args(args)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }

    fn signal(&self, signal: libc::c_int) {
        // SAFETY: the test owns this running child process.
        let sent = unsafe { libc::kill(self.0.id() as libc::pid_t, signal) };
        assert_eq!(sent, 0);
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A tracker that is only as good as its test needs it to be.
fn tracker(home: &Home, code: &str) -> PathBuf {
    let path = home.path("bin/tracker");
    let start = "#!/usr/bin/env python3\n\
        import json, os, socket, struct, sys, time\n\
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)\n\
        sock.connect(sys.argv[2])\n\
        def frame(seq):\n    \
            now = time.monotonic_ns() // 1000\n    \
            sock.send(struct.pack('<BBBBxIQQ', 1, 1, 0, 0, seq, now, now))\n";
    fs::write(&path, format!("{start}{code}")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[track_caller]
fn until<T>(what: &str, seconds: u64, mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < deadline, "never {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn daemon_records_valid_packets_and_releases_runtime_socket() {
    let home = Home::new();
    // A bad packet, a frame, and the same frame again.
    let tracker = tracker(
        &home,
        "sock.send(b'\\xff')\n\
         now = time.monotonic_ns() // 1000\n\
         for _ in range(2):\n    \
             sock.send(struct.pack('<BBBBxIQQ', 1, 1, 0, 0, 0, now, now))\n\
         time.sleep(100)\n",
    );
    let trace = home.path("live.htrace");
    let mut daemon = Daemon::start(&home, &tracker, &["--record", trace.to_str().unwrap()]);
    let size = || fs::metadata(&trace).map_or(0, |meta| meta.len());
    until("recorded", 20, || (size() >= 45).then_some(()));

    let second = home.run(&["daemon", "--headless"]);
    assert_ne!(second.code, 0);
    assert!(
        second.err.contains("daemon already running"),
        "{}",
        second.err
    );

    daemon.signal(libc::SIGTERM);
    let status = until("stopped", 10, || daemon.0.try_wait().unwrap());
    assert!(status.success());
    assert!(!home.path("run/handos/tracker.sock").exists());
    assert_eq!(size(), 45, "one frame");
}

#[test]
fn a_short_recording_waits_for_the_camera_to_reopen_then_returns_to_off() {
    let home = Home::new();
    home.write(".config/handos/handos.yaml", "clutch: {wake: hotkey}\n");
    let tracker = tracker(
        &home,
        r#"
seq = 0
while packet := sock.recv(65537):
    asked = json.loads(packet[1:])
    if asked["type"] == "shutdown":
        break
    mode = asked["mode"]
    with open("rates", "a") as log:
        print(mode, file=log)
    status = {"type": "status", "mode": mode, "fps": asked.get("fps", 0), "infer_ms": 0, "dropped": 0}
    sock.send(b"\x02" + json.dumps(status).encode())
    if mode == "active":
        time.sleep(0.18)
        seq += 1
        frame(seq)
"#,
    );
    let _daemon = Daemon::start(&home, &tracker, &[]);
    let rates = || fs::read_to_string(home.path("rates")).unwrap_or_default();
    until("camera off", 10, || {
        let status: Value = serde_json::from_str(&home.run(&["status"]).out).ok()?;
        (status["tracker"]["state"] == "off").then_some(())
    });
    // First start a tracker, then ask the running tracker to reopen the camera.
    for attempt in 1..=2 {
        let trace = home.path(&format!("short-{attempt}.htrace"));
        let result = home.run(&[
            "trace",
            "record",
            trace.to_str().unwrap(),
            "--seconds",
            "0.1",
        ]);
        assert_eq!(result.code, 0, "{}", result.err);
        let mut reader =
            handos_proto::trace::TraceReader::new(fs::File::open(trace).unwrap()).unwrap();
        let mut packet = Vec::new();
        let mut frames = 0;
        while reader.read_packet(&mut packet).unwrap() {
            if packet.first() == Some(&handos_proto::MSG_FRAME) {
                frames += 1;
            }
        }
        assert_eq!(frames, 1);
        until("camera off again", 5, || {
            (rates() == "active\noff\n".repeat(attempt)).then_some(())
        });
    }
}

#[test]
fn a_recording_gets_every_picture() {
    let home = Home::new();
    // It says that it is as fast as it was asked to be.
    let tracker = tracker(
        &home,
        r#"
sock.settimeout(0.05)
seq = 0
while True:
    try:
        asked = json.loads(sock.recv(65537)[1:])
        status = {"type": "status", "mode": asked["mode"], "fps": asked["fps"], "infer_ms": 0, "dropped": 0}
        sock.send(b"\x02" + json.dumps(status).encode())
    except TimeoutError:
        pass
    seq += 1
    frame(seq)
"#,
    );
    let _daemon = Daemon::start(&home, &tracker, &[]);
    let asked = |fps: f64| {
        until(&format!("asked for {fps} pictures a second"), 20, || {
            let status: Value = serde_json::from_str(&home.run(&["status"]).out).ok()?;
            (status["tracker"]["fps"].as_f64() == Some(fps)).then_some(())
        });
    };
    asked(5.0);
    let trace = home.path("hands.htrace");
    let mut recording = home
        .command(&["trace", "record", trace.to_str().unwrap(), "--seconds", "2"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    asked(30.0);
    assert!(recording.wait().unwrap().success());
    asked(5.0);
}

#[test]
fn handos_ends_in_order_with_its_terminal_unless_nohup_is_in_between() {
    for nohup in [false, true] {
        let home = Home::new();
        let tracker = tracker(&home, "time.sleep(100)\n");
        let mut command = home.command(&["daemon", "--headless", "--tracker"]);
        command.arg(tracker).stdout(Stdio::null());
        if nohup {
            let ignore = || {
                // SAFETY: `signal` may be called between `fork` and `exec`.
                unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
                Ok(())
            };
            // SAFETY: as above.
            unsafe { command.pre_exec(ignore) };
        }
        let mut daemon = Daemon(command.spawn().unwrap());
        until("ready", 20, || {
            (home.run(&["status"]).code == 0).then_some(())
        });
        daemon.signal(libc::SIGHUP);
        if nohup {
            thread::sleep(Duration::from_millis(500));
            assert_eq!(home.run(&["status"]).code, 0);
        } else {
            let status = until("stopped", 10, || daemon.0.try_wait().unwrap());
            assert!(status.success(), "{status}");
        }
    }
}

#[test]
fn a_paused_handos_makes_sure_that_the_camera_is_closed() {
    for polite in [true, false] {
        let home = Home::new();
        let tracker = tracker(
            &home,
            &format!(
                "polite = {}\n{}",
                if polite { "True" } else { "False" },
                r#"
sock.settimeout(0.05)
mode, seq = "active", 0
while True:
    try:
        mode = json.loads(sock.recv(65537)[1:])["mode"]
    except TimeoutError:
        pass
    if mode == "off" and polite:
        status = {"type": "status", "mode": "off", "fps": 0, "infer_ms": 0, "dropped": 0}
        sock.send(b"\x02" + json.dumps(status).encode())
    else:
        seq += 1
        frame(seq)
"#
            ),
        );
        let _daemon = Daemon::start(&home, &tracker, &[]);
        let seen = || -> Option<(String, Option<u64>, u64)> {
            let status: Value = serde_json::from_str(&home.run(&["status"]).out).ok()?;
            let tracker = &status["tracker"];
            Some((
                tracker["state"].as_str()?.into(),
                tracker["pid"].as_u64(),
                tracker["frames"].as_u64()?,
            ))
        };
        let first = until("saw frames", 20, || {
            seen().and_then(|(_, pid, frames)| pid.filter(|_| frames > 2))
        });

        assert_eq!(home.run(&["pause"]).code, 0);
        if polite {
            thread::sleep(Duration::from_secs(5));
        } else {
            until("stopped it", 10, || {
                seen().filter(|(_, pid, _)| pid.is_none())
            });
            assert!(!Path::new("/proc").join(first.to_string()).exists());
            // And no other one opens the camera.
            thread::sleep(Duration::from_secs(2));
        }
        let (state, pid, paused_at) = seen().unwrap();
        assert_eq!((state.as_str(), pid), ("paused", polite.then_some(first)));

        assert_eq!(home.run(&["resume"]).code, 0);
        let pid = until("saw frames again", 20, || {
            seen().and_then(|(_, pid, frames)| pid.filter(|_| frames > paused_at + 2))
        });
        assert_eq!(pid == first, polite);
    }
}
