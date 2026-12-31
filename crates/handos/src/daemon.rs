//! `handos daemon`: one calloop thread that supervises the tracker, runs each frame through the
//! pipeline, and serves the control socket (Tasks A7, C7, D2, D3, D6, D7).

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufReader, BufWriter},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::net::UnixStream,
    },
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use calloop::{
    EventLoop, Interest, LoopHandle, LoopSignal, Mode as Trigger, PostAction, RegistrationToken,
    generic::Generic,
    signals::{Signal, Signals},
    timer::{TimeoutAction, Timer},
};
use handos::{
    calibration::Calibration,
    calibration_flow::{self, Event as FlowEvent, Flow},
    layout::Arrangement,
    paths,
    pipeline::{Config, Headless, Pipeline, Rate, Sources, plane_for},
    pressed::Guarded,
    settings::{Outputs, Settings},
};
use handos_gesture::clutch::Mode;
use handos_hands::features::PinchSpace;
use handos_platform::{
    Button, DisplayList, Input, OutputId, OutputInfo, Overlay, PlatformError, System,
};
use handos_platform_wayland::{OverlayOutputs, Wayland, WaylandSource, hyprland};
use handos_proto::{
    HandFrame, Handedness, MSG_CONTROL, MSG_FRAME, PROTOCOL,
    control::{DaemonMsg, MAX_PACKET, TrackerMode, TrackerMsg, decode_control, encode_control},
    decode_frame,
    trace::{TraceReader, TraceWriter},
};
use serde_json::{Value, json};

use crate::{
    control::{self, Conn, ControlListener, Incoming, METHOD_NOT_FOUND, Request, RpcError},
    trace_cmd,
    tracker_proc::{Listener, Tracker, descends_from, peer_pid, recv, send},
};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const FRAME_TIMEOUT: Duration = Duration::from_secs(1);
/// After `off` → `active`, the tracker reopens the camera before frames resume.
const RESUME_TIMEOUT: Duration = Duration::from_secs(5);
const HOUSEKEEPING: Duration = Duration::from_millis(250);
const BACKOFF: [u64; 3] = [1, 2, 5];
/// `calibrate.run {output: "*"}`: show the calibration across all screens as arranged.
const ALL_SCREENS: &str = "*";
/// A calibration session ends on its own after this long.
const SESSION_TIMEOUT: Duration = Duration::from_secs(300);
/// The "saved" screen stays up this long after a calibration finishes.
const SAVED_SCREEN: Duration = Duration::from_millis(2500);
const TOPICS: [&str; 2] = ["mode.changed", "tracker.state"];

#[derive(Default)]
pub struct Frames {
    pub count: u64,
}

impl Frames {
    pub fn on_frame(&mut self, frame: &HandFrame) {
        self.count += 1;
        tracing::trace!(seq = frame.seq, hands = frame.hands.len(), "hand frame");
        if tracing::enabled!(tracing::Level::DEBUG) {
            for hand in &frame.hands {
                let handedness = match hand.handedness {
                    Handedness::Left => "left",
                    Handedness::Right => "right",
                };
                tracing::debug!(
                    seq = frame.seq,
                    track_id = hand.track_id,
                    handedness,
                    "hand"
                );
            }
        }
    }
}

pub struct Options {
    pub settings: Settings,
    pub config_path: PathBuf,
    /// Replaces `tracker.command` (tests, development).
    pub tracker: Option<PathBuf>,
    pub record: Option<PathBuf>,
    /// No Wayland: frames run through the pipeline, but nothing is drawn or sent.
    pub headless: bool,
    /// Play this trace instead of starting a tracker.
    pub replay: Option<PathBuf>,
    pub speed: f64,
    /// The Vulkan driver choice made in `main`, for `status`.
    pub vulkan_driver: Option<String>,
}

/// What the daemon drives: the Wayland desktop, or nothing in `--headless` runs.
enum Backend {
    Wayland(Box<Wayland>),
    Headless(Headless),
}

impl Overlay for Backend {
    fn outputs(&self) -> Vec<OutputInfo> {
        match self {
            Self::Wayland(w) => w.outputs(),
            Self::Headless(h) => h.outputs(),
        }
    }
    fn draw(&mut self, output: OutputId, list: &DisplayList) -> Result<(), PlatformError> {
        match self {
            Self::Wayland(w) => w.draw(output, list),
            Self::Headless(h) => h.draw(output, list),
        }
    }
    fn clear(&mut self, output: OutputId) {
        match self {
            Self::Wayland(w) => w.clear(output),
            Self::Headless(h) => h.clear(output),
        }
    }
}

impl Input for Backend {
    fn pointer_abs(&mut self, output: OutputId, x: f64, y: f64) {
        match self {
            Self::Wayland(w) => w.pointer_abs(output, x, y),
            Self::Headless(h) => h.pointer_abs(output, x, y),
        }
    }
    fn button(&mut self, btn: Button, pressed: bool) {
        match self {
            Self::Wayland(w) => w.button(btn, pressed),
            Self::Headless(h) => h.button(btn, pressed),
        }
    }
    fn axis(&mut self, dx: f64, dy: f64) {
        match self {
            Self::Wayland(w) => w.axis(dx, dy),
            Self::Headless(h) => h.axis(dx, dy),
        }
    }
    fn axis_stop(&mut self) {
        match self {
            Self::Wayland(w) => w.axis_stop(),
            Self::Headless(h) => h.axis_stop(),
        }
    }
    fn flush(&mut self) -> Result<(), PlatformError> {
        match self {
            Self::Wayland(w) => Input::flush(w.as_mut()),
            Self::Headless(h) => h.flush(),
        }
    }
}

impl System for Backend {}

/// The rate the daemon asks of the tracker.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TrackerRate {
    Active(f32),
    Idle(f32),
    Off,
}

