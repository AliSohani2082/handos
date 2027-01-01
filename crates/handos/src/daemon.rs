//! `handos daemon`: one calloop thread that supervises the tracker, runs each frame through the
//! host, passes events and commands between the host and the script thread, and serves the control
//! socket.

mod backend;
mod calibrate;
mod requests;
mod scripts;
mod watch;

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufWriter},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use calloop::{
    EventLoop, Interest, LoopHandle, Mode as Trigger, PostAction, RegistrationToken, channel,
    generic::Generic,
    ping,
    signals::{Signal, Signals},
    timer::{TimeoutAction, Timer},
};
use handos::{
    calibration::Calibration,
    configure::{Sources, configure},
    layout::{self, Arrangement},
    paths,
    project::Project,
    settings::{Outputs, Settings},
};
use handos_host::{Guarded, Host, Rate};
use handos_model::HostEvent;
use handos_platform::{Headless, Input as _, System as _};
use handos_platform_wayland::{OverlayOutputs, WaylandSource};
use handos_proto::{
    HandFrame, MSG_CONTROL, MSG_FRAME, PROTOCOL,
    control::{DaemonMsg, MAX_PACKET, TrackerMode, TrackerMsg, decode_control, encode_control},
    decode_frame,
    trace::TraceWriter,
};
use handos_script::World;
use serde_json::json;

use crate::{
    clock::{Clock, HostClock, now_us},
    control::{Conn, ControlListener},
    render_cmd::Performance,
    trace_cmd,
    tracker_proc::{Listener, Tracker, descends_from, peer_pid, recv, send},
};
use backend::{Backend, Kind};
use calibrate::Session;
use scripts::{Deck, Load};
use watch::{Due, Watch};

const HOUSEKEEPING: Duration = Duration::from_millis(250);
/// How much one frame counts in the average times `handos inspect` shows.
const SMOOTHING: f32 = 0.1;

pub struct Options {
    pub settings: Settings,
    pub config_path: PathBuf,
    /// Replaces `tracker.command` (tests, development).
    pub tracker: Option<PathBuf>,
    pub record: Option<PathBuf>,
    /// Hands and scripts run without a desktop connection.
    pub headless: bool,
    /// Play this trace or choreography instead of starting a tracker.
    pub replay: Option<PathBuf>,
    pub speed: f64,
    /// The Vulkan driver choice made in `main`, for `status`.
    pub vulkan_driver: Option<String>,
}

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
    /// It waits for the scripts, and `now_us` says when they were there.
    began_us: Option<u64>,
    t0: u64,
    speed: f64,
}

impl Replay {
    /// How long after the beginning something happens, given the time in the recording.
    fn offset(&self, us: u64) -> u64 {
        (us.saturating_sub(self.t0) as f64 / self.speed) as u64
    }

    /// The next frame with the times it would have if the hands moved now, so that control commands
    /// and frames share one clock.
    fn frame(&self, began_us: u64) -> Option<HandFrame> {
        let mut frame = self.frames.get(self.next)?.clone();
        frame.t_emit_us = began_us + self.offset(frame.t_emit_us.max(frame.t_capture_us));
        frame.t_capture_us = began_us + self.offset(frame.t_capture_us);
        Some(frame)
    }

    /// How far it would be on a computer that keeps up, in seconds of the recording.
    fn seconds(&self) -> Option<f64> {
        let passed = now_us().saturating_sub(self.began_us?);
        Some(passed as f64 * 1e-6 * self.speed)
    }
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
    /// `--tracker`, which wins over the settings.
    tracker_path: Option<PathBuf>,
    socket: PathBuf,
    tracker: Option<Tracker>,
    connection: Option<RegistrationToken>,
    /// A second handle on the tracker connection, for the `set` messages the daemon sends.
    sender: Option<OwnedFd>,
    exit_watch: Option<RegistrationToken>,
    /// Hand frames so far.
    frames: u64,
    host: Host,
    deck: Deck,
    desktop: Guarded<Backend>,
    /// Milliseconds a frame takes in the host, under Wayland with what it draws, and drawing alone.
    host_ms: f32,
    draw_ms: f32,
    /// What the host last asked for; `rate` is what the tracker was last told.
    wanted: Rate,
    rate: Option<TrackerRate>,
    last_invalid: Option<Instant>,
    watch: Watch,
    clock: HostClock,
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
    stopping: bool,
}

