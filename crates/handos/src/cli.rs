use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Hands-free desktop pointer")]
pub struct Cli {
    /// Settings file (default: ~/.config/handos/handos.yaml).
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Track hands and drive the pointer and overlay.
    Daemon {
        #[arg(long)]
        record: Option<PathBuf>,
        /// Run this tracker program instead of `tracker.command`.
        #[arg(long)]
        tracker: Option<PathBuf>,
        /// No Wayland: frames run through the pipeline, nothing is drawn or sent (tests, CI).
        #[arg(long)]
        headless: bool,
        /// Play a trace instead of starting the tracker.
        #[arg(long)]
        replay: Option<PathBuf>,
        /// Replay speed (with --replay).
        #[arg(long, default_value_t = 1.0, requires = "replay")]
        speed: f64,
    },
    /// Print the running daemon's state as JSON.
    Status,
    /// Wake if asleep, sleep if awake.
    Toggle,
    Sleep,
    Wake,
    /// Turn the camera off (the mode is kept).
    Pause,
    Resume,
    /// Check the desktop, GPU, tracker, model and camera.
    Doctor,
    /// Measure the PRD budgets: live against the daemon, or jitter offline on a trace.
    Bench {
        /// Seconds per phase (asleep, then hands up).
        #[arg(long, default_value_t = 20)]
        seconds: u64,
        /// Offline: replay this trace headless and report pointer jitter.
        #[arg(long)]
        jitter: Option<PathBuf>,
        /// Still windows for --jitter (a `.reps.json`; its `hold` windows are used).
        #[arg(long, requires = "jitter")]
        windows: Option<PathBuf>,
        /// Output size for --jitter, as WIDTHxHEIGHT.
        #[arg(long, default_value = "1920x1080", requires = "jitter")]
        output: String,
    },
    /// Measure your comfortable reach and pinch, hands-free, with guidance on screen.
    Calibrate {
        /// Seconds each position is held still and averaged.
        #[arg(long, default_value_t = 1.0)]
        seconds: f64,
        /// Show the calibration on this output (e.g. HDMI-A-1), or `all` for every screen as
        /// arranged with `handos layout`, instead of asking.
        #[arg(long)]
        output: Option<String>,
    },
    /// Arrange the monitors as they stand on your desk, so the hand moves across them as they
    /// really are (a monitor above the laptop, for example).
    Layout,
    /// Record or replay landmark packets.
    Trace {
        #[command(subcommand)]
        command: TraceCommand,
    },
}

#[derive(Subcommand)]
pub enum TraceCommand {
    /// Record the running daemon's tracker packets until Ctrl-C (or --seconds).
    Record {
        file: PathBuf,
        #[arg(long)]
        seconds: Option<f64>,
    },
    /// Replay packets on the trace clock (speed 0 runs as fast as possible).
    Replay {
        file: PathBuf,
        #[arg(long, default_value_t = 1.0)]
        speed: f64,
        /// No Wayland: nothing is drawn and the pointer does not move.
        #[arg(long)]
        headless: bool,
        /// Start awake instead of waiting for the open-palm wake gesture.
        #[arg(long)]
        awake: bool,
    },
}