#[derive(Default)]
struct TrackerStatus {
    connected: bool,
    fps: f32,
    infer_ms: f32,
    dropped: u64,
    error: Option<String>,
}

struct Recorder {
    writer: TraceWriter<BufWriter<File>>,
    path: PathBuf,
    packets: u64,
}

struct Replay {
    frames: Vec<HandFrame>,
    next: usize,
    start: Instant,
    base_us: u64,
    t0: u64,
    speed: f64,
}

/// A calibration session (`calibrate.identify`, `calibrate.run`) on one control connection.
/// Gestures are off while it lasts; it ends when the flow finishes, on timeout, or when that
/// connection closes (Ctrl-C in `handos calibrate`).
struct Session {
    conn: u64,
    /// The `calibrate.run` request, answered when the flow is done.
    run: Option<Value>,
    output: Option<String>,
    flow: Option<Flow>,
    /// Outputs the session drew on, cleared when it ends.
    drawn: Vec<OutputId>,
    deadline: Instant,
    /// After a saved calibration, the session ends at this time.
    linger: Option<Instant>,
    status: String,
}

/// `bench.run` counters between `start` and `stop`.
struct Bench {
    started: Instant,
    frames: u64,
    latencies_us: Vec<u64>,
}

struct Daemon {
    settings: Settings,
    config_path: PathBuf,
    sources: Sources,
    tracker_command: Vec<String>,
    tracker_args: Vec<String>,
    socket: PathBuf,
    tracker: Option<Tracker>,
    connection: Option<RegistrationToken>,
    /// A second handle on the tracker connection, for the `set` messages the daemon sends.
    sender: Option<OwnedFd>,
    exit_watch: Option<RegistrationToken>,
    frames: Frames,
    pipeline: Pipeline,
    desktop: Guarded<Backend>,
    /// What the pipeline last asked for; `rate` is what the tracker was last told.
    wanted: Rate,
    rate: Option<TrackerRate>,
    last_frame: Option<Instant>,
    last_invalid: Option<Instant>,
    deadline: Instant,
    attempts: usize,
    recorder: Option<Recorder>,
    started: Instant,
    paused: bool,
    status: TrackerStatus,
    vulkan_driver: Option<String>,
    session: Option<Session>,
    /// `layout.yaml`: where the monitors are on the desk.
    arrangement: Option<Arrangement>,
    bench: Option<Bench>,
    replay: Option<Replay>,
    replay_path: Option<PathBuf>,
    conns: BTreeMap<u64, Conn>,
    next_conn: u64,
    last_state: &'static str,
    // The daemon is not owned by the loop, so a strong handle here makes no cycle.
    handle: LoopHandle<'static, Daemon>,
    signal: LoopSignal,
}

impl Daemon {
    // ---- tracker supervision -------------------------------------------------------------

    /// Housekeeping: restart a missing tracker after its backoff, drop one that stalled.
    fn watchdog(&mut self) {
        if self.replay_path.is_some() {
            return;
        }
        let now = Instant::now();
        let off = self.desired_rate() == TrackerRate::Off;
        if let Some(tracker) = &mut self.tracker {
            // Without a pidfd, poll for the exit (try_wait never blocks).
            let exited = self.exit_watch.is_none() && tracker.exited().unwrap_or(false);
            // A tracker told `off` sends no frames: only its exit counts then.
            let told_off = off && self.rate == Some(TrackerRate::Off);
            if exited || (!told_off && now >= self.deadline) {
                tracing::warn!(last_frame = ?self.last_frame, exited, "tracker stopped delivering frames");
                self.lose_tracker(now);
            }
            return;
        }
        // Paused, or asleep with the hotkey wake: no tracker, so no camera.
        if off || now < self.deadline {
            return;
        }
        match Tracker::spawn(&self.tracker_command, &self.socket, &self.tracker_args) {
            Ok(tracker) => {
                match tracker.exit_fd() {
                    Ok(fd) => {
                        self.exit_watch = self
                            .handle
                            .insert_source(
                                Generic::new(fd, Interest::READ, Trigger::Level),
                                |_, _, daemon: &mut Daemon| {
                                    daemon.exit_watch = None;
                                    tracing::warn!("tracker exited");
                                    daemon.lose_tracker(Instant::now());
                                    Ok(PostAction::Remove)
                                },
                            )
                            .map_err(|e| tracing::warn!(err = %e.error, "cannot watch the tracker's exit"))
                            .ok();
                    }
                    Err(err) => {
                        tracing::warn!(%err, "no pidfd: tracker exit is noticed by the frame timeout")
                    }
                }
                tracing::info!(pid = tracker.id(), "tracker started");
                self.tracker = Some(tracker);
                self.deadline = now + STARTUP_TIMEOUT;
                self.last_frame = None;
            }
            Err(err) => {
                let command = self.tracker_command.join(" ");
                tracing::warn!(tracker = command, %err, "could not start tracker");
                self.status.error = Some(format!("could not start `{command}`: {err}"));
                self.schedule_restart(now);
            }
        }
    }

    /// The tracker is gone or wedged: release buttons, clear the overlay and plan a restart.
    fn lose_tracker(&mut self, now: Instant) {
        self.tracker = None;
        self.sender = None;
        self.rate = None;
        self.status.connected = false;
        if let Some(token) = self.connection.take() {
            self.handle.remove(token);
        }
        if let Some(token) = self.exit_watch.take() {
            self.handle.remove(token);
        }
        self.suspend();
        self.schedule_restart(now);
    }

    fn schedule_restart(&mut self, now: Instant) {
        self.deadline = now + Duration::from_secs(BACKOFF[self.attempts]);
        self.attempts = (self.attempts + 1).min(BACKOFF.len() - 1);
    }

