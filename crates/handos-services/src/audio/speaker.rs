//! Plays sounds as they come: owns the output device and decides when it is open.

use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

use handos_model::{ApiError, Owner, service::Sound};

use super::{
    device::{self, Fill, Health, Open},
    samples::{self, Writer},
    synth::Synth,
};
use crate::sync::{Threads, lock, wait_timeout};

/// Two of these are buffered: 10 ms at 48 kHz.
const PERIOD: u32 = 240;
const LONGEST_PERIOD: u32 = 2048;
/// More gaps than this since the device was opened: the machine needs longer buffers.
const MANY_GAPS: u32 = 4;
/// Silence after which the device rests.
const REST: Duration = Duration::from_secs(15);
const RETRY: Duration = Duration::from_secs(10);
/// How long the first note waits to learn whether there is a device at all.
const VERDICT: Duration = Duration::from_millis(20);
const FILL_INTERVAL: Duration = Duration::from_millis(2);
const BLOCK: usize = 2 * 128;
/// Orders on their way to the audio thread.
const QUEUE: usize = 256;

enum Order {
    Play(Sound, Owner),
    Silence(Owner),
}

/// Opens an output for `(period, health, source)`; replaced in tests.
type Opener =
    dyn Fn(u32, &Arc<Health>, &mut dyn FnMut(u32) -> Fill) -> Result<Open, String> + Send + Sync;

pub struct Speaker {
    state: Mutex<Option<SyncSender<Order>>>,
    verdict: Arc<(Mutex<Verdict>, Condvar)>,
    opener: Arc<Opener>,
    rest: Duration,
    threads: Threads,
    stop: Arc<AtomicBool>,
}

enum Verdict {
    /// Not tried yet, or being tried.
    Open,
    Unknown,
    Failed {
        at: Instant,
        problem: String,
    },
}

impl Speaker {
    pub fn new(threads: Threads) -> Self {
        Self::with_opener(threads, Arc::new(device::open_output), REST)
    }

    fn with_opener(threads: Threads, opener: Arc<Opener>, rest: Duration) -> Self {
        Self {
            state: Mutex::new(None),
            verdict: Arc::new((Mutex::new(Verdict::Unknown), Condvar::new())),
            opener,
            rest,
            threads,
            stop: Arc::default(),
        }
    }

    pub fn play(&self, sound: Sound, owner: Owner) -> Result<(), ApiError> {
        let mut sender = lock(&self.state);
        let (verdict, changed) = &*self.verdict;
        {
            let mut verdict = lock(verdict);
            if let Verdict::Failed { at, problem } = &*verdict {
                if at.elapsed() < RETRY {
                    return Err(no_device(problem));
                }
                *verdict = Verdict::Unknown;
            }
        }
        let orders = match &*sender {
            Some(orders) => orders,
            None => {
                let (tx, rx) = mpsc::sync_channel(QUEUE);
                let thread = Playing {
                    orders: rx,
                    verdict: self.verdict.clone(),
                    opener: self.opener.clone(),
                    rest: self.rest,
                    period: PERIOD,
                    output: None,
                    synth: None,
                    stop: self.stop.clone(),
                };
                self.threads
                    .spawn("audio-out", move || thread.run())
                    .map_err(|err| ApiError::unsupported(format!("no thread for sound: {err}")))?;
                sender.insert(tx)
            }
        };
        match orders.try_send(Order::Play(sound, owner)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => tracing::debug!("too many sounds at once"),
            Err(TrySendError::Disconnected(_)) => {
                *sender = None;
                return Err(ApiError::unsupported("the audio thread ended; see the log"));
            }
        }
        drop(sender);

        let deadline = Instant::now() + VERDICT;
        let mut verdict = lock(verdict);
        loop {
            match &*verdict {
                Verdict::Open => return Ok(()),
                Verdict::Failed { problem, .. } => return Err(no_device(problem)),
                Verdict::Unknown => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        // The note is queued and sounds as soon as the device is open.
                        return Ok(());
                    }
                    verdict = wait_timeout(changed, verdict, left);
                }
            }
        }
    }

    /// See [`Services::silence`](handos_model::service::Services::silence).
    pub fn silence(&self, owner: Owner) {
        if let Some(orders) = &*lock(&self.state)
            && orders.try_send(Order::Silence(owner)).is_err()
        {
            tracing::debug!("the audio thread is too busy to stop a sound");
        }
    }

    /// Lets the audio thread close the device and end.
    pub fn close(&self) {
        self.stop.store(true, Ordering::Release);
        *lock(&self.state) = None;
    }
}