impl Daemon {
    // ---- tracker supervision -------------------------------------------------------------

    /// Housekeeping: starts a missing tracker, and stops one that hangs or keeps the camera open.
    fn watchdog(&mut self) {
        if self.replay_path.is_some() {
            return;
        }
        let now = Instant::now();
        // Without a pidfd, poll for the exit (try_wait never blocks).
        if self.exit_watch.is_none()
            && let Some(tracker) = &mut self.tracker
            && tracker.exited().unwrap_or(false)
        {
            tracing::warn!("tracker exited");
            self.lose_tracker(now);
            return;
        }
        // Paused, or asleep with the hotkey wake: no tracker, so no camera.
        let off = self.desired_rate() == TrackerRate::Off;
        match self.watch.due(now, off) {
            None => {}
            Some(Due::Start) => self.start_tracker(now),
            Some(Due::Stalled) => {
                tracing::warn!("the tracker stopped answering: it is started again");
                self.lose_tracker(now);
            }
            Some(Due::Open) => {
                tracing::warn!("the tracker did not say that it closed the camera: it is stopped");
                self.lose_tracker(now);
            }
        }
    }

    fn start_tracker(&mut self, now: Instant) {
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
                self.watch.started(now);
            }
            Err(err) => {
                let command = self.tracker_command.join(" ");
                tracing::warn!(tracker = command, %err, "could not start tracker");
                self.status.error = Some(format!("could not start `{command}`: {err}"));
                self.watch.lost(now);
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
        self.watch.lost(now);
    }