    /// Releases every button (gesture and input level) and clears the overlay.
    fn suspend(&mut self) {
        self.pipeline.suspend(&mut self.desktop);
        self.desktop.release_all();
    }

    fn read_tracker(&mut self, fd: BorrowedFd<'_>, buf: &mut [u8]) -> io::Result<PostAction> {
        // Bound the batch so the tracker can't starve other event sources.
        for _ in 0..32 {
            match recv(fd, buf) {
                Ok(0) => {
                    self.disconnected();
                    return Ok(PostAction::Remove);
                }
                Ok(size) => {
                    let valid = buf
                        .get(..size)
                        .map(|packet| self.packet(packet))
                        .transpose();
                    match valid {
                        Ok(Some(())) => {
                            if let Some(rec) = &mut self.recorder {
                                rec.writer
                                    .write_packet(&buf[..size])
                                    .and_then(|()| rec.writer.flush())
                                    .map_err(io::Error::other)?;
                                rec.packets += 1;
                            }
                        }
                        Ok(None) => self.invalid("oversize tracker packet"),
                        Err(err) => self.invalid(err),
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    tracing::warn!(%err, "tracker disconnected");
                    self.disconnected();
                    return Ok(PostAction::Remove);
                }
            }
        }
        Ok(PostAction::Continue)
    }

    /// The tracker closed its socket: no more frames will come to release buttons or clear the
    /// overlay, so do it now rather than when the watchdog notices.
    fn disconnected(&mut self) {
        self.connection = None;
        self.sender = None;
        self.rate = None;
        self.status.connected = false;
        self.suspend();
    }

    fn invalid(&mut self, err: impl std::fmt::Display) {
        let now = Instant::now();
        if self
            .last_invalid
            .is_none_or(|last| now - last >= Duration::from_secs(1))
        {
            tracing::warn!(%err, "ignoring malformed tracker packet");
            self.last_invalid = Some(now);
        }
    }

    fn packet(&mut self, bytes: &[u8]) -> Result<()> {
        match bytes.first().copied() {
            Some(MSG_FRAME) => {
                let frame = decode_frame(bytes)?;
                let now = Instant::now();
                self.last_frame = Some(now);
                self.deadline = now + FRAME_TIMEOUT;
                self.attempts = 0;
                self.on_frame(&frame)?;
            }
            Some(MSG_CONTROL) => match decode_control(bytes)? {
                TrackerMsg::Hello {
                    protocol,
                    name,
                    camera,
                    ..
                } => {
                    anyhow::ensure!(
                        protocol == PROTOCOL,
                        "incompatible tracker protocol {protocol}"
                    );
                    self.status.connected = true;
                    self.status.error = None;
                    tracing::info!(%name, width = camera.width, height = camera.height, "tracker connected");
                }
                TrackerMsg::Status {
                    fps,
                    infer_ms,
                    dropped,
                    error,
                } => {
                    self.status.fps = fps;
                    self.status.infer_ms = infer_ms;
                    self.status.dropped = dropped;
                    if let Some(error) = &error {
                        tracing::warn!(error, "tracker error");
                    } else {
                        tracing::debug!(fps, infer_ms, dropped, "tracker status");
                    }
                    self.status.error = error;
                }
            },
            _ => bail!("unknown tracker packet type"),
        }
        Ok(())
    }

    // ---- frames --------------------------------------------------------------------------

    fn on_frame(&mut self, frame: &HandFrame) -> Result<()> {
        if self.paused {
            return Ok(()); // a frame already in flight when the tracker was told `off`
        }
        // The tracker stamps frames with CLOCK_MONOTONIC; so does the pipeline's clock.
        let now_us = trace_cmd::monotonic_us()?;
        let focused: &dyn Fn() -> Option<String> = match self.desktop.inner() {
            Backend::Wayland(_) => &hyprland::focused_monitor,
            Backend::Headless(_) => &|| None,
        };
        let step = self
            .pipeline
            .on_frame(frame, now_us, &mut self.desktop, focused);
        if let Some(bench) = &mut self.bench {
            bench.frames += 1;
            if step.drew {
                let done = trace_cmd::monotonic_us()?;
                bench
                    .latencies_us
                    .push(done.saturating_sub(frame.t_capture_us));
            }
        }
        if let Some(mode) = step.mode_changed {
            self.mode_changed(mode);
        }
        self.wanted = step.rate;
        self.apply_rate();
        self.frames.on_frame(frame);
        self.session_frame(now_us);
        Ok(())
    }

    fn mode_changed(&mut self, mode: Mode) {
        tracing::info!(?mode, "mode changed");
        self.broadcast("mode.changed", json!({ "mode": mode_name(mode) }));
        self.apply_rate();
    }

    fn desired_rate(&self) -> TrackerRate {
        let t = &self.settings.tracker;
        if self.session.is_some() && !self.paused {
            return TrackerRate::Active(t.fps);
        }
        if self.paused
            || (self.pipeline.mode() == Mode::Sleep && !self.pipeline.config().gesture_wake)
        {
            return TrackerRate::Off;
        }
        match self.wanted {
            Rate::Active { fps } if fps >= 30 => TrackerRate::Active(t.fps),
            Rate::Active { .. } => TrackerRate::Active((t.fps / 2.0).max(t.idle_fps)),
            Rate::Idle => TrackerRate::Idle(t.idle_fps),
        }
    }

    /// Tells the tracker the rate the daemon wants, if it changed (adaptive rate, C7; `off`
    /// while paused or asleep with the hotkey wake).
    fn apply_rate(&mut self) {
        let want = self.desired_rate();
        if self.rate == Some(want) {
            return;
        }
        let Some(fd) = &self.sender else {
            if want != TrackerRate::Off && self.tracker.is_none() && self.replay_path.is_none() {
                // Woken or resumed with no tracker running: start one at the next tick.
                self.deadline = self.deadline.min(Instant::now());
            }
            return;
        };
        let msg = match want {
            TrackerRate::Active(fps) => DaemonMsg::Set {
                mode: TrackerMode::Active,
                fps: Some(fps),
            },
            TrackerRate::Idle(fps) => DaemonMsg::Set {
                mode: TrackerMode::Idle,
                fps: Some(fps),
            },
            TrackerRate::Off => DaemonMsg::Set {
                mode: TrackerMode::Off,
                fps: None,
            },
        };
        let sent = encode_control(&msg)
            .map_err(io::Error::other)
            .and_then(|packet| send(fd.as_fd(), &packet));
        match sent {
            Ok(true) => {
                tracing::debug!(rate = ?want, "tracker rate");
                if self.rate == Some(TrackerRate::Off) {
                    // The camera reopens before frames resume.
                    self.deadline = Instant::now() + RESUME_TIMEOUT;
                }
                self.rate = Some(want);
            }
            Ok(false) => {} // socket full: try again on the next frame or tick
            Err(err) => tracing::warn!(%err, "could not set the tracker rate"),
        }
    }

    fn tracker_state(&self) -> &'static str {
        if self.replay_path.is_some() {
            return if self.replay.is_some() {
                "replay"
            } else {
                "replay-done"
            };
        }
        if self.paused {
            return "paused";
        }
        if self.desired_rate() == TrackerRate::Off {
            return "off";
        }
        match (&self.tracker, self.status.connected) {
            (None, _) => "restarting",
            (Some(_), false) => "starting",
            (Some(_), true) if self.status.error.is_some() => "error",
            (Some(_), true) => "running",
        }
    }

