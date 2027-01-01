//! The control socket's methods.

use std::{io, os::unix::net::UnixStream, path::PathBuf, time::Instant};

use calloop::{Interest, Mode as Trigger, PostAction, generic::Generic};
use handos_host::Target;
use handos_platform::Overlay as _;
use serde_json::{Value, json};

use super::{
    Bench, Daemon, Recorder, Replay, TrackerRate, load_arrangement,
    scripts::{Caller, Viewer},
};
use crate::{
    control::{self, Conn, Incoming, METHOD_NOT_FOUND, Request, RpcError},
    logbook, trace_cmd,
    tracker_proc::Tracker,
};

/// What `subscribe` offers.
const TOPICS: [&str; 7] = [
    "mode.changed",
    "tracker.state",
    "generation.changed",
    "script.log",
    "script.error",
    "process.started",
    "process.ended",
];

impl Daemon {
    pub(super) fn accept(&mut self, listener: &std::os::unix::net::UnixListener) -> io::Result<()> {
        loop {
            let stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            stream.set_nonblocking(true)?;
            let id = self.next_conn;
            self.next_conn += 1;
            let mut conn = Conn::new(stream.try_clone()?);
            let token = self
                .handle
                .insert_source(
                    Generic::new(stream, Interest::READ, Trigger::Level),
                    move |_, stream, daemon: &mut Daemon| Ok(daemon.control_read(id, stream)),
                )
                .map_err(|e| io::Error::other(e.error))?;
            conn.token = Some(token);
            self.conns.insert(id, conn);
        }
    }

    fn control_read(&mut self, id: u64, stream: &UnixStream) -> PostAction {
        let Some(conn) = self.conns.get_mut(&id) else {
            return PostAction::Remove;
        };
        let lines = match conn.read(stream) {
            Ok(Incoming::Lines(lines)) => lines,
            Ok(Incoming::Closed) => {
                self.forget(id);
                return PostAction::Remove;
            }
            Err(err) => {
                tracing::debug!(%err, conn = id, "control client error");
                self.forget(id);
                return PostAction::Remove;
            }
        };
        for line in lines {
            match control::parse(&line) {
                Ok(request) => self.request(id, request),
                Err((rid, error)) => self.reply(id, &rid, Err(error)),
            }
        }
        if self.conns.contains_key(&id) {
            PostAction::Continue
        } else {
            PostAction::Remove
        }
    }

    /// Drops a connection's state (its source is removed by the caller).
    fn forget(&mut self, id: u64) {
        self.conns.remove(&id);
        if self.session.as_ref().is_some_and(|s| s.conn == id) {
            // `handos calibrate` went away (Ctrl-C): clear its screens, give the pointer back.
            tracing::info!("calibration cancelled");
            self.end_session();
        }
        self.viewer_left(id);
    }

    pub(super) fn close(&mut self, id: u64) {
        if let Some(token) = self.conns.get_mut(&id).and_then(|c| c.token.take()) {
            self.handle.remove(token);
        }
        self.forget(id);
    }

    pub(super) fn reply(&mut self, conn: u64, id: &Value, result: Result<Value, RpcError>) {
        let bytes = control::response(id, result);
        if let Some(c) = self.conns.get_mut(&conn)
            && let Err(err) = c.send(&bytes)
        {
            tracing::debug!(%err, conn, "dropping control client");
            self.close(conn);
        }
    }

