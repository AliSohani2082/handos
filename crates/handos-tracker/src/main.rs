use std::{
    env,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use handos_proto::{FLAG_WORLD, HandFrame, encode_frame, trace::TraceWriter};
use handos_tracker::{
    Tracker, camera,
    film::Film,
    picture::Rgb,
    serve::{Daemon, Eyes, serve},
};

/// Finds hands in the pictures of a webcam for handOs, which starts this program.
#[derive(Parser)]
#[command(version)]
struct Options {
    /// Where the daemon waits for hands [default: $XDG_RUNTIME_DIR/handos/tracker.sock]
    #[arg(long)]
    socket: Option<PathBuf>,
    /// A video device, or a film to use in its place
    #[arg(long, default_value = "/dev/video0")]
    camera: PathBuf,
    #[arg(long, default_value_t = 640, value_parser = clap::value_parser!(u32).range(1..))]
    width: u32,
    #[arg(long, default_value_t = 480, value_parser = clap::value_parser!(u32).range(1..))]
    height: u32,
    /// Pictures per second, and the most that the daemon can ask for
    #[arg(long, default_value_t = 30.0)]
    fps: f32,
    /// Only say how fast and how bright the camera is
    #[arg(long)]
    probe: bool,
    /// Find the hands in every picture of this film instead
    #[arg(long, requires = "trace")]
    film: Option<PathBuf>,
    /// Where --film writes them, as an .htrace
    #[arg(long, requires = "film")]
    trace: Option<PathBuf>,
}

#[test]
fn dimensions_match_the_daemon_settings() {
    let parse = |size| Options::try_parse_from(["tracker", "--width", size, "--height", "48"]);
    assert!(parse("48").is_ok());
    assert!(parse("5120").is_ok());
    assert!(parse("0").is_err());
}

fn main() -> ExitCode {
    match run(&Options::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("handos-tracker: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: &Options) -> Result<()> {
    ensure!(
        options.fps > 0.0 && options.fps <= 60.0,
        "--fps has to be within (0, 60]"
    );
    if let (Some(film), Some(trace)) = (&options.film, &options.trace) {
        return track(
            Film::open(film, options.width, options.height)?,
            options,
            trace,
        );
    }
    let open = || camera::open(&options.camera, options.width, options.height, options.fps);
    if options.probe {
        let (fps, brightness) = camera::probe(&mut *open()?)?;
        writeln!(
            std::io::stdout(),
            "{}",
            serde_json::json!({ "fps": fps, "brightness": brightness })
        )?;
        return Ok(());
    }
    let socket = match &options.socket {
        Some(path) => path.clone(),
        None => Path::new(
            &env::var_os("XDG_RUNTIME_DIR").context("set XDG_RUNTIME_DIR or pass --socket")?,
        )
        .join("handos/tracker.sock"),
    };
    let daemon = Daemon::connect(&socket)?;
    serve(&daemon, open, &mut Tracker::new()?, options.fps)
}

/// Writes the trace that `handos daemon --replay` plays. Unlike a camera, a film waits: no picture is
/// skipped, however long it takes to find the hands.
fn track(mut film: Film, options: &Options, out: &Path) -> Result<()> {
    let mut tracker = Tracker::new()?;
    let mut picture = Rgb::new(options.width as usize, options.height as usize);
    let part = tempfile::NamedTempFile::new_in(out.parent().unwrap_or(Path::new(".")))?;
    let mut trace = TraceWriter::new(BufWriter::new(part.as_file()), 0)?;
    let began = Instant::now();
    let (mut pictures, mut with_hands, mut last_us) = (0, 0, 0);
    let mut packet = Vec::new();
    while let Some(taken_us) = film.read(&mut picture)? {
        let hands = tracker.find(&picture, taken_us);
        with_hands += u32::from(!hands.is_empty());
        let frame = HandFrame {
            flags: FLAG_WORLD,
            seq: pictures,
            t_capture_us: taken_us,
            t_emit_us: taken_us,
            hands,
        };
        encode_frame(&frame, &mut packet)?;
        trace.write_packet(&packet)?;
        pictures += 1;
        last_us = taken_us;
    }
    trace.flush()?;
    drop(trace);
    part.persist(out)
        .with_context(|| format!("cannot write {}", out.display()))?;
    let told = serde_json::json!({
        "pictures": pictures,
        "with_hands": with_hands,
        "seconds": last_us as f64 / 1e6,
        "took": began.elapsed().as_secs_f32(),
    });
    writeln!(std::io::stdout(), "{told}")?;
    Ok(())
}