    fn housekeeping(&mut self) {
        self.watchdog();
        self.apply_rate();
        let now = Instant::now();
        if let Some(session) = &self.session {
            if session.linger.is_some_and(|at| now >= at) {
                self.end_session();
            } else if now >= session.deadline {
                tracing::warn!("calibration timed out");
                self.fail_session(RpcError::failed(
                    "calibration timed out after 5 minutes; run `handos calibrate` again",
                ));
            }
        }
        let state = self.tracker_state();
        if state != self.last_state {
            self.last_state = state;
            tracing::info!(state, "tracker state");
            self.broadcast("tracker.state", json!({ "state": state }));
        }
        let ids: Vec<u64> = self.conns.keys().copied().collect();
        for id in ids {
            if let Some(conn) = self.conns.get_mut(&id)
                && let Err(err) = conn.flush()
            {
                tracing::debug!(%err, conn = id, "dropping control client");
                self.close(id);
            }
        }
    }

    // ---- headless replay ----------------------------------------------------------------

    /// Feeds the frames that are due, re-stamped onto the monotonic clock so that control
    /// commands and frames share one clock.
    fn replay_tick(&mut self) -> TimeoutAction {
        let Some(replay) = &mut self.replay else {
            return TimeoutAction::Drop;
        };
        let elapsed = replay.start.elapsed().as_secs_f64() * replay.speed * 1e6;
        let mut due = Vec::new();
        while let Some(frame) = replay.frames.get(replay.next) {
            let offset = frame.t_capture_us.saturating_sub(replay.t0);
            if offset as f64 > elapsed {
                break;
            }
            let mut frame = frame.clone();
            frame.t_capture_us = replay.base_us + (offset as f64 / replay.speed) as u64;
            due.push(frame);
            replay.next += 1;
        }
        let next = replay.frames.get(replay.next).map(|f| {
            let offset = f.t_capture_us.saturating_sub(replay.t0) as f64;
            replay.start + Duration::from_secs_f64(offset / 1e6 / replay.speed)
        });
        for frame in &due {
            if let Err(err) = self.on_frame(frame) {
                tracing::warn!(%err, "replay frame failed");
            }
        }
        match next {
            Some(at) => TimeoutAction::ToInstant(at),
            None => {
                tracing::info!(frames = self.frames.count, "replay finished");
                self.replay = None;
                self.suspend();
                TimeoutAction::Drop
            }
        }
    }

    // ---- calibration session ------------------------------------------------------------

    /// Starts a session on `conn` (or continues its own): gestures off, full tracker rate.
    fn begin_session(&mut self, conn: u64) -> Result<(), RpcError> {
        if self.paused {
            return Err(RpcError::failed(
                "handOs is paused; run `handos resume` first",
            ));
        }
        match &self.session {
            Some(s) if s.conn != conn => {
                Err(RpcError::failed("another calibration is already running"))
            }
            Some(_) => Ok(()),
            None => {
                self.pipeline.set_gestures(false, &mut self.desktop);
                self.desktop.release_all();
                self.session = Some(Session {
                    conn,
                    run: None,
                    output: None,
                    flow: None,
                    drawn: Vec::new(),
                    deadline: Instant::now() + SESSION_TIMEOUT,
                    linger: None,
                    status: String::new(),
                });
                tracing::info!("calibration started");
                self.apply_rate();
                Ok(())
            }
        }
    }

    /// Clears what the session drew and gives the pointer back.
    fn end_session(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        for id in session.drawn {
            self.desktop.clear(id);
        }
        self.pipeline.set_gestures(true, &mut self.desktop);
        tracing::info!("calibration ended");
        self.apply_rate();
    }

    fn fail_session(&mut self, error: RpcError) {
        if let Some(session) = &mut self.session
            && let Some(id) = session.run.take()
        {
            let conn = session.conn;
            self.reply(conn, &id, Err(error));
        }
        self.end_session();
    }

