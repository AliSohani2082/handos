//! `handos bench` (Task D6): the PRD budgets M1 can measure from inside.
//!
//! Live, against the running daemon: CPU of daemon, tracker and compositor asleep and with
//! hands, daemon RSS, frame rate, and capture → draw latency. Offline (`--jitter`): replays a
//! trace headless and reports pointer jitter over still windows. Motion-to-photon cannot be
//! measured from inside; that stays a slow-motion video (Task D8).

use std::{
    fs::{self, File},
    io::{BufReader, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use handos::pipeline::{Config, Pipeline};
use handos_gesture::clutch::Mode;
use handos_platform::{
    Button, DisplayList, Input, OutputId, OutputInfo, Overlay, PlatformError, Rect, System,
};
use handos_proto::{MSG_FRAME, decode_frame, trace::TraceReader};
use serde_json::{Value, json};

use crate::client::Client;

/// The pointer settles this long after a still window opens before it counts.
const SETTLE_US: u64 = 500_000;

// ---- offline jitter --------------------------------------------------------------------------

/// One output that records where the pointer was sent.
struct Recorder {
    output: OutputInfo,
    moves: Vec<(u64, [f32; 2])>,
    now_us: u64,
}

impl Overlay for Recorder {
    fn outputs(&self) -> Vec<OutputInfo> {
        vec![self.output.clone()]
    }
    fn draw(&mut self, _: OutputId, _: &DisplayList) -> Result<(), PlatformError> {
        Ok(())
    }
    fn clear(&mut self, _: OutputId) {}
}

impl Input for Recorder {
    fn pointer_abs(&mut self, _: OutputId, x: f64, y: f64) {
        self.moves.push((self.now_us, [x as f32, y as f32]));
    }
    fn button(&mut self, _: Button, _: bool) {}
    fn axis(&mut self, _: f64, _: f64) {}
    fn axis_stop(&mut self) {}
}

impl System for Recorder {}

/// Root-mean-square distance of the points from their mean, in the points' unit.
pub fn rms_about_mean(points: &[[f32; 2]]) -> Option<f32> {
    if points.is_empty() {
        return None;
    }
    let n = points.len() as f64;
    let (sx, sy) = points.iter().fold((0.0, 0.0), |(x, y), p| {
        (x + f64::from(p[0]), y + f64::from(p[1]))
    });
    let (mx, my) = (sx / n, sy / n);
    let ss: f64 = points
        .iter()
        .map(|p| (f64::from(p[0]) - mx).powi(2) + (f64::from(p[1]) - my).powi(2))
        .sum();
    Some((ss / n).sqrt() as f32)
}

/// RMS over several windows, each about its own mean (the hand may rest at a different place
/// in each), pooled by sample count.
pub fn pooled_rms(windows: &[Vec<[f32; 2]>]) -> Option<f32> {
    let (ss, n) = windows
        .iter()
        .filter_map(|w| rms_about_mean(w).map(|r| (f64::from(r).powi(2) * w.len() as f64, w.len())))
        .fold((0.0, 0usize), |(ss, n), (s, k)| (ss + s, n + k));
    (n > 0).then(|| (ss / n as f64).sqrt() as f32)
}

fn parse_size(text: &str) -> Result<(i32, i32)> {
    let (w, h) = text
        .split_once('x')
        .context("--output must be WIDTHxHEIGHT, e.g. 1920x1080")?;
    let (w, h): (i32, i32) = (w.parse()?, h.parse()?);
    if w <= 0 || h <= 0 {
        bail!("--output must be positive");
    }
    Ok((w, h))
}

fn windows(path: Option<&Path>) -> Result<Option<Vec<(u64, u64)>>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let value: Value = serde_json::from_reader(
        File::open(path).with_context(|| format!("open {}", path.display()))?,
    )
    .with_context(|| format!("parse {}", path.display()))?;
    let holds = value["hold"]
        .as_array()
        .with_context(|| format!("{} has no \"hold\" windows", path.display()))?;
    holds
        .iter()
        .map(|w| {
            Ok((
                w["start_us"].as_u64().context("hold window start_us")?,
                w["end_us"].as_u64().context("hold window end_us")?,
            ))
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

pub fn jitter(
    trace: &Path,
    windows_path: Option<&Path>,
    output: &str,
    config: Config,
) -> Result<()> {
    let (width, height) = parse_size(output)?;
    let windows = windows(windows_path)?;
    let file = File::open(trace).with_context(|| format!("open {}", trace.display()))?;
    let mut reader = TraceReader::new(BufReader::new(file))?;
    let mut desktop = Recorder {
        output: OutputInfo {
            id: OutputId(1),
            name: "bench".into(),
            logical_rect: Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            scale: 1.0,
            physical_mm: [0, 0],
        },
        moves: Vec::new(),
        now_us: 0,
    };
    let mut pipeline = Pipeline::new(config);
    let mut packet = Vec::new();
    let mut frames = 0u64;
    let mut first = None;
    while reader.read_packet(&mut packet)? {
        if packet.first() != Some(&MSG_FRAME) {
            continue;
        }
        let frame = decode_frame(&packet)?;
        let t = frame.t_capture_us;
        let t0 = *first.get_or_insert(t);
        if frames == 0 {
            pipeline.set_mode(Mode::Default, t);
        }
        desktop.now_us = t - t0;
        pipeline.on_frame(&frame, t, &mut desktop, &|| None);
        // Keep measuring through a fist or a 30 s gap: jitter is about stillness, not the clutch.
        if pipeline.mode() == Mode::Sleep {
            pipeline.set_mode(Mode::Default, t);
        }
        frames += 1;
    }
    let spans = windows.clone().unwrap_or_else(|| vec![(0, u64::MAX)]);
    let samples: Vec<Vec<[f32; 2]>> = spans
        .iter()
        .map(|&(start, end)| {
            desktop
                .moves
                .iter()
                .filter(|(t, _)| *t >= start.saturating_add(SETTLE_US) && *t <= end)
                .map(|&(_, p)| p)
                .collect()
        })
        .collect();
    let counted: usize = samples.iter().map(Vec::len).sum();
    let rms = pooled_rms(&samples);
    let result = json!({
        "kind": "jitter",
        "trace": trace,
        "windows": windows_path,
        "output": [width, height],
        "frames": frames,
        "pointer_moves": desktop.moves.len(),
        "samples": counted,
        "jitter_px_rms": rms,
        "budget_px_rms": 3.0,
    });
    let file = write_result(&result)?;
    println!("| Metric | Value | Budget |\n|---|---|---|");
    match rms {
        Some(rms) => println!("| Pointer jitter (still windows) | {rms:.2} px RMS | ≤ 3 px RMS |"),
        None => println!("| Pointer jitter | no pointer samples in the windows | ≤ 3 px RMS |"),
    }
    println!(
        "| Samples | {counted} of {} moves, {frames} frames | |",
        desktop.moves.len()
    );
    eprintln!("wrote {}", file.display());
    Ok(())
}

// ---- live ------------------------------------------------------------------------------------

/// User + system CPU ticks of every process in the group `pgid` (the tracker and whatever its
/// wrapper started), or of the single process `pid`.
fn cpu_ticks(pid: u32, whole_group: bool) -> u64 {
    let read = |pid: &str| -> Option<(u64, u64)> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        // After the command: state(0) ppid(1) pgrp(2) … utime(11) stime(12).
        let pgrp = rest.get(2)?.parse().ok()?;
        let ticks = rest.get(11)?.parse::<u64>().ok()? + rest.get(12)?.parse::<u64>().ok()?;
        Some((pgrp, ticks))
    };
    if !whole_group {
        return read(&pid.to_string()).map_or(0, |(_, t)| t);
    }
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|name| name.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|name| read(&name))
        .filter(|&(pgrp, _)| pgrp == u64::from(pid))
        .map(|(_, t)| t)
        .sum()
}

fn find_process(comm: &str) -> Option<u32> {
    fs::read_dir("/proc")
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .find(|pid| fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == comm))
}

fn rss_mib(pid: u32, key: &str) -> Option<f64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status.lines().find(|l| l.starts_with(key))?;
    let kib: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib / 1024.0)
}