    /// No more frames will come for now: the hands are gone and nothing stays pressed.
    fn suspend(&mut self) {
        self.host.lose_hands(self.clock.now(), &mut self.desktop);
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
            tracing::warn!(%err, "ignoring a packet from the tracker");
            self.last_invalid = Some(now);
        }
    }

    fn packet(&mut self, bytes: &[u8]) -> Result<()> {
        match bytes.first().copied() {
            Some(MSG_FRAME) => {
                let frame = decode_frame(bytes)?;
                self.watch.frame(&frame, Instant::now(), now_us())?;
                self.on_frame(&frame);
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
                    mode,
                    error,
                } => {
                    if let Some(mode) = mode {
                        self.watch.status(mode == TrackerMode::Off, Instant::now());
                    }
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

    fn on_frame(&mut self, frame: &HandFrame) {
        if self.paused {
            return; // a frame already in flight when the tracker was told `off`
        }
        let now = self.clock.sent(frame);
        let started = Instant::now();
        let step = self.host.on_frame(frame, now, &mut self.desktop);
        let average = |mean: &mut f32, took: Duration| {
            *mean += SMOOTHING * (took.as_secs_f32() * 1000.0 - *mean);
        };
        average(&mut self.host_ms, started.elapsed());
        // Since the last frame: what moves by itself is drawn in between.
        let drawing = std::mem::take(&mut self.desktop.inner_mut().drawing);
        average(&mut self.draw_ms, drawing);
        if let Some(bench) = &mut self.bench {
            bench.frames += 1;
            if step.drew {
                bench
                    .latencies_us
                    .push(now_us().saturating_sub(frame.t_capture_us));
            }
        }
        self.wanted = step.rate;
        self.apply_rate();
        self.frames += 1;
        tracing::trace!(seq = frame.seq, hands = frame.hands.len(), "hand frame");
        self.session_frame(now);
    }

    /// After everything the loop had to do: what the desktop answered goes to the host, what
    /// happened goes to the scripts, and what is due is done.
    fn finish_turn(&mut self) {
        self.host.collect(&mut self.desktop);
        let now = self.clock.now();
        if self.host.deadline().is_some_and(|due| due <= now) {
            self.host.tick(now, &mut self.desktop);
        }
        let events = self.host.take_events();
        for event in &events {
            if let HostEvent::Mode { name, .. } = event {
                self.broadcast("mode.changed", json!({ "mode": name }));
                self.apply_rate();
            }
        }
        let answers = self.replay.is_some() && !events.is_empty();
        self.deck.send(events);
        if answers {
            self.deck.ask();
        }
    }

    /// Settings that came with new scripts. Whatever a running daemon cannot change is said.
    fn take_settings(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.settings, settings);
        if self.settings == old {
            return;
        }
        tracing::info!("settings loaded");
        if let Err(error) = self.reload_calibration() {
            tracing::warn!("{}", error.message);
        }
        if self.settings.overlay.outputs != old.overlay.outputs
            || self.settings.overlay.vulkan_driver != old.overlay.vulkan_driver
        {
            tracing::warn!("changes under `overlay:` take effect when the daemon starts again");
        }
        if self.settings.tracker != old.tracker {
            tracing::info!("the tracker starts again with its new settings");
            (self.tracker_command, self.tracker_args) =
                tracker_command(&self.settings, self.tracker_path.as_deref());
            let now = Instant::now();
            self.lose_tracker(now);
            self.watch = Watch::new(now);
        }
        self.apply_rate();
    }

    fn desired_rate(&self) -> TrackerRate {
        let t = &self.settings.tracker;
        // A recording may be played to a handOs that is awake.
        if (self.session.is_some() || self.recorder.is_some()) && !self.paused {
            return TrackerRate::Active(t.fps);
        }
        if self.paused || (self.host.asleep() && !self.settings.clutch.wake.by_gesture()) {
            return TrackerRate::Off;
        }
        match self.wanted {
            Rate::Full => TrackerRate::Active(t.fps),
            Rate::Half => TrackerRate::Active((t.fps / 2.0).max(t.idle_fps)),
            Rate::Idle => TrackerRate::Idle(t.idle_fps),
        }
    }

    /// Tells the tracker the rate the daemon wants, if it changed (adaptive rate, C7; `off`
    /// while paused or asleep with the hotkey wake).
    fn apply_rate(&mut self) {
        let want = self.desired_rate();
        self.watch.want(want == TrackerRate::Off, Instant::now());
        if self.rate == Some(want) {
            return;
        }
        let Some(fd) = &self.sender else {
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
        self.check_session();
        self.watch_scripts();
        self.deck.tell(self.desktop.features());
        let state = self.tracker_state();
        self.host.set_trouble(match state {
            "paused" => Some("paused"),
            "error" | "restarting" => Some("no camera"),
            _ => None,
        });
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

    // ---- replay ---------------------------------------------------------------------------

    /// Goes on with whatever is due next: a frame, an animation, or a timer of a script. Time stands
    /// still until everything that follows from it is done, so a computer that is too slow takes
    /// longer, but it does the same.
    ///
    /// Returns how long it is until the next step. While the scripts are at work that is unknown;
    /// their answer wakes the loop.
    fn replay_step(&mut self) -> Option<Duration> {
        if !self.deck.idle() {
            return None;
        }
        let now = now_us();
        let replay = self.replay.as_mut()?;
        let began_us = *replay.began_us.get_or_insert(now);
        let Some(frame) = replay.frame(began_us) else {
            tracing::info!(frames = self.frames, "replay finished");
            self.replay = None;
            self.clock.stop_at(u64::MAX);
            self.suspend();
            return None;
        };
        let deadlines = [self.host.deadline(), self.deck.deadline()];
        let before = deadlines.into_iter().flatten().min().and_then(|due| {
            // Somebody who is late does not turn the clock back, and nobody may stop it.
            let due = due.max(self.clock.reached() + 1);
            (due < frame.t_emit_us).then_some(due)
        });
        let due = before.unwrap_or(frame.t_emit_us);
        self.clock.stop_at(due);
        if now < due {
            return Some(Duration::from_micros(due - now));
        }
        if before.is_none() {
            replay.next += 1;
            self.on_frame(&frame);
        }
        self.finish_turn();
        if self.deck.idle() {
            self.deck.ask();
        }
        // Without scripts nobody answers.
        self.deck.idle().then_some(Duration::ZERO)
    }
}

/// `layout.yaml`, or `None` (with a warning if it is broken).
fn load_arrangement() -> Option<Arrangement> {
    let path = paths::layout_file()?;
    layout::load(&path)
        .map_err(|err| tracing::warn!(%err, "ignoring layout.yaml"))
        .ok()
        .flatten()
}

/// Whoever started the daemon had it ignore SIGHUP, as `nohup` does.
fn outlives_the_terminal() -> bool {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let ignored = status.lines().find_map(|line| line.strip_prefix("SigIgn:"));
    let ignored = ignored.and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok());
    ignored.is_some_and(|mask| mask & 1 != 0)
}

/// The program to start as the tracker, and its arguments.
fn tracker_command(settings: &Settings, given: Option<&Path>) -> (Vec<String>, Vec<String>) {
    let t = &settings.tracker;
    let args = vec![
        "--camera".into(),
        t.camera.clone(),
        "--width".into(),
        t.resolution[0].to_string(),
        "--height".into(),
        t.resolution[1].to_string(),
        "--fps".into(),
        t.fps.to_string(),
    ];
    let command = match given {
        Some(path) => vec![path.to_string_lossy().into_owned()],
        None => t.program(),
    };
    (command, args)
}

fn load_replay(path: &Path, speed: f64) -> Result<Replay> {
    if !(speed.is_finite() && speed > 0.0) {
        bail!("--speed must be positive for a daemon replay");
    }
    let frames = Performance::read(path, None)?.frames;
    let t0 = frames.first().map_or(0, |f| f.t_capture_us);
    Ok(Replay {
        frames,
        next: 0,
        began_us: None,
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
    let (config, sources) = configure(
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
    let mut signals = vec![Signal::SIGINT, Signal::SIGTERM];
    if !outlives_the_terminal() {
        signals.push(Signal::SIGHUP);
    }
    handle
        .insert_source(Signals::new(&signals)?, |event, (), daemon: &mut Daemon| {
            tracing::info!(signal = ?event.signal(), "shutting down");
            daemon.stopping = true;
        })
        .map_err(|e| e.error)?;

    let backend = if options.headless {
        Kind::Headless(Headless)
    } else {
        // They are there before the first text is, or it waits a little.
        std::thread::spawn(handos_render::load_fonts);
        let wayland = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let outputs = match &options.settings.overlay.outputs {
                Outputs::All => OverlayOutputs::All,
                Outputs::Named(names) => OverlayOutputs::Named(names.clone()),
            };
            handos_platform_wayland::connect(outputs).map_err(|error| error.to_string())
        } else {
            Err("WAYLAND_DISPLAY is unset".into())
        };
        let (ping, answered) = ping::make_ping().context("create the wake-up")?;
        handle
            .insert_source(answered, |(), (), _| {})
            .map_err(|e| anyhow!("watch the wake-up: {}", e.error))?;
        let wake = Arc::new(move || ping.ping());
        match wayland {
            Ok((mut wayland, mut queue)) => {
                wayland.warm_up(&mut queue)?;
                let source = WaylandSource::new(wayland.connection().clone(), queue);
                handle
                    .insert_source(source, |_, queue, daemon: &mut Daemon| {
                        match &mut daemon.desktop.inner_mut().kind {
                            Kind::Wayland(wayland) => queue.dispatch_pending(wayland.as_mut()),
                            Kind::Headless(_) | Kind::X11(_) => Ok(0),
                        }
                    })
                    .map_err(|e| anyhow!("watch the Wayland connection: {}", e.error))?;
                wayland.set_waker(wake);
                Kind::Wayland(Box::new(wayland))
            }
            Err(wayland) => {
                let x11 = if std::env::var_os("DISPLAY").is_some() {
                    let outputs = match &options.settings.overlay.outputs {
                        Outputs::All => handos_platform_x11::OverlayOutputs::All,
                        Outputs::Named(names) => {
                            handos_platform_x11::OverlayOutputs::Named(names.clone())
                        }
                    };
                    handos_platform_x11::connect(outputs).map_err(|error| error.to_string())
                } else {
                    Err("DISPLAY is unset".into())
                };
                let x11 = x11.map_err(|x11| {
                    anyhow!(
                        "connect to the desktop (Wayland: {wayland}, X11: {x11}) or pass --headless"
                    )
                })?;
                let fd = x11
                    .as_fd()
                    .try_clone_to_owned()
                    .context("watch the X11 connection")?;
                handle
                    .insert_source(
                        Generic::new(fd, Interest::READ, Trigger::Level),
                        |_, _, _| Ok(PostAction::Continue),
                    )
                    .map_err(|e| anyhow!("watch the X11 connection: {}", e.error))?;
                x11.set_waker(wake);
                tracing::info!("connected to X11");
                Kind::X11(Box::new(x11))
            }
        }
    };
    let desktop = Guarded::new(Backend::new(backend));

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

    let (messages, incoming) = channel::channel();
    handle
        .insert_source(incoming, |event, (), daemon: &mut Daemon| {
            if let channel::Event::Msg(message) = event {
                daemon.hear(message);
            }
        })
        .map_err(|e| anyhow!("listen to the scripts: {}", e.error))?;
    let world = World::default();
    let clock = Clock::default();
    let deck = Deck::new(
        &options.settings,
        Project::open(&options.config_path)?,
        world.clone(),
        desktop.features(),
        clock.clone(),
        messages,
    )?;

    let (tracker_command, tracker_args) =
        tracker_command(&options.settings, options.tracker.as_deref());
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
        tracker_path: options.tracker,
        socket,
        tracker: None,
        connection: None,
        sender: None,
        exit_watch: None,
        frames: 0,
        host: Host::new(config, world),
        deck,
        desktop,
        host_ms: 0.0,
        draw_ms: 0.0,
        wanted: Rate::Half,
        rate: None,
        last_invalid: None,
        watch: Watch::new(Instant::now()),
        clock: HostClock::new(clock),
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
        stopping: false,
    };
    let settings = daemon.settings.clone();
    daemon
        .deck
        .load(Load::Start, None, settings.clone(), settings);
    tracing::info!(control = %control_path.display(), "daemon ready");

    // A panic anywhere in the loop must not leave a button pressed: catch it, release, exit 1.
    let result = catch_unwind(AssertUnwindSafe(|| {
        while !daemon.stopping {
            let host_wait = if daemon.replay.is_some() {
                daemon.replay_step()
            } else {
                let due = daemon.host.deadline();
                due.map(|due| Duration::from_micros(due.saturating_sub(daemon.clock.now())))
            };
            let x11_wait = match &daemon.desktop.inner().kind {
                Kind::X11(x11) => x11
                    .deadline()
                    .map(|due| due.saturating_duration_since(Instant::now())),
                _ => None,
            };
            let wait = host_wait.into_iter().chain(x11_wait).min();
            event_loop.dispatch(wait, &mut daemon)?;
            if let Kind::X11(x11) = &mut daemon.desktop.inner_mut().kind {
                x11.dispatch()?;
            }
            daemon.finish_turn();
            // The host can issue requests with replies and thereby pull X events off the socket.
            if let Kind::X11(x11) = &mut daemon.desktop.inner_mut().kind {
                x11.dispatch()?;
            }
            daemon.desktop.inner_mut().present()?;
        }
        Ok::<_, anyhow::Error>(())
    }));

    // Every exit path releases held buttons and clears the overlay before input goes away.
    daemon.desktop.release_all();
    let cleanup = catch_unwind(AssertUnwindSafe(|| {
        daemon.host.close(daemon.clock.now(), &mut daemon.desktop);
    }));
    if let Err(err) = daemon.desktop.flush() {
        tracing::warn!(%err, "could not flush the final input events");
    }
    if let Some(rec) = daemon.recorder.as_mut() {
        rec.writer.flush().context("flush trace recording")?;
    }
    match result {
        Ok(run) => {
            daemon.deck.close();
            cleanup.map_err(|_| anyhow!("panic while shutting down"))?;
            run.context("dispatch daemon events")
        }
        Err(_) => {
            tracing::error!("the daemon panicked; buttons released, exiting for a restart");
            Err(anyhow!("daemon panicked"))
        }
    }
}
