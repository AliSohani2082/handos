//! `handos trace`: recording the tracker's packets and playing them back.

#![allow(unsafe_code, reason = "libc signal-mask calls")]

use std::{
    fs::File,
    io::{BufReader, BufWriter},
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use handos_host::{Config, Inline, StandIn};
use handos_platform::{Desktop, Headless, PlatformError};
use handos_platform_wayland::{OverlayOutputs, dispatch};
use handos_proto::{
    HandFrame, MSG_FRAME, decode_frame,
    trace::{TraceReader, TraceWriter},
};
use handos_script::Bundle;

use crate::clock::now_us;

/// While waiting for the next frame, Wayland events are handled at least this often.
const DISPATCH_SLICE: Duration = Duration::from_millis(20);

pub fn writer(path: &Path) -> Result<TraceWriter<BufWriter<File>>> {
    let file =
        File::create_new(path).with_context(|| format!("create trace {}", path.display()))?;
    Ok(TraceWriter::new(BufWriter::new(file), now_us())?)
}

/// Every hand frame of a trace.
pub fn frames(path: &Path) -> Result<Vec<HandFrame>> {
    let file = File::open(path).with_context(|| format!("open trace {}", path.display()))?;
    let mut reader = TraceReader::new(BufReader::new(file))?;
    let mut packet = Vec::new();
    let mut frames: Vec<HandFrame> = Vec::new();
    while reader.read_packet(&mut packet)? {
        if packet.first() != Some(&MSG_FRAME) {
            continue;
        }
        let count = frames.len();
        let frame = decode_frame(&packet).with_context(|| format!("decode frame {count}"))?;
        if frames
            .last()
            .is_some_and(|last| last.t_capture_us > frame.t_capture_us)
        {
            bail!("trace capture time moved backwards at frame {count}");
        }
        frames.push(frame);
    }
    Ok(frames)
}

pub struct ReplayOptions {
    pub config: Config,
    /// The scripts to run, and what they read as `h.config`.
    pub bundle: Bundle,
    pub settings: serde_json::Value,
    /// 0 runs as fast as possible.
    pub speed: f64,
    /// No Wayland: hands and scripts run, nothing is drawn or sent.
    pub headless: bool,
    /// Start awake instead of waiting for the wake gesture.
    pub awake: bool,
}

/// Plays a trace on the trace's own clock. Without `headless`, the canvas appears on the overlay
/// and the system pointer moves.
pub fn replay(path: &Path, options: &ReplayOptions) -> Result<()> {
    let speed = options.speed;
    if !speed.is_finite() || speed < 0.0 {
        bail!("replay speed must be finite and non-negative");
    }
    let frames = frames(path)?;
    let mode_changes = if options.headless {
        play(&frames, options, Headless, |_, left| {
            std::thread::sleep(left);
            Ok(())
        })
    } else {
        let (mut wayland, mut queue) = handos_platform_wayland::connect(OverlayOutputs::All)
            .context("connect to the Wayland display (or pass --headless)")?;
        wayland.warm_up(&mut queue)?;
        play(&frames, options, wayland, |wayland, left| {
            dispatch(&mut queue, wayland, left.min(DISPATCH_SLICE))
        })
    }?;
    tracing::info!(frames = frames.len(), mode_changes, "replay complete");
    Ok(())
}

/// Feeds the frames to a host of its own when they are due. `pump` handles the desktop's events
/// and waits for at most the given time. Returns how often the mode changed.
fn play<D: Desktop>(
    frames: &[HandFrame],
    options: &ReplayOptions,
    desktop: D,
    mut pump: impl FnMut(&mut D, Duration) -> Result<(), PlatformError>,
) -> Result<u64> {
    let first_us = frames.first().map_or(0, |frame| frame.t_capture_us);
    let mut inline = Inline::new(
        options.config.clone(),
        options.settings.clone(),
        StandIn::default(),
        desktop,
        first_us,
    );
    inline.load(options.bundle.clone())?;
    if options.awake {
        inline.host.wake(first_us, &mut inline.desktop);
        inline.settle();
    }
    let mut changes = 0;
    let mut mode = inline.host.mode().to_owned();
    let started = Instant::now();
    let mut played = Ok(());
    for frame in frames {
        let since = Duration::from_micros(frame.t_capture_us - first_us);
        let due = if options.speed > 0.0 {
            since.div_f64(options.speed)
        } else {
            Duration::ZERO
        };
        loop {
            let left = due.saturating_sub(started.elapsed());
            played = pump(&mut inline.desktop, left);
            if left.is_zero() || played.is_err() {
                break;
            }
        }
        if played.is_err() {
            break;
        }
        inline.frame(frame, frame.t_capture_us);
        if inline.host.mode() != mode {
            mode = inline.host.mode().to_owned();
            changes += 1;
        }
    }
    // Whether or not all went well: let go of everything and clear the overlay.
    let now = inline.now_us();
    inline.host.close(now, &mut inline.desktop);
    let flushed = pump(&mut inline.desktop, Duration::ZERO);
    played?;
    flushed.context("flush the final input events")?;
    Ok(changes)
}

/// `handos trace record`: asks the running daemon to record its tracker packets into `file`
/// until Ctrl-C or `seconds`, then stops the recording.
pub fn record(file: &Path, seconds: Option<f64>) -> Result<()> {
    let path = std::path::absolute(file).context("resolve the trace path")?;
    if let Some(s) = seconds
        && !(s.is_finite() && s > 0.0)
    {
        bail!("--seconds must be positive");
    }
    // Block the signals before the recording starts, so Ctrl-C ends the wait below instead of
    // killing the client with the recording still running.
    let set = signal_set();
    // SAFETY: set is a valid, initialised signal set; no other thread exists in the CLI.
    unsafe { libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) };
    let mut client = crate::client::Client::connect()?;
    let start = client.call("trace.record", serde_json::json!({ "path": path }))?;
    eprintln!(
        "recording to {} — {}",
        path.display(),
        match seconds {
            Some(s) => format!("{s} s"),
            None => "Ctrl-C to stop".into(),
        }
    );
    let waited = (|| -> Result<()> {
        // A status packet can arrive long before the first picture. Leave the daemon
        // free to process both, and keep Ctrl-C working while the camera opens.
        if seconds.is_some()
            && let Some(before) = start["before_open"].as_u64()
        {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                if wait_signal(&set, Some(Duration::from_millis(20))) {
                    return Ok(());
                }
                let status = client.call("status", serde_json::json!({}))?;
                if status["tracker"]["frames"].as_u64() != Some(before) {
                    break;
                }
                if status["paused"] == true || Instant::now() >= deadline {
                    bail!("the camera did not deliver a picture");
                }
            }
        }
        wait_signal(&set, seconds.map(Duration::from_secs_f64));
        Ok(())
    })();
    let done = client.call("trace.record", serde_json::json!({ "stop": true }))?;
    waited?;
    eprintln!(
        "recorded {} packets",
        done.get("packets")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    );
    Ok(())
}

fn signal_set() -> libc::sigset_t {
    // SAFETY: zeroed is a valid starting value that sigemptyset then initialises.
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: set points to a writable sigset_t.
    unsafe {
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
    }
    set
}

/// Returns true for SIGINT or SIGTERM (blocked by the caller), false on timeout.
fn wait_signal(set: &libc::sigset_t, timeout: Option<Duration>) -> bool {
    let deadline = timeout.map(|t| Instant::now() + t);
    loop {
        let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        if left == Some(Duration::ZERO) {
            return false;
        }
        let slice = left.unwrap_or(Duration::from_secs(3600));
        let ts = libc::timespec {
            tv_sec: slice.as_secs() as libc::time_t,
            tv_nsec: slice.subsec_nanos() as libc::c_long,
        };
        // SAFETY: set and ts are valid for the call; a null info pointer is allowed.
        let got = unsafe { libc::sigtimedwait(set, std::ptr::null_mut(), &ts) };
        if got > 0 {
            return true;
        }
    }
}