fn no_device(problem: &str) -> ApiError {
    ApiError::unsupported(format!(
        "there is no usable sound output ({problem}). Check that PipeWire or PulseAudio is running \
         and that its ALSA plugin, `pw-cat` or `pacat` is installed"
    ))
}

struct Playing {
    orders: Receiver<Order>,
    verdict: Arc<(Mutex<Verdict>, Condvar)>,
    opener: Arc<Opener>,
    rest: Duration,
    period: u32,
    output: Option<Output>,
    synth: Option<(u32, Synth)>,
    stop: Arc<AtomicBool>,
}

struct Output {
    device: Open,
    paused: bool,
    health: Arc<Health>,
    samples: Writer,
    target: usize,
    quiet_since: Option<Instant>,
}

impl Playing {
    fn run(mut self) {
        while !self.stop.load(Ordering::Acquire) {
            let awake = self.output.as_ref().is_some_and(|output| !output.paused);
            let next = if awake {
                self.orders.recv_timeout(FILL_INTERVAL)
            } else {
                self.orders
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected)
            };
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            match next {
                Ok(order) => {
                    self.follow(order);
                    for _ in 1..QUEUE {
                        let Ok(order) = self.orders.try_recv() else {
                            break;
                        };
                        if self.stop.load(Ordering::Acquire) {
                            return;
                        }
                        self.follow(order);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.fill();
        }
    }

    fn follow(&mut self, order: Order) {
        match order {
            Order::Play(sound, owner) => self.start(sound, owner),
            Order::Silence(owner) => {
                if let Some((_, synth)) = &mut self.synth {
                    synth.silence(owner);
                }
            }
        }
    }

    fn start(&mut self, sound: Sound, owner: Owner) {
        if let Some(output) = &mut self.output {
            output.quiet_since = None;
            if output.paused {
                output.paused = false;
                if !output.device.resume() {
                    self.output = None;
                }
            }
        }
        if (self.output.is_some() || self.open())
            && let Some((_, synth)) = &mut self.synth
        {
            synth.play(sound, owner);
        }
    }

    fn fill(&mut self) {
        let (Some(output), Some((_, synth))) = (&mut self.output, &mut self.synth) else {
            return;
        };
        if output.health.broken.load(Ordering::Relaxed) {
            let playing = !synth.silent();
            self.output = None;
            if playing {
                self.open();
            }
            return;
        }
        if output.health.gaps.load(Ordering::Relaxed) > MANY_GAPS && self.period < LONGEST_PERIOD {
            self.period *= 2;
            self.output = None;
            self.open();
            return;
        }
        if synth.silent() {
            let quiet_since = output.quiet_since.get_or_insert_with(Instant::now);
            if quiet_since.elapsed() >= self.rest {
                output.paused = output.device.pause();
                if !output.paused {
                    self.output = None;
                }
                return;
            }
        } else {
            output.quiet_since = None;
        }
        let mut block = [0.0; BLOCK];
        // Bound each pass even when an external sink consumes PCM faster than real time.
        for _ in 0..output.target.div_ceil(BLOCK) {
            if output.samples.buffered() >= output.target {
                break;
            }
            synth.render(&mut block);
            output.samples.push(&block);
        }
    }

    /// The output callback sees only preallocated PCM, never a synth or an owned clip.
    fn open(&mut self) -> bool {
        if matches!(*lock(&self.verdict.0), Verdict::Failed { at, .. } if at.elapsed() < RETRY) {
            return false;
        }
        let health = Arc::new(Health::default());
        let mut prepared = None;
        let mut source = |rate: u32| -> Fill {
            let capacity = (rate.clamp(8000, 384_000) as usize / 2).next_power_of_two();
            let (write, mut read) = samples::queue(capacity);
            prepared = Some((rate, write, capacity));
            Box::new(move |out| {
                let read = read.pop(out);
                out[read..].fill(0.0);
            })
        };
        let opened = (self.opener)(self.period, &health, &mut source);
        let verdict = match (opened, prepared) {
            (Ok(device), Some((rate, samples, capacity))) => {
                let rate_hz = rate.clamp(8000, 384_000) as usize;
                let batch = device.buffer_frames().unwrap_or_default();
                let target = batch
                    .saturating_add(rate_hz / 250)
                    .max(rate_hz / 100)
                    .saturating_mul(2)
                    .min(capacity - BLOCK);
                if self.synth.as_ref().is_none_or(|(same, _)| *same != rate) {
                    self.synth = Some((rate, Synth::new(rate)));
                }
                self.output = Some(Output {
                    device,
                    paused: false,
                    health,
                    samples,
                    target,
                    quiet_since: None,
                });
                Verdict::Open
            }
            (Ok(_), None) => failed("the device asked for no sound".into()),
            (Err(problem), _) => failed(problem),
        };
        let open = matches!(verdict, Verdict::Open);
        *lock(&self.verdict.0) = verdict;
        self.verdict.1.notify_all();
        open
    }
}

fn failed(problem: String) -> Verdict {
    tracing::warn!("no sound output: {problem}");
    Verdict::Failed {
        at: Instant::now(),
        problem,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use handos_model::{
        Code,
        service::{Note, Voice},
    };

    use super::*;
    use crate::audio::pipe;

    fn note(decay: f32) -> Sound {
        Sound::Note(Note {
            voice: Voice::Sine,
            pitch: 440.0,
            gain: 1.0,
            pan: 0.0,
            decay,
            bright: 0.5,
        })
    }

    /// What a `slow` device takes to open.
    const SLOW: Duration = Duration::from_secs(2);

    /// Plays into `sh -c script`, whose input is raw samples.
    fn speaker(script: &str, rest: Duration, slow: bool) -> (Speaker, Arc<AtomicUsize>, Threads) {
        let script = script.to_owned();
        let threads = Threads::default();
        let opened = Arc::new(AtomicUsize::new(0));
        let count = opened.clone();
        let opener: Arc<Opener> = Arc::new(move |_, health, source| {
            count.fetch_add(1, Ordering::SeqCst);
            if slow {
                std::thread::sleep(SLOW);
            }
            let gone = health.clone();
            pipe::play(&["sh", "-c", &script], source(pipe::RATE), move || {
                gone.broken.store(true, Ordering::Relaxed);
            })
            .map(|pipe| Open::Pipe { _pipe: pipe })
        });
        let speaker = Speaker::with_opener(threads.clone(), opener, rest);
        (speaker, opened, threads)
    }

    fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..1000 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never {what}");
    }

    #[test]
    fn notes_wait_for_the_device_and_then_sound() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("out");
        let script = format!("cat > {}", file.display());
        let (speaker, opened, threads) = speaker(&script, Duration::from_secs(3600), true);
        let start = Instant::now();
        speaker.play(note(0.2), Owner::Host).unwrap();
        assert!(start.elapsed() < SLOW, "it waited for the device");
        speaker.play(note(0.2), Owner::Host).unwrap();
        until("sounding", || {
            std::fs::read(&file).is_ok_and(|bytes| {
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|b| f32::from_le_bytes(*b) > 0.3)
            })
        });
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        speaker.close();
        assert!(threads.wait(Duration::from_secs(5)));
    }