    fn notify_session(&mut self, params: Value) {
        if let Some(conn) = self.session.as_ref().map(|s| s.conn) {
            let bytes = control::notification("calibrate.progress", params);
            if let Some(c) = self.conns.get_mut(&conn)
                && c.send(&bytes).is_err()
            {
                self.close(conn);
            }
        }
    }

    /// `calibrate.identify`: a big number and the name on every output.
    fn identify(&mut self, conn: u64) -> Result<Value, RpcError> {
        self.begin_session(conn)?;
        let focused = match self.desktop.inner() {
            Backend::Wayland(_) => hyprland::focused_monitor(),
            Backend::Headless(_) => None,
        };
        let outputs = self.desktop.outputs();
        let mut listed = Vec::new();
        let mut drawn = Vec::new();
        for (i, o) in outputs.iter().enumerate() {
            let r = o.logical_rect;
            let list =
                calibration_flow::identify(i + 1, &o.name, [r.width as f32, r.height as f32]);
            if self.desktop.draw(o.id, &list).is_ok() {
                drawn.push(o.id);
            }
            listed.push(json!({
                "number": i + 1,
                "name": o.name,
                "width": r.width,
                "height": r.height,
                "focused": focused.as_deref() == Some(o.name.as_str()),
            }));
        }
        if let Some(session) = &mut self.session {
            session.drawn.extend(drawn);
        }
        Ok(json!({ "outputs": listed }))
    }

    /// `layout.preview {screens, selected}`: each connected monitor shows where the arrangement
    /// puts it: its number, size, and which screen touches which of its edges.
    fn layout_preview(&mut self, conn: u64, params: &Value) -> Result<Value, RpcError> {
        let screens: Vec<handos::layout::Screen> = params
            .get("screens")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .ok_or_else(|| {
                RpcError::params("expected {\"screens\": [{name, x, y, width, height}]}")
            })?;
        let selected = params
            .get("selected")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.begin_session(conn)?;
        let arrangement = Arrangement::new(screens);
        let mut drawn = Vec::new();
        for o in self.desktop.outputs() {
            let Some(i) = arrangement.screens.iter().position(|s| s.name == o.name) else {
                continue;
            };
            let size = [o.logical_rect.width as f32, o.logical_rect.height as f32];
            let list = calibration_flow::layout_preview(
                &arrangement,
                i,
                selected.as_deref() == Some(o.name.as_str()),
                size,
            );
            if self.desktop.draw(o.id, &list).is_ok() {
                drawn.push(o.id);
            }
        }
        if let Some(session) = &mut self.session {
            for id in drawn {
                if !session.drawn.contains(&id) {
                    session.drawn.push(id);
                }
            }
        }
        Ok(Value::Null)
    }

    /// `calibrate.run {output?, seconds?}`: starts the hands-free flow; answered when it is done.
    fn start_run(&mut self, conn: u64, req: &Request) -> Result<(), RpcError> {
        let id = req
            .id
            .clone()
            .ok_or_else(|| RpcError::params("calibrate.run needs an id"))?;
        let seconds = match req.params.get("seconds") {
            None | Some(Value::Null) => 1.0,
            Some(v) => v
                .as_f64()
                .filter(|s| (0.1..=10.0).contains(s))
                .ok_or_else(|| RpcError::params("seconds must be within 0.1..10"))?,
        };
        let outputs = self.desktop.outputs();
        let output = match req.params.get("output").and_then(Value::as_str) {
            Some(ALL_SCREENS) if !outputs.is_empty() => Some(ALL_SCREENS.to_owned()),
            Some(name) => Some(
                outputs
                    .iter()
                    .find(|o| o.name == name)
                    .ok_or_else(|| RpcError::params(format!("no output named {name}")))?
                    .name
                    .clone(),
            ),
            None => {
                let focused = match self.desktop.inner() {
                    Backend::Wayland(_) => hyprland::focused_monitor(),
                    Backend::Headless(_) => None,
                };
                outputs
                    .iter()
                    .find(|o| Some(&o.name) == focused.as_ref())
                    .or_else(|| outputs.first())
                    .map(|o| o.name.clone())
            }
        };
        if self.session.as_ref().is_some_and(|s| s.flow.is_some()) {
            return Err(RpcError::failed("a calibration is already running"));
        }
        self.begin_session(conn)?;
        let measured_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let config = self.pipeline.config();
        let flow = Flow::new(
            config.pointer_hand,
            config.pinch.space,
            seconds,
            measured_at,
        )
        .with_camera_aspect(config.camera_aspect);
        // Only the chosen output keeps a screen (all of them for all screens).
        let all = output.as_deref() == Some(ALL_SCREENS);
        let keep = outputs
            .iter()
            .find(|o| Some(&o.name) == output.as_ref())
            .map(|o| o.id);
        let mut cleared = Vec::new();
        if let Some(session) = &mut self.session {
            session.run = Some(id);
            session.output.clone_from(&output);
            session.flow = Some(flow);
            session.drawn.retain(|&d| {
                let gone = !all && Some(d) != keep;
                if gone {
                    cleared.push(d);
                }
                !gone
            });
        }
        for d in cleared {
            self.desktop.clear(d);
        }
        tracing::info!(
            output = output.as_deref().unwrap_or("none"),
            "calibration running"
        );
        let now = trace_cmd::monotonic_us().map_err(|e| RpcError::failed(e.to_string()))?;
        self.session_frame(now);
        Ok(())
    }