    pub(super) fn broadcast(&mut self, topic: &str, params: Value) {
        let bytes = control::notification(topic, params);
        let ids: Vec<u64> = self
            .conns
            .iter()
            .filter(|(_, c)| c.topics.iter().any(|t| t == topic))
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            self.notify(id, &bytes);
        }
    }

    pub(super) fn notify(&mut self, conn: u64, bytes: &[u8]) {
        if let Some(c) = self.conns.get_mut(&conn)
            && c.send(bytes).is_err()
        {
            self.close(conn);
        }
    }

    fn request(&mut self, conn: u64, req: Request) {
        tracing::debug!(method = req.method, "control request");
        let caller = Caller { conn, id: req.id };
        let result = match req.method.as_str() {
            "calibrate.run" => match self.start_run(conn, caller.id.clone(), &req.params) {
                Ok(()) => return, // answered when the flow is done
                Err(error) => Err(error),
            },
            // These are answered by the script thread.
            "scripts.apply" | "scripts.preview" | "scripts.rollback" | "scripts.eval" => {
                return self.script_request(caller, &req.method, &req.params);
            }
            "inspect.get" => return self.deck.inspect(Viewer::Caller(caller)),
            method => self.call(conn, method, &req.params),
        };
        self.answer(caller, result);
    }

    fn call(&mut self, conn: u64, method: &str, params: &Value) -> Result<Value, RpcError> {
        let now_us = self.clock.now();
        let mode = |daemon: &Self| json!({ "mode": daemon.host.mode() });
        match method {
            "status" => Ok(self.status_json()),
            "mode.get" => Ok(mode(self)),
            "mode.set" => {
                let name = params.get("name").and_then(Value::as_str);
                let name = name.ok_or_else(|| RpcError::params("expected {\"name\": \"…\"}"))?;
                self.host
                    .set_mode(name, now_us, &mut self.desktop)
                    .map_err(|error| RpcError::params(error.to_string()))?;
                Ok(mode(self))
            }
            "clutch.toggle" | "clutch.sleep" | "clutch.wake" => {
                match method {
                    "clutch.toggle" => self.host.toggle(now_us, &mut self.desktop),
                    "clutch.sleep" => self.host.sleep(now_us, &mut self.desktop),
                    _ => self.host.wake(now_us, &mut self.desktop),
                }
                if self.host.asleep() {
                    self.desktop.release_all();
                }
                Ok(mode(self))
            }
            "hud.set" => {
                let on = params.get("on").and_then(Value::as_bool);
                let on = on.ok_or_else(|| RpcError::params("expected {\"on\": true}"))?;
                self.host.set_hud(on);
                Ok(json!({ "on": on }))
            }
            "logs.get" => {
                let count = params.get("lines").and_then(Value::as_u64).unwrap_or(100);
                Ok(json!({ "lines": logbook::last(count as usize) }))
            }
            "inspect.subscribe" => self.subscribe_state(conn, params),
            "tracker.pause" => {
                if self.session.is_some() {
                    self.fail_session(RpcError::failed("paused during calibration"));
                }
                if !self.paused {
                    self.paused = true;
                    self.host.set_paused(true, now_us, &mut self.desktop);
                    self.suspend();
                    self.apply_rate();
                    tracing::info!("paused: camera off");
                }
                Ok(json!({ "paused": true }))
            }
            "tracker.resume" => {
                if self.paused {
                    self.paused = false;
                    self.host.set_paused(false, now_us, &mut self.desktop);
                    self.apply_rate();
                    tracing::info!("resumed");
                }
                Ok(json!({ "paused": false }))
            }
            "trace.record" => self.trace_record(params),
            "bench.run" => self.bench_run(params),
            "calibrate.identify" => self.identify(conn),
            "layout.preview" => self.layout_preview(conn, params),
            "layout.reload" => {
                self.arrangement = load_arrangement();
                self.reload_calibration()?;
                tracing::info!(arranged = self.sources.arranged, "layout loaded");
                Ok(json!({
                    "arranged": self.sources.arranged,
                    "screens": self.arrangement.as_ref().map_or(0, |a| a.screens.len()),
                }))
            }
            "calibrate.cancel" => {
                if self.session.as_ref().is_some_and(|s| s.conn == conn) {
                    self.fail_session(RpcError::failed("calibration cancelled"));
                }
                Ok(Value::Null)
            }
            "calibrate.reload" => self.reload_calibration(),
            "subscribe" => {
                let topics: Vec<String> = params
                    .get("topics")
                    .and_then(|t| serde_json::from_value(t.clone()).ok())
                    .ok_or_else(|| RpcError::params("expected {\"topics\": [..]}"))?;
                if let Some(bad) = topics.iter().find(|t| !TOPICS.contains(&t.as_str())) {
                    return Err(RpcError::params(format!("unknown topic {bad}")));
                }
                if let Some(c) = self.conns.get_mut(&conn) {
                    c.topics.clone_from(&topics);
                }
                Ok(json!({ "topics": topics }))
            }
            "shutdown" => {
                tracing::info!("shutdown requested");
                self.stopping = true;
                Ok(Value::Null)
            }
            _ => Err(RpcError::new(
                METHOD_NOT_FOUND,
                format!("unknown method {method}"),
            )),
        }
    }

    fn trace_record(&mut self, params: &Value) -> Result<Value, RpcError> {
        if params.get("stop").and_then(Value::as_bool) == Some(true) {
            let Some(mut rec) = self.recorder.take() else {
                return Err(RpcError::failed("no recording is running"));
            };
            self.apply_rate();
            rec.writer
                .flush()
                .map_err(|e| RpcError::failed(e.to_string()))?;
            tracing::info!(path = %rec.path.display(), packets = rec.packets, "recording stopped");
            return Ok(json!({ "path": rec.path, "packets": rec.packets }));
        }
        let path = params
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                RpcError::params("expected an absolute {\"path\"} or {\"stop\": true}")
            })?;
        if self.recorder.is_some() {
            return Err(RpcError::failed("a recording is already running"));
        }
        let writer = trace_cmd::writer(&path).map_err(|e| RpcError::failed(format!("{e:#}")))?;
        let reopening = !self.paused
            && self.replay_path.is_none()
            && (self.rate.is_none() || self.desired_rate() == TrackerRate::Off);
        tracing::info!(path = %path.display(), "recording");
        self.recorder = Some(Recorder {
            writer,
            path: path.clone(),
            packets: 0,
        });
        self.apply_rate();
        if reopening {
            // In hotkey-only sleep there may not even be a tracker process yet.
            if self.tracker.is_none() {
                self.watchdog();
            }
            return Ok(json!({ "path": path, "before_open": self.frames }));
        }
        Ok(json!({ "path": path }))
    }

    fn bench_run(&mut self, params: &Value) -> Result<Value, RpcError> {
        match params.get("phase").and_then(Value::as_str) {
            Some("start") => {
                self.bench = Some(Bench {
                    started: Instant::now(),
                    frames: 0,
                    latencies_us: Vec::new(),
                });
                Ok(Value::Null)
            }
            Some("stop") => {
                let bench = self
                    .bench
                    .take()
                    .ok_or_else(|| RpcError::failed("bench.run was not started"))?;
                let seconds = bench.started.elapsed().as_secs_f64();
                let mut lat = bench.latencies_us;
                lat.sort_unstable();
                let pct = |p: f64| {
                    (!lat.is_empty()).then(|| {
                        let i = ((lat.len() - 1) as f64 * p).round() as usize;
                        lat[i] as f64 / 1000.0
                    })
                };
                Ok(json!({
                    "seconds": seconds,
                    "frames": bench.frames,
                    "fps": bench.frames as f64 / seconds.max(1e-6),
                    "drawn": lat.len(),
                    "latency_ms": { "p50": pct(0.5), "p95": pct(0.95) },
                }))
            }
            _ => Err(RpcError::params(
                "expected {\"phase\": \"start\" | \"stop\"}",
            )),
        }
    }

    fn status_json(&self) -> Value {
        let outputs: Vec<Value> = self
            .desktop
            .outputs()
            .iter()
            .map(|o| {
                let r = o.logical_rect;
                json!({
                    "name": o.name, "x": r.x, "y": r.y, "width": r.width, "height": r.height,
                    "scale": o.scale, "physical_mm": o.physical_mm,
                })
            })
            .collect();
        json!({
            "mode": self.host.mode(),
            "generation": self.deck.generation,
            "packages": self.deck.packages,
            "preview": self.deck.preview.is_some(),
            "paused": self.paused,
            "pid": std::process::id(),
            "uptime_s": self.started.elapsed().as_secs(),
            "tracker": {
                "state": self.tracker_state(),
                "command": self.tracker_command.join(" "),
                "pid": self.tracker.as_ref().map(Tracker::id),
                "fps": self.status.fps,
                "infer_ms": self.status.infer_ms,
                "dropped": self.status.dropped,
                "error": self.status.error,
                "frames": self.frames,
                "replayed_s": self.replay.as_ref().and_then(Replay::seconds),
            },
            "outputs": outputs,
            "target": self.host.target(),
            "layout": {
                "target": match &self.host.config().target {
                    Target::ActiveOutput => "active-output".to_owned(),
                    Target::AllOutputs => "all-outputs".to_owned(),
                    Target::Named(name) => name.clone(),
                },
                "arranged": self.sources.arranged,
                "screens": self.arrangement.as_ref().map(|a| a.screens.iter().map(|s| json!({
                    "name": s.name, "x": s.x, "y": s.y, "width": s.width, "height": s.height,
                })).collect::<Vec<_>>()),
            },
            "vulkan_driver": self.vulkan_driver,
            "calibration": self.calibration_json(),
            "recording": self.recorder.as_ref().map(|r| r.path.clone()),
            "config": self.config_path,
        })
    }
}