    #[test]
    fn without_a_device_the_first_note_says_so_and_the_next_ones_do_not_try_again() {
        let threads = Threads::default();
        let tries = Arc::new(AtomicUsize::new(0));
        let count = tries.clone();
        let opener: Arc<Opener> = Arc::new(move |_, _, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Err("nothing there".into())
        });
        let speaker = Speaker::with_opener(threads.clone(), opener, REST);
        for _ in 0..3 {
            let err = speaker.play(note(0.2), Owner::Host).unwrap_err();
            assert_eq!(err.code, Code::Unsupported);
            assert!(err.message.contains("nothing there"), "{err}");
        }
        assert_eq!(tries.load(Ordering::SeqCst), 1);
        speaker.close();
        assert!(threads.wait(Duration::from_secs(5)));
    }

    #[test]
    fn a_silent_device_is_closed_and_opened_again_by_the_next_note() {
        let (speaker, opened, threads) =
            speaker("cat > /dev/null", Duration::from_millis(200), false);
        speaker.play(note(0.05), Owner::Host).unwrap();
        until("open", || opened.load(Ordering::SeqCst) == 1);
        // `cat` takes samples faster than they would sound, so the rest comes soon. On a slow
        // machine it takes a longer break.
        for seconds in 1..8 {
            std::thread::sleep(Duration::from_secs(seconds));
            speaker.play(note(0.05), Owner::Host).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            if opened.load(Ordering::SeqCst) == 2 {
                break;
            }
        }
        assert_eq!(opened.load(Ordering::SeqCst), 2);
        speaker.close();
        assert!(threads.wait(Duration::from_secs(5)));
    }

    #[test]
    fn a_device_that_breaks_off_is_opened_again_while_something_sounds() {
        // Stays long enough to count as working, then ends.
        let script = "head -c 60000000 > /dev/null & sleep 0.4; kill $!".to_owned();
        let (speaker, opened, threads) = speaker(&script, Duration::from_secs(3600), false);
        speaker.play(note(20.0), Owner::Host).unwrap();
        until("open again", || opened.load(Ordering::SeqCst) >= 2);
        speaker.close();
        assert!(threads.wait(Duration::from_secs(5)));
    }
}