fn clock_ticks() -> f64 {
    #[allow(unsafe_code, reason = "sysconf FFI call")]
    // SAFETY: sysconf takes a constant and has no memory preconditions.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if ticks > 0 { ticks as f64 } else { 100.0 }
}

struct Procs {
    daemon: u32,
    tracker: Option<u32>,
    compositor: Option<u32>,
}

/// CPU % of one core for daemon, tracker group and compositor over `seconds`.
fn measure(procs: &Procs, seconds: u64) -> [Option<f64>; 3] {
    let sample = || {
        [
            Some(cpu_ticks(procs.daemon, false)),
            procs.tracker.map(|p| cpu_ticks(p, true)),
            procs.compositor.map(|p| cpu_ticks(p, false)),
        ]
    };
    let before = sample();
    std::thread::sleep(Duration::from_secs(seconds));
    let after = sample();
    let hz = clock_ticks();
    std::array::from_fn(|i| match (before[i], after[i]) {
        (Some(b), Some(a)) => Some(a.saturating_sub(b) as f64 / hz / seconds as f64 * 100.0),
        _ => None,
    })
}

fn countdown(message: &str) {
    eprintln!("{message}");
    for n in (1..=3).rev() {
        eprint!("  {n}… ");
        std::thread::sleep(Duration::from_secs(1));
    }
    eprintln!("measuring");
}