    /// Advances the flow with the latest hands, reports progress, and draws its screen.
    fn session_frame(&mut self, now_us: u64) {
        let role = self.pipeline.config().pointer_hand;
        let hand = self.pipeline.hands().get(role).cloned();
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(flow) = &mut session.flow else {
            return;
        };
        let events = flow.update(hand.as_ref(), now_us);
        let hand_name = flow.hand_name();
        let status = flow.status().label(hand_name);
        let status_changed = status != session.status;
        session.status.clone_from(&status);
        let output = session.output.clone();
        let outputs = self.desktop.outputs();
        let lists: Vec<(OutputId, DisplayList)> = match output.as_deref() {
            // One picture over the desk plane, cut into each monitor's part, so the hand moves
            // from one screen to the next as it does on the desk.
            Some(ALL_SCREENS) => plane_for(self.arrangement.as_ref(), &outputs)
                .map(|plane| {
                    let b = plane.bounds();
                    let canvas = flow.display_list_scaled(
                        hand.as_ref(),
                        [b.width as f32, b.height as f32],
                        plane.typical_height() / 1080.0,
                    );
                    plane
                        .outputs()
                        .enumerate()
                        .map(|(i, o)| (o.id, plane.project(i, &canvas, [b.x as f32, b.y as f32])))
                        .collect()
                })
                .unwrap_or_default(),
            Some(name) => outputs
                .iter()
                .find(|o| o.name == name)
                .map(|o| {
                    let size = [o.logical_rect.width as f32, o.logical_rect.height as f32];
                    vec![(o.id, flow.display_list(hand.as_ref(), size))]
                })
                .unwrap_or_default(),
            None => Vec::new(),
        };
        for (id, list) in lists {
            match self.desktop.draw(id, &list) {
                Ok(()) => {
                    if let Some(session) = &mut self.session
                        && !session.drawn.contains(&id)
                    {
                        session.drawn.push(id);
                    }
                }
                Err(err) => tracing::debug!(%err, "calibration screen not drawn"),
            }
        }
        for event in events {
            match event {
                FlowEvent::Step { index, step } => self.notify_session(json!({
                    "event": "step",
                    "index": index,
                    "total": calibration_flow::STEPS.len(),
                    "step": step.name(),
                    "instruction": step.instruction(hand_name),
                })),
                FlowEvent::Captured {
                    step,
                    value,
                    stddev,
                } => self.notify_session(json!({
                    "event": "captured", "step": step.name(), "value": value, "stddev": stddev,
                })),
                FlowEvent::Retry { reason } => {
                    self.notify_session(json!({ "event": "retry", "reason": reason }));
                }
                FlowEvent::Done(calibration) => self.finish_session(&calibration),
            }
        }
        if status_changed {
            self.notify_session(json!({ "event": "status", "status": status }));
        }
    }

    /// Saves and applies the result, answers `calibrate.run`, and keeps the saved screen up
    /// for a moment.
    fn finish_session(&mut self, calibration: &Calibration) {
        let saved = paths::calibration_file()
            .ok_or_else(|| RpcError::failed("set HOME to locate calibration.yaml"))
            .and_then(|path| {
                calibration
                    .save(&path)
                    .map(|()| path.clone())
                    .map_err(|e| RpcError::failed(format!("write {}: {e}", path.display())))
            });
        let result = saved.and_then(|path| {
            let applied = self.reload_calibration()?;
            tracing::info!(path = %path.display(), "calibration saved");
            Ok(json!({ "path": path, "applied": applied }))
        });
        let failed = result.is_err();
        if let Some(session) = &mut self.session {
            if let Some(id) = session.run.take() {
                let conn = session.conn;
                self.reply(conn, &id, result);
            }
            if let Some(session) = &mut self.session {
                session.linger = Some(Instant::now() + SAVED_SCREEN);
            }
        }
        if failed {
            self.end_session();
        }
    }

    /// Re-reads `calibration.yaml` and applies its box (unless `handos.yaml` sets one) and pinch.
    fn reload_calibration(&mut self) -> Result<Value, RpcError> {
        let calibration = match paths::calibration_file() {
            Some(path) => Calibration::load(&path).map_err(|e| RpcError::failed(e.to_string()))?,
            None => None,
        };
        let (config, sources) = Config::from_settings(
            &self.settings,
            calibration.as_ref(),
            self.arrangement.as_ref(),
        );
        self.pipeline.set_box(config.mapping_box);
        self.pipeline.set_pinch(config.pinch, &mut self.desktop);
        self.pipeline.set_layout(config.target, config.arrangement);
        self.sources = sources;
        tracing::info!(
            source = sources.mapping_box.name(),
            pinch_calibrated = sources.pinch_calibrated,
            "calibration loaded"
        );
        Ok(self.calibration_json())
    }

    fn calibration_json(&self) -> Value {
        let config = self.pipeline.config();
        json!({
            "box": { "value": config.mapping_box, "source": self.sources.mapping_box.name() },
            "pinch": {
                "space": space_name(config.pinch.space),
                "open_hu": config.pinch.open_hu,
                "closed_hu": config.pinch.closed_hu,
                "source": if self.sources.pinch_calibrated { "calibration.yaml" } else { "default" },
            },
        })
    }

    // ---- control socket -----------------------------------------------------------------

    fn accept(&mut self, listener: &std::os::unix::net::UnixListener) -> io::Result<()> {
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
    }

    fn close(&mut self, id: u64) {
        if let Some(token) = self.conns.get_mut(&id).and_then(|c| c.token.take()) {
            self.handle.remove(token);
        }
        self.forget(id);
    }

    fn reply(&mut self, conn: u64, id: &Value, result: Result<Value, RpcError>) {
        let bytes = control::response(id, result);
        if let Some(c) = self.conns.get_mut(&conn)
            && let Err(err) = c.send(&bytes)
        {
            tracing::debug!(%err, conn, "dropping control client");
            self.close(conn);
        }
    }

