//! Sound through an external program (`pw-cat`, `pacat`, `parec`), for systems whose sound server
//! ALSA does not reach.

use std::{
    io::{self, Read, Write},
    os::fd::AsFd,
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

use rustix::event::{PollFd, PollFlags};

use crate::process::{self, Group};

pub const RATE: u32 = 48_000;
/// A program that cannot reach a sound server ends within this time.
const VERDICT: Duration = Duration::from_millis(120);
/// Frames handled at a time.
const FRAMES: usize = 128;
/// The kernel buffer in front of a player, in bytes. The usual 64 KiB would be 170 ms of sound.
const PIPE_SIZE: usize = 4096;

pub const PLAYERS: [&[&str]; 2] = [
    &[
        "pw-cat",
        "--playback",
        "--raw",
        "--format",
        "f32",
        "--rate",
        "48000",
        "--channels",
        "2",
        "--latency",
        "10ms",
        "-",
    ],
    &[
        "pacat",
        "--playback",
        "--raw",
        "--format=float32le",
        "--rate=48000",
        "--channels=2",
        "--latency-msec=15",
        "--client-name=handOs",
    ],
];

pub const RECORDERS: [&[&str]; 2] = [
    &[
        "pw-cat",
        "--record",
        "--raw",
        "--format",
        "f32",
        "--rate",
        "48000",
        "--channels",
        "1",
        "--latency",
        "20ms",
        "-",
    ],
    &[
        "parec",
        "--raw",
        "--format=float32le",
        "--rate=48000",
        "--channels=1",
        "--latency-msec=20",
        "--client-name=handOs",
    ],
];

/// A running program and the thread that feeds it or listens to it. Dropping it ends both.
pub struct Pipe {
    group: Group,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Closes the other end of the pipe, which unblocks the thread.
        self.group.stop(Duration::from_millis(100));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Plays what `fill` writes (interleaved stereo). `ended` is called when the program is gone.
pub fn play(
    command: &[&str],
    mut fill: impl FnMut(&mut [f32]) + Send + 'static,
    ended: impl FnOnce() + Send + 'static,
) -> Result<Pipe, String> {
    let mut group = start(command, |command| {
        command.stdin(Stdio::piped()).stdout(Stdio::null());
    })?;
    let stdin = group.child().stdin.take().ok_or("it has no input")?;
    // Without the smaller buffer it only sounds later.
    let _ = rustix::pipe::fcntl_setpipe_size(&stdin, PIPE_SIZE);
    process::nonblocking(&stdin).map_err(|err| err.to_string())?;
    run(group, move |stop| {
        let mut stdin: ChildStdin = stdin;
        let mut samples = [0.0_f32; 2 * FRAMES];
        let mut bytes = [0_u8; 8 * FRAMES];
        while !stop.load(Ordering::Relaxed) {
            fill(&mut samples);
            for (sample, bytes) in samples.iter().zip(bytes.as_chunks_mut::<4>().0) {
                bytes.copy_from_slice(&sample.to_le_bytes());
            }
            if !transfer(&mut stdin, PollFlags::OUT, bytes.len(), stop, |pipe, at| {
                pipe.write(&bytes[at..])
            }) {
                ended();
                return;
            }
        }
    })
}

/// Hands what the program records (mono) to `take`.
pub fn record(
    command: &[&str],
    mut take: impl FnMut(&[f32]) + Send + 'static,
    ended: impl FnOnce() + Send + 'static,
) -> Result<Pipe, String> {
    let mut group = start(command, |command| {
        command.stdin(Stdio::null()).stdout(Stdio::piped());
    })?;
    let stdout = group.child().stdout.take().ok_or("it has no output")?;
    process::nonblocking(&stdout).map_err(|err| err.to_string())?;
    run(group, move |stop| {
        let mut stdout: ChildStdout = stdout;
        let mut samples = [0.0_f32; FRAMES];
        let mut bytes = [0_u8; 4 * FRAMES];
        while !stop.load(Ordering::Relaxed) {
            if !transfer(&mut stdout, PollFlags::IN, bytes.len(), stop, |pipe, at| {
                pipe.read(&mut bytes[at..])
            }) {
                ended();
                return;
            }
            for (sample, bytes) in samples.iter_mut().zip(bytes.as_chunks::<4>().0) {
                *sample = f32::from_le_bytes(*bytes);
            }
            take(&samples);
        }
    })
}

/// Make progress a buffer at a time, checking for stop even when another process holds a pipe.
fn transfer<T: AsFd>(
    pipe: &mut T,
    event: PollFlags,
    len: usize,
    stop: &AtomicBool,
    mut step: impl FnMut(&mut T, usize) -> io::Result<usize>,
) -> bool {
    let mut at = 0;
    while at < len && !stop.load(Ordering::Relaxed) {
        match step(pipe, at) {
            Ok(0) => return false,
            Ok(n) => at += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                let mut fd = [PollFd::new(&*pipe, event)];
                if process::poll(&mut fd, Some(Duration::from_millis(50))).is_err() {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    at == len
}

fn start(command: &[&str], pipes: impl FnOnce(&mut Command)) -> Result<Group, String> {
    let (program, args) = command.split_first().ok_or("no command")?;
    let mut command = process::command(program);
    command.args(args).stderr(Stdio::null());
    pipes(&mut command);
    let group = Group::spawn(&mut command).map_err(|err| format!("{program}: {err}"))?;
    if group.exited(VERDICT) {
        return Err(format!("{program} ended at once"));
    }
    Ok(group)
}

fn run(group: Group, work: impl FnOnce(&AtomicBool) + Send + 'static) -> Result<Pipe, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let seen = stop.clone();
    let thread = std::thread::Builder::new()
        .name("audio-pipe".into())
        .spawn(move || work(&seen))
        .map_err(|err| format!("no thread: {err}"))?;
    Ok(Pipe {
        group,
        stop,
        thread: Some(thread),
    })
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Instant};

    use super::*;

    #[test]
    fn a_player_gets_the_samples_and_ends_with_its_handle() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("out");
        let script = format!("cat > {}", file.display());
        let mut next = 0.0;
        let pipe = play(
            &["sh", "-c", &script],
            move |out| {
                for sample in out {
                    *sample = next;
                    next += 1.0;
                }
            },
            || {},
        )
        .unwrap();
        while std::fs::metadata(&file).unwrap().len() < 8192 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let start = Instant::now();
        drop(pipe);
        assert!(start.elapsed() < Duration::from_secs(2));
        let bytes = std::fs::read(&file).unwrap();
        for (i, bytes) in bytes.as_chunks::<4>().0.iter().enumerate().take(2048) {
            assert_eq!(f32::from_le_bytes(*bytes), i as f32);
        }
    }

    #[test]
    fn a_recorder_delivers_samples_until_it_ends() {
        let (tx, rx) = mpsc::channel();
        let gone = tx.clone();
        // It must not seem to have ended at once, even if this test has to wait for the processor.
        let script = "sleep 1; head -c 5120 /dev/zero; sleep 0.05";
        let _pipe = record(
            &["sh", "-c", script],
            move |samples| tx.send(samples.len()).unwrap(),
            move || gone.send(0).unwrap(),
        )
        .unwrap();
        let mut total = 0;
        loop {
            match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                0 => break,
                len => total += len,
            }
        }
        assert_eq!(total, 1280);
    }

    #[test]
    fn a_program_that_is_missing_or_fails_at_once_is_an_error() {
        assert!(play(&["no-such-player"], |_| {}, || {}).is_err());
        assert!(play(&["false"], |_| {}, || {}).is_err());
        assert!(record(&["true"], |_| {}, || {}).is_err());
    }
}