pub fn live(seconds: u64) -> Result<()> {
    if seconds == 0 {
        bail!("--seconds must be positive");
    }
    let mut client = Client::connect()?;
    let status = client.call("status", Value::Null)?;
    let daemon = status["pid"].as_u64().context("status has no pid")? as u32;
    let procs = Procs {
        daemon,
        tracker: status["tracker"]["pid"].as_u64().map(|p| p as u32),
        compositor: find_process("Hyprland"),
    };
    if procs.tracker.is_none() {
        eprintln!(
            "warning: no tracker running ({}); its CPU is not measured",
            status["tracker"]["state"]
        );
    }

    client.call("clutch.sleep", Value::Null)?;
    countdown(&format!(
        "1/2 Asleep: put your hands down, out of view, for {seconds} s."
    ));
    let asleep = measure(&procs, seconds);

    client.call("clutch.wake", Value::Null)?;
    countdown(&format!(
        "2/2 Awake: raise both hands and move them slowly for {seconds} s (no pinching)."
    ));
    client.call("bench.run", json!({ "phase": "start" }))?;
    let hands = measure(&procs, seconds);
    let stats = client.call("bench.run", json!({ "phase": "stop" }))?;
    client.call("clutch.sleep", Value::Null)?;

    let rss = rss_mib(daemon, "VmRSS:");
    let peak = rss_mib(daemon, "VmHWM:");
    let overhead = match (hands[2], asleep[2]) {
        (Some(h), Some(a)) => Some(h - a),
        _ => None,
    };
    let result = json!({
        "kind": "live",
        "seconds_per_phase": seconds,
        "cpu_percent_core": {
            "asleep": { "daemon": asleep[0], "tracker": asleep[1], "compositor": asleep[2] },
            "hands": { "daemon": hands[0], "tracker": hands[1], "compositor": hands[2] },
            "compositor_overhead": overhead,
        },
        "daemon_rss_mib": rss,
        "daemon_peak_rss_mib": peak,
        "frames": stats["frames"],
        "fps": stats["fps"],
        "capture_to_draw_ms": stats["latency_ms"],
        "vulkan_driver": status["vulkan_driver"],
    });
    let file = write_result(&result)?;
    let pct = |v: Option<f64>| v.map_or("–".into(), |v| format!("{v:.1} %"));
    let ms = |v: &Value| v.as_f64().map_or("–".into(), |v| format!("{v:.1} ms"));
    let mib = |v: Option<f64>| v.map_or("–".into(), |v| format!("{v:.1} MiB"));
    println!("| Metric | Asleep | Hands | Budget |\n|---|---|---|---|");
    println!(
        "| Daemon CPU (one core) | {} | {} | |",
        pct(asleep[0]),
        pct(hands[0])
    );
    println!(
        "| Tracker CPU | {} | {} | exempt until M5 |",
        pct(asleep[1]),
        pct(hands[1])
    );
    println!(
        "| Daemon + tracker asleep | {} | | ≤ 3 % |",
        pct(asleep[0].zip(asleep[1]).map(|(a, b)| a + b))
    );
    println!(
        "| Compositor CPU | {} | {} | |",
        pct(asleep[2]),
        pct(hands[2])
    );
    println!("| Compositor overhead | | {} | ≤ 6 % |", pct(overhead));
    println!(
        "| Daemon RSS (peak) | | {} ({}) | ≤ 40 MB |",
        mib(rss),
        mib(peak)
    );
    println!(
        "| Frame rate | | {:.1} fps | |",
        stats["fps"].as_f64().unwrap_or(0.0)
    );
    println!(
        "| Capture → draw p50 / p95 | | {} / {} | (part of 90 / 130 ms motion-to-photon) |",
        ms(&stats["latency_ms"]["p50"]),
        ms(&stats["latency_ms"]["p95"])
    );
    eprintln!("wrote {}", file.display());
    Ok(())
}