    fn broadcast(&mut self, topic: &str, params: Value) {
        let bytes = control::notification(topic, params);
        let ids: Vec<u64> = self
            .conns
            .iter()
            .filter(|(_, c)| c.topics.iter().any(|t| t == topic))
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            if let Some(c) = self.conns.get_mut(&id)
                && c.send(&bytes).is_err()
            {
                self.close(id);
            }
        }
    }

    fn request(&mut self, conn: u64, req: Request) {
        tracing::debug!(method = req.method, "control request");
        let result = if req.method == "calibrate.run" {
            match self.start_run(conn, &req) {
                Ok(()) => return, // answered when the flow is done
                Err(e) => Err(e),
            }
        } else {
            self.call(conn, &req.method, &req.params)
        };
        if let Some(id) = &req.id {
            self.reply(conn, id, result);
        }
    }

    fn call(&mut self, conn: u64, method: &str, params: &Value) -> Result<Value, RpcError> {
        let now_us = trace_cmd::monotonic_us().map_err(|e| RpcError::failed(e.to_string()))?;
        match method {
            "status" => Ok(self.status_json()),
            "mode.get" => Ok(json!({ "mode": mode_name(self.pipeline.mode()) })),
            "clutch.toggle" | "clutch.sleep" | "clutch.wake" => {
                let changed = match method {
                    "clutch.toggle" => self.pipeline.toggle(now_us, &mut self.desktop),
                    "clutch.sleep" => self
                        .pipeline
                        .command(Mode::Sleep, now_us, &mut self.desktop),
                    _ => self
                        .pipeline
                        .command(Mode::Default, now_us, &mut self.desktop),
                };
                if self.pipeline.mode() == Mode::Sleep {
                    self.desktop.release_all();
                }
                if let Some(mode) = changed {
                    self.mode_changed(mode);
                }
                Ok(json!({ "mode": mode_name(self.pipeline.mode()) }))
            }
            "tracker.pause" => {
                if self.session.is_some() {
                    self.fail_session(RpcError::failed("paused during calibration"));
                }
                if !self.paused {
                    self.paused = true;
                    self.suspend();
                    self.apply_rate();
                    tracing::info!("paused: camera off");
                }
                Ok(json!({ "paused": true }))
            }
            "tracker.resume" => {
                if self.paused {
                    self.paused = false;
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
                self.suspend();
                self.signal.stop();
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
        tracing::info!(path = %path.display(), "recording");
        self.recorder = Some(Recorder {
            writer,
            path: path.clone(),
            packets: 0,
        });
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
            "mode": mode_name(self.pipeline.mode()),
            "paused": self.paused,
            "pid": std::process::id(),
            "uptime_s": self.started.elapsed().as_secs(),
            "tracker": {
                "state": self.tracker_state(),
                "pid": self.tracker.as_ref().map(Tracker::id),
                "fps": self.status.fps,
                "infer_ms": self.status.infer_ms,
                "dropped": self.status.dropped,
                "error": self.status.error,
                "frames": self.frames.count,
            },
            "outputs": outputs,
            "target": self.pipeline.target().map(|t| t.name.clone()),
            "layout": {
                "target": match &self.pipeline.config().target {
                    handos::settings::Target::ActiveOutput => "active-output".to_owned(),
                    handos::settings::Target::AllOutputs => "all-outputs".to_owned(),
                    handos::settings::Target::Named(name) => name.clone(),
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

/// `layout.yaml`, or `None` (with a warning if it is broken).
fn load_arrangement() -> Option<Arrangement> {
    let path = paths::layout_file()?;
    Arrangement::load(&path)
        .map_err(|err| tracing::warn!(%err, "ignoring layout.yaml"))
        .ok()
        .flatten()
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Sleep => "sleep",
        Mode::Default => "default",
    }
}

fn space_name(space: PinchSpace) -> &'static str {
    match space {
        PinchSpace::Image => "image",
        PinchSpace::World => "world",
        PinchSpace::Local => "local",
    }
}

fn load_replay(path: &Path, speed: f64) -> Result<Replay> {
    if !(speed.is_finite() && speed > 0.0) {
        bail!("--speed must be positive for a daemon replay");
    }
    let file = File::open(path).with_context(|| format!("open trace {}", path.display()))?;
    let mut reader = TraceReader::new(BufReader::new(file))?;
    let mut packet = Vec::new();
    let mut frames = Vec::new();
    while reader.read_packet(&mut packet)? {
        if packet.first() == Some(&MSG_FRAME) {
            frames.push(decode_frame(&packet).context("decode trace frame")?);
        }
    }
    let t0 = frames.first().map_or(0, |f| f.t_capture_us);
    Ok(Replay {
        frames,
        next: 0,
        start: Instant::now(),
        base_us: trace_cmd::monotonic_us()?,
        t0,
        speed,
    })
}

pub fn run(options: Options) -> Result<()> {
    // Bind first: a second daemon fails here, before it touches the display.
    let listener = Listener::bind()?;
    let socket = listener.path.clone();
    let control_path = paths::control_socket().context("set XDG_RUNTIME_DIR")?;
    let control_listener = ControlListener::bind(&control_path)?;

    let calibration = match paths::calibration_file() {
        Some(path) => Calibration::load(&path)
            .map_err(|err| tracing::warn!(%err, "ignoring calibration.yaml"))
            .ok()
            .flatten(),
        None => None,
    };
    let arrangement = load_arrangement();
    let (config, sources) = Config::from_settings(
        &options.settings,
        calibration.as_ref(),
        arrangement.as_ref(),
    );
    tracing::info!(
        mapping_box = sources.mapping_box.name(),
        pinch_calibrated = sources.pinch_calibrated,
        "configuration"
    );
    let replay = options
        .replay
        .as_deref()
        .map(|path| load_replay(path, options.speed))
        .transpose()?;

    let mut event_loop: EventLoop<'static, Daemon> =
        EventLoop::try_new().context("create event loop")?;
    let handle = event_loop.handle();
    let signal = event_loop.get_signal();
    handle
        .insert_source(
            Signals::new(&[Signal::SIGINT, Signal::SIGTERM])?,
            |_, _, daemon: &mut Daemon| {
                tracing::info!("signal: shutting down");
                daemon.suspend();
                daemon.signal.stop();
            },
        )
        .map_err(|e| e.error)?;

    let backend = if options.headless {
        Backend::Headless(Headless)
    } else {
        let outputs = match &options.settings.overlay.outputs {
            Outputs::All => OverlayOutputs::All,
            Outputs::Named(names) => OverlayOutputs::Named(names.clone()),
        };
        let (wayland, queue) = handos_platform_wayland::connect(outputs)
            .context("connect to the Wayland display (or pass --headless)")?;
        let source = WaylandSource::new(wayland.connection().clone(), queue);
        handle
            .insert_source(source, |_, queue, daemon: &mut Daemon| {
                match daemon.desktop.inner_mut() {
                    Backend::Wayland(wayland) => queue.dispatch_pending(wayland.as_mut()),
                    Backend::Headless(_) => Ok(0),
                }
            })
            .map_err(|e| anyhow!("watch the Wayland connection: {}", e.error))?;
        Backend::Wayland(Box::new(wayland))
    };

    handle
        .insert_source(
            Generic::new(listener, Interest::READ, Trigger::Level),
            |_, listener, daemon: &mut Daemon| {
                let conn = match listener.accept() {
                    Ok(conn) => conn,
                    Err(err)
                        if matches!(
                            err.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) =>
                    {
                        return Ok(PostAction::Continue);
                    }
                    Err(err) => return Err(err),
                };
                let is_tracker = daemon.tracker.as_ref().is_some_and(|child| {
                    peer_pid(conn.as_fd()).is_ok_and(|pid| descends_from(pid, child.id()))
                });
                if is_tracker && daemon.connection.is_none() {
                    daemon.sender = conn.try_clone().ok();
                    daemon.rate = None;
                    let mut buf = vec![0; MAX_PACKET];
                    daemon.connection = Some(
                        daemon
                            .handle
                            .insert_source(
                                Generic::new(conn, Interest::READ, Trigger::Level),
                                move |_, fd, daemon: &mut Daemon| {
                                    daemon.read_tracker(fd.as_fd(), &mut buf)
                                },
                            )
                            .map_err(|e| io::Error::other(e.error))?,
                    );
                    daemon.apply_rate();
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| e.error)?;

    handle
        .insert_source(
            Generic::new(control_listener, Interest::READ, Trigger::Level),
            |_, listener, daemon: &mut Daemon| {
                daemon.accept(&listener.listener)?;
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| e.error)?;

    handle
        .insert_source(Timer::immediate(), |_, _, daemon: &mut Daemon| {
            daemon.housekeeping();
            TimeoutAction::ToDuration(HOUSEKEEPING)
        })
        .map_err(|e| anyhow!("start the housekeeping timer: {}", e.error))?;

    if replay.is_some() {
        handle
            .insert_source(Timer::immediate(), |_, _, daemon: &mut Daemon| {
                daemon.replay_tick()
            })
            .map_err(|e| anyhow!("start the replay timer: {}", e.error))?;
    }

    let t = &options.settings.tracker;
    let tracker_args = vec![
        "--camera".into(),
        t.camera.clone(),
        "--width".into(),
        t.resolution[0].to_string(),
        "--height".into(),
        t.resolution[1].to_string(),
        "--fps".into(),
        t.fps.to_string(),
    ];
    let tracker_command = match &options.tracker {
        Some(path) => vec![path.to_string_lossy().into_owned()],
        None => t.command.clone(),
    };
    let recorder = options
        .record
        .as_deref()
        .map(|path| {
            trace_cmd::writer(path).map(|writer| Recorder {
                writer,
                path: path.to_owned(),
                packets: 0,
            })
        })
        .transpose()?;

    let mut daemon = Daemon {
        settings: options.settings,
        config_path: options.config_path,
        sources,
        tracker_command,
        tracker_args,
        socket,
        tracker: None,
        connection: None,
        sender: None,
        exit_watch: None,
        frames: Frames::default(),
        pipeline: Pipeline::new(config),
        desktop: Guarded::new(backend),
        wanted: Rate::Active { fps: 15 },
        rate: None,
        last_frame: None,
        last_invalid: None,
        deadline: Instant::now(),
        attempts: 0,
        recorder,
        started: Instant::now(),
        paused: false,
        status: TrackerStatus::default(),
        vulkan_driver: options.vulkan_driver,
        session: None,
        arrangement,
        bench: None,
        replay,
        replay_path: options.replay,
        conns: BTreeMap::new(),
        next_conn: 0,
        last_state: "",
        handle,
        signal,
    };
    tracing::info!(control = %control_path.display(), "daemon ready");

    // A panic anywhere in the loop must not leave a button pressed: catch it, release, exit 1.
    let result = catch_unwind(AssertUnwindSafe(|| {
        event_loop.run(None, &mut daemon, |_| {})
    }));

    // Every exit path releases held buttons and clears the overlay before input goes away.
    daemon.desktop.release_all();
    let cleanup = catch_unwind(AssertUnwindSafe(|| daemon.suspend()));
    if let Err(err) = daemon.desktop.flush() {
        tracing::warn!(%err, "could not flush the final input events");
    }
    if let Some(rec) = daemon.recorder.as_mut() {
        rec.writer.flush().context("flush trace recording")?;
    }
    match result {
        Ok(run) => {
            cleanup.map_err(|_| anyhow!("panic while shutting down"))?;
            run.context("dispatch daemon events")
        }
        Err(_) => {
            tracing::error!("the daemon panicked; buttons released, exiting for a restart");
            Err(anyhow!("daemon panicked"))
        }
    }
}
