use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Control a Linux desktop with your hands")]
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
        /// No desktop: frames run through the pipeline, nothing is drawn or sent (tests, CI).
        #[arg(long)]
        headless: bool,
        /// Play a recording or a choreography from `scenarios/` instead of starting the tracker.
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
    /// Write a starter script, settings and editor configuration.
    Init {
        /// Replace files that are there already.
        #[arg(long)]
        force: bool,
    },
    /// Check the scripts without touching the running session.
    Check {
        /// A script, or a directory with an init.luau, instead of your own.
        path: Option<PathBuf>,
    },
    /// Check the scripts, then make them the running ones.
    Apply {
        /// A script, or a directory with an init.luau, instead of your own.
        path: Option<PathBuf>,
        /// Apply again whenever a file changes.
        #[arg(long)]
        watch: bool,
    },
    /// Try scripts with desktop actions only announced, until Ctrl-C.
    Preview {
        /// A script, or a directory with an init.luau, instead of your own.
        path: Option<PathBuf>,
        /// Go back to the applied scripts.
        #[arg(long, conflicts_with = "path")]
        stop: bool,
    },
    /// Run the previous scripts that worked.
    Rollback,
    /// Run a line of Luau in the daemon and print its value.
    Eval {
        code: String,
    },
    /// Print the base mode, or set it.
    Mode {
        name: Option<String>,
    },
    /// Show or hide the debug overlay.
    Hud {
        state: OnOff,
    },
    /// Print what scripts logged.
    Logs {
        /// Keep printing what follows.
        #[arg(short, long)]
        follow: bool,
        /// How many lines of history to print.
        #[arg(short = 'n', long, default_value_t = 100)]
        lines: u32,
    },
    /// Watch hands, triggers, claims and processes live.
    Inspect {
        /// Print the state once, as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the scripting reference.
    Api {
        /// The Luau type definitions.
        #[arg(long)]
        types: bool,
        /// The source of a standard-library module, such as `pointer`.
        #[arg(long = "std", value_name = "MODULE", conflicts_with = "types")]
        module: Option<String>,
    },
    /// Install, update and remove packages.
    Pkg {
        #[command(subcommand)]
        command: PkgCommand,
    },
    /// Allow a package to use a capability it asks for.
    Grant {
        package: String,
        capability: String,
    },
    /// Take a capability away from a package.
    Revoke {
        package: String,
        capability: String,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum OnOff {
    On,
    Off,
}

#[derive(Subcommand)]
pub enum PkgCommand {
    /// Clone a package. Nothing is granted to it.
    Add {
        /// `<git-url>[@rev]`, or a local repository.
        source: String,
    },
    Remove {
        name: String,
    },
    /// Fetch again; all packages without a name.
    Update {
        name: Option<String>,
    },
    List,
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
    /// Turn a recording, or a choreography from `scenarios/`, into a video of the overlay with the
    /// sounds it makes. Needs ffmpeg but no camera and no desktop.
    Render {
        /// A `.htrace` recording or a `.json` choreography.
        file: PathBuf,
        /// The choreography that was recorded: its script runs, and it answers for the providers.
        #[arg(long, value_name = "JSON")]
        scene: Option<PathBuf>,
        /// The video, such as demo.mp4.
        #[arg(short, long, required_unless_present = "events")]
        out: Option<PathBuf>,
        /// Write a list of the clicks, keys, sounds, modes and log lines, one JSON object per line.
        #[arg(long, value_name = "FILE")]
        events: Option<PathBuf>,
        /// A script, or a directory with an init.luau, instead of the choreography's or your own.
        #[arg(long)]
        script: Option<PathBuf>,
        #[arg(long, default_value = "1920x1080")]
        size: String,
        /// How high the desktop in the video is, in logical pixels. In a lower one everything that
        /// scripts draw is larger, so that a small video stays readable.
        #[arg(long, value_name = "HEIGHT", default_value_t = 1080,
              value_parser = clap::value_parser!(u32).range(240..=4320))]
        desktop: u32,
        #[arg(long, default_value_t = 60)]
        fps: u32,
        /// What is behind it: a colour such as #102030, a picture or a video.
        #[arg(long, default_value = "#0d1117")]
        background: String,
        /// Put this film behind the hands: the one the tracker found them in.
        #[arg(long, value_name = "FILM", conflicts_with = "background")]
        camera: Option<PathBuf>,
        /// Write what the choreography tells the person to do under the picture.
        #[arg(long)]
        captions: bool,
        /// Start awake. A recording always does; a choreography wakes handOs with a gesture,
        /// which a script has to allow.
        #[arg(long)]
        awake: bool,
    },
}