// ---- output ----------------------------------------------------------------------------------

/// `bench/<UTC time>-<git sha>.json` in the current directory.
fn write_result(value: &Value) -> Result<PathBuf> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let sha = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|| "nogit".into());
    let dir = Path::new("bench");
    fs::create_dir_all(dir).context("create bench/")?;
    let path = dir.join(format!("{}-{sha}.json", utc_stamp(secs)));
    let mut file = File::create(&path).with_context(|| format!("create {}", path.display()))?;
    writeln!(file, "{}", serde_json::to_string_pretty(value)?)?;
    Ok(path)
}

/// `YYYYMMDDTHHMMSSZ` from Unix seconds (civil-from-days, proleptic Gregorian).
pub fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_is_the_spread_about_the_mean() {
        assert_eq!(rms_about_mean(&[]), None);
        assert_eq!(rms_about_mean(&[[5.0, 5.0]; 4]), Some(0.0));
        // ±3 px in x around 10: RMS 3.
        let r = rms_about_mean(&[[7.0, 0.0], [13.0, 0.0]]).unwrap();
        assert!((r - 3.0).abs() < 1e-6);
        // A 3-4-5 offset pair: each point 2.5 px from the mean.
        let r = rms_about_mean(&[[0.0, 0.0], [3.0, 4.0]]).unwrap();
        assert!((r - 2.5).abs() < 1e-6);
    }

    #[test]
    fn windows_are_pooled_about_their_own_means() {
        // Two still holds at different places: no jitter, despite the distance between them.
        let w = vec![vec![[0.0, 0.0]; 3], vec![[500.0, 500.0]; 3]];
        assert_eq!(pooled_rms(&w), Some(0.0));
        let w = vec![vec![[7.0, 0.0], [13.0, 0.0]], vec![]];
        assert!((pooled_rms(&w).unwrap() - 3.0).abs() < 1e-6);
        assert_eq!(pooled_rms(&[]), None);
    }

    #[test]
    fn utc_stamps() {
        assert_eq!(utc_stamp(0), "19700101T000000Z");
        assert_eq!(utc_stamp(1_763_640_000), "20251120T120000Z");
        assert_eq!(utc_stamp(951_782_400), "20000229T000000Z");
    }

    #[test]
    fn output_sizes_parse() {
        assert_eq!(parse_size("1920x1080").unwrap(), (1920, 1080));
        assert!(parse_size("1920").is_err());
        assert!(parse_size("0x5").is_err());
    }
}
