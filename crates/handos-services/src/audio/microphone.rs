//! Recordings. The device is open only while one of them runs.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use handos_model::{
    ApiError, Code, Id,
    event::Reply,
    service::{AudioClip, Done, Meter, RecordOptions},
};

use super::{
    device::{self, Health, Open, Take},
    resample::Resampler,
    samples,
};
use crate::sync::{Completion, Threads, lock, wait_timeout};

const RATES: std::ops::RangeInclusive<u32> = 4000..=192_000;
/// How long `record` waits to learn whether there is a microphone at all.
const VERDICT: Duration = Duration::from_millis(20);
/// How much longer than its sound a recording may take, because devices begin late.
const LATE: Duration = Duration::from_secs(1);
/// How long `stop` waits for a device that is still opening.
const HAND_OVER: Duration = Duration::from_millis(200);
/// How long it waits for what was heard. That is there in a moment, but on a busy computer the
/// recording's thread may not get to run. A script waits here, and after 2 s the daemon takes
/// scripts for hanging.
const BUSY: Duration = Duration::from_millis(1300);
/// Recordings that ended by themselves and that nobody has asked for yet.
const KEPT: usize = 4;
const BLOCK: usize = 256;
const QUEUE: usize = 65_536;
const CHECK: Duration = Duration::from_millis(2);

type Opener =
    dyn Fn(&Arc<Health>, &mut dyn FnMut(u32) -> Take) -> Result<Open, String> + Send + Sync;

pub struct Microphone {
    recordings: Mutex<VecDeque<(Id, Arc<Recording>)>>,
    opener: Arc<Opener>,
    threads: Threads,
}

struct Recording {
    completion: Completion,
    phase: Mutex<Phase>,
    changed: Condvar,
    /// The device should close now.
    stop: AtomicBool,
    taken: AtomicBool,
    options: RecordOptions,
}

enum Phase {
    Opening {
        returned: bool,
    },
    Running,
    /// Closed, with what was heard.
    Ended(Arc<AudioClip>),
    Failed(ApiError),
}

impl Microphone {
    pub fn new(threads: Threads) -> Self {
        Self::with_opener(threads, Arc::new(device::open_input))
    }

    fn with_opener(threads: Threads, opener: Arc<Opener>) -> Self {
        Self {
            recordings: Mutex::default(),
            opener,
            threads,
        }
    }

    pub fn record(&self, id: Id, options: RecordOptions, done: Done) -> Result<Meter, ApiError> {
        if !RATES.contains(&options.sample_rate) {
            return Err(ApiError::invalid(format!(
                "`sample_rate` must be between {} and {}",
                RATES.start(),
                RATES.end()
            )));
        }
        if options.max.is_zero() {
            return Err(ApiError::invalid("`max` must be more than 0 seconds"));
        }
        let meter = Meter::default();
        let recording = Arc::new(Recording {
            completion: Completion::new(done),
            phase: Mutex::new(Phase::Opening { returned: false }),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
            taken: AtomicBool::new(false),
            options,
        });
        {
            let mut recordings = lock(&self.recordings);
            if recordings.iter().any(|(other, _)| *other == id) {
                return Err(ApiError::invalid("a recording with this id already exists"));
            }
            recordings.push_back((id, recording.clone()));
            let ended = |recording: &Recording| recording.completion.over();
            while recordings.iter().filter(|(_, r)| ended(r)).count() > KEPT {
                if let Some(oldest) = recordings.iter().position(|(_, r)| ended(r)) {
                    recordings.remove(oldest);
                }
            }
        }
        let opened = recording.clone();
        let levels = meter.clone();
        let opener = self.opener.clone();
        if let Err(err) = self
            .threads
            .spawn("audio-in", move || opened.run(&*opener, &levels))
        {
            self.remove(id, &recording);
            recording.completion.cancel();
            return Err(ApiError::unsupported(format!("no thread to record: {err}")));
        }

        let deadline = Instant::now() + VERDICT;
        let mut phase = lock(&recording.phase);
        loop {
            match &mut *phase {
                Phase::Opening { returned } => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        *returned = true;
                        return Ok(meter);
                    }
                    phase = wait_timeout(&recording.changed, phase, left);
                }
                Phase::Failed(err) => {
                    let err = err.clone();
                    drop(phase);
                    self.remove(id, &recording);
                    return Err(err);
                }
                Phase::Running | Phase::Ended(_) => return Ok(meter),
            }
        }
    }

    fn get(&self, id: Id) -> Option<Arc<Recording>> {
        lock(&self.recordings)
            .iter()
            .find(|(other, _)| *other == id)
            .map(|(_, recording)| recording.clone())
    }

    fn remove(&self, id: Id, recording: &Arc<Recording>) {
        lock(&self.recordings)
            .retain(|(other, entry)| *other != id || !Arc::ptr_eq(entry, recording));
    }

    pub fn stop(&self, id: Id) -> Result<Arc<AudioClip>, ApiError> {
        let recording = self
            .get(id)
            .filter(|r| !r.taken.swap(true, Ordering::AcqRel))
            .ok_or_else(|| ApiError::invalid("this recording was already stopped"))?;
        recording.stop();
        recording.handed_over()
    }

    pub fn cancel(&self, id: Id) {
        if let Some(recording) = self.get(id) {
            recording.completion.cancel();
            recording.stop();
            self.remove(id, &recording);
        }
    }

    pub fn close(&self) {
        let recordings = std::mem::take(&mut *lock(&self.recordings));
        for (_, recording) in recordings {
            recording.completion.suppress();
            recording.stop();
        }
    }
}

impl Recording {
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// What was heard, soon after `stop`.
    fn handed_over(&self) -> Result<Arc<AudioClip>, ApiError> {
        let stopped = Instant::now();
        let mut phase = lock(&self.phase);
        loop {
            let limit = match &*phase {
                Phase::Ended(clip) => return Ok(clip.clone()),
                Phase::Failed(err) => return Err(err.clone()),
                Phase::Opening { .. } => HAND_OVER,
                Phase::Running => BUSY,
            };
            let left = limit.saturating_sub(stopped.elapsed());
            if !left.is_zero() {
                phase = wait_timeout(&self.changed, phase, left);
            } else if matches!(*phase, Phase::Running) {
                return Err(ApiError::new(
                    Code::Timeout,
                    "the recording did not end in time",
                ));
            } else {
                // So far there is nothing to hear.
                return Ok(Arc::new(AudioClip {
                    sample_rate: self.options.sample_rate,
                    samples: Vec::new(),
                }));
            }
        }
    }

    fn enter(&self, phase: Phase) {
        *lock(&self.phase) = phase;
        self.changed.notify_all();
    }

    fn run(&self, opener: &Opener, meter: &Meter) {
        let health = Arc::new(Health::default());
        let mut rate = self.options.sample_rate;
        let mut incoming = None;
        let opened = opener(&health, &mut |native| {
            rate = native;
            let (mut output, input) = samples::queue(QUEUE);
            incoming = Some(input);
            Box::new(move |new| output.push(new))
        });
        let (device, mut incoming) = match (opened, incoming) {
            (Ok(device), Some(incoming)) => (device, incoming),
            (opened, _) => {
                let problem = opened
                    .err()
                    .unwrap_or_else(|| "the device sent no sound".into());
                let err = ApiError::unsupported(format!(
                    "there is no usable microphone ({problem}). Check that one is connected and \
                     that PipeWire or PulseAudio is running"
                ));
                let returned = {
                    let mut phase = lock(&self.phase);
                    let returned = matches!(*phase, Phase::Opening { returned: true });
                    *phase = Phase::Failed(err.clone());
                    self.changed.notify_all();
                    returned
                };
                if returned {
                    self.completion.finish(Err(err));
                } else {
                    self.completion.suppress();
                }
                return;
            }
        };
        self.enter(Phase::Running);
        let mut tape = Tape::new(rate, self.options, meter.clone());
        let started = Instant::now();
        let mut block = [0.0; BLOCK];
        let mut lost = false;
        while !self.stop.load(Ordering::Acquire) && !tape.full() {
            lost = health.broken.load(Ordering::Relaxed);
            if lost || started.elapsed() >= self.options.max + LATE {
                break;
            }
            let samples = capture(&mut incoming, &mut block);
            if !samples.is_empty() {
                tape.add(samples);
            } else {
                std::thread::sleep(CHECK);
            }
        }
        // Drain only what was already queued, so a busy device cannot delay stop.
        for _ in 0..QUEUE / BLOCK {
            let samples = capture(&mut incoming, &mut block);
            if samples.is_empty() || tape.full() {
                break;
            }
            tape.add(samples);
        }
        self.enter(Phase::Ended(Arc::new(tape.finish())));
        drop(device);
        self.completion.finish(if lost {
            Err(ApiError::unsupported("the microphone is gone"))
        } else {
            Ok(Reply::Done)
        });
    }
}

fn capture<'a>(input: &mut samples::Reader, block: &'a mut [f32]) -> &'a [f32] {
    let len = input.pop(block);
    for sample in &mut block[..len] {
        *sample = if sample.is_finite() {
            sample.clamp(-1.0, 1.0)
        } else {
            0.0
        };
    }
    &block[..len]
}

/// Collects samples at the wanted rate and keeps the meter moving.
struct Tape {
    options: RecordOptions,
    resampler: Resampler,
    samples: Vec<f32>,
    /// The most samples it may hold.
    most: usize,
    native: f32,
    heard: usize,
    meter: Meter,
    loudness: Loudness,
}

impl Tape {
    fn new(native: u32, options: RecordOptions, meter: Meter) -> Self {
        let most = options.max.as_secs_f64() * f64::from(options.sample_rate);
        Self {
            options,
            resampler: Resampler::new(native, options.sample_rate),
            samples: Vec::new(),
            most: most as usize,
            native: native.max(1) as f32,
            heard: 0,
            meter,
            loudness: Loudness::default(),
        }
    }

    fn add(&mut self, new: &[f32]) {
        self.resampler.push(new, &mut self.samples);
        self.heard += new.len();
        let elapsed = self.heard as f32 / self.native;
        self.meter
            .elapsed
            .set(elapsed.min(self.options.max.as_secs_f32()));
        for new in new.chunks(BLOCK) {
            self.loudness.add(new, self.native);
        }
        self.meter.level.set(self.loudness.level);
    }

    /// Enough input came for the whole length, some of it still inside the resampler.
    fn full(&self) -> bool {
        self.heard as f32 / self.native >= self.options.max.as_secs_f32()
    }

    fn finish(mut self) -> AudioClip {
        self.resampler.finish(&mut self.samples);
        self.samples.truncate(self.most);
        self.meter.level.set(0.0);
        AudioClip {
            sample_rate: self.options.sample_rate,
            samples: self.samples,
        }
    }
}

/// Follows speech like the needle of a meter: up at once, down slowly.
#[derive(Default)]
struct Loudness {
    level: f32,
}

impl Loudness {
    /// These loudnesses, in dB below full scale, are 0 and 1.
    const QUIET: f32 = -50.0;
    const LOUD: f32 = -10.0;
    const ATTACK_SECONDS: f32 = 0.015;
    const RELEASE_SECONDS: f32 = 0.25;

    fn add(&mut self, samples: &[f32], rate: f32) {
        if samples.is_empty() {
            return;
        }
        let power = samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32;
        let db = 10.0 * power.max(1e-12).log10();
        let now = ((db - Self::QUIET) / (Self::LOUD - Self::QUIET)).clamp(0.0, 1.0);
        let time = if now > self.level {
            Self::ATTACK_SECONDS
        } else {
            Self::RELEASE_SECONDS
        };
        let passed = samples.len() as f32 / rate;
        self.level += (now - self.level) * (1.0 - (-passed / time).exp());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};

    use super::*;
    use crate::audio::pipe;

    fn options(max: f32) -> RecordOptions {
        RecordOptions {
            max: Duration::from_secs_f32(max),
            sample_rate: 16_000,
        }
    }

    /// Records from a program that writes a 1 kHz tone in real time, a tenth of a second at once.
    fn microphone(seconds: f32) -> (Microphone, Arc<AtomicBool>, Threads) {
        let script = format!(
            "import math, struct, sys, time\n\
             tone = b''.join(struct.pack('<f', 0.25 * math.sin(math.tau * i / 48)) for i in range(4800))\n\
             start = time.monotonic()\n\
             for n in range(int({seconds} * 10)):\n\
             \x20   sys.stdout.buffer.write(tone)\n\
             \x20   sys.stdout.buffer.flush()\n\
             \x20   time.sleep(max(0, start + (n + 1) / 10 - time.monotonic()))\n"
        );
        let open = Arc::new(AtomicBool::new(false));
        let opened = open.clone();
        let opener: Arc<Opener> = Arc::new(move |health, sink| {
            opened.store(true, Ordering::SeqCst);
            let gone = health.clone();
            let command = ["python3", "-I", "-c", &script];
            pipe::record(&command, sink(pipe::RATE), move || {
                gone.broken.store(true, Ordering::Relaxed);
            })
            .map(|pipe| Open::Pipe { _pipe: pipe })
        });
        let threads = Threads::default();
        (
            Microphone::with_opener(threads.clone(), opener),
            open,
            threads,
        )
    }

    fn done() -> (Done, Receiver<Result<Reply, ApiError>>) {
        let (tx, rx) = mpsc::channel();
        let done: Done = Box::new(move |result| {
            let _ = tx.send(result);
        });
        (done, rx)
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn a_recording_ends_at_its_limit_and_gives_its_clip_once() {
        let (microphone, _, threads) = microphone(5.0);
        let (done, ended) = done();
        let meter = microphone.record(Id(1), options(0.6), done).unwrap();
        let result = ended.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(matches!(result, Ok(Reply::Done)));
        assert!((meter.elapsed.get() - 0.6).abs() < 1e-3);
        let clip = microphone.stop(Id(1)).unwrap();
        assert_eq!((clip.sample_rate, clip.samples.len()), (16_000, 9600));
        assert!((rms(&clip.samples[800..8000]) - 0.177).abs() < 0.01);
        assert_eq!(
            microphone.stop(Id(1)).unwrap_err().code,
            Code::InvalidArgument
        );
        assert!(ended.recv().is_err(), "done is called only once");
        assert!(threads.wait(Duration::from_secs(5)), "the device is closed");
    }

    #[test]
    fn stopping_returns_what_was_heard_so_far() {
        let (microphone, _, threads) = microphone(5.0);
        let (done, ended) = done();
        let meter = microphone.record(Id(1), options(60.0), done).unwrap();
        while meter.elapsed.get() < 0.3 {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(meter.level.get() > 0.7, "{}", meter.level.get());
        let clip = microphone.stop(Id(1)).unwrap();
        assert!((0.25..1.5).contains(&clip.seconds()), "{clip:?}");
        assert!(ended.recv_timeout(Duration::from_secs(5)).unwrap().is_ok());
        assert!(threads.wait(Duration::from_secs(5)));
    }

    #[test]
    fn a_busy_computer_does_not_cost_the_recording() {
        let (microphone, _, _) = microphone(5.0);
        let meter = microphone.record(Id(1), options(60.0), done().0).unwrap();
        while meter.elapsed.get() < 0.3 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let recording = microphone.get(Id(1)).unwrap();
        // Its thread cannot hand over the sound until this is free.
        let phase = lock(&recording.phase);
        std::thread::scope(|scope| {
            let clip = scope.spawn(|| microphone.stop(Id(1)).unwrap());
            std::thread::sleep(HAND_OVER + Duration::from_millis(100));
            drop(phase);
            assert!(clip.join().unwrap().seconds() > 0.25);
        });
    }

    #[test]
    fn a_recording_that_does_not_end_is_given_up() {
        let recording = Recording {
            completion: Completion::new(done().0),
            phase: Mutex::new(Phase::Running),
            changed: Condvar::new(),
            stop: AtomicBool::new(true),
            taken: AtomicBool::new(true),
            options: options(60.0),
        };
        let given_up = recording.handed_over().unwrap_err();
        assert_eq!(given_up.code, Code::Timeout);
    }

    #[test]
    fn a_cancelled_recording_closes_the_device_and_never_calls_done() {
        let (microphone, _, threads) = microphone(30.0);
        let (done, ended) = done();
        microphone.record(Id(1), options(60.0), done).unwrap();
        microphone.cancel(Id(1));
        assert!(threads.wait(Duration::from_secs(5)));
        assert!(ended.recv().is_err());
        assert!(microphone.stop(Id(1)).is_err());
    }

    #[test]
    fn a_microphone_that_goes_away_fails_but_keeps_what_was_heard() {
        let (microphone, _, _) = microphone(0.5);
        let (done, ended) = done();
        microphone.record(Id(1), options(60.0), done).unwrap();
        assert!(
            ended
                .recv_timeout(Duration::from_secs(20))
                .unwrap()
                .is_err()
        );
        let clip = microphone.stop(Id(1)).unwrap();
        assert!((0.3..0.6).contains(&clip.seconds()), "{clip:?}");
    }

    #[test]
    fn no_microphone_is_unsupported_and_done_is_not_called() {
        let opener: Arc<Opener> = Arc::new(|_, _| Err("nothing there".into()));
        let microphone = Microphone::with_opener(Threads::default(), opener);
        let (done, ended) = done();
        let err = microphone.record(Id(1), options(1.0), done).unwrap_err();
        assert_eq!(err.code, Code::Unsupported);
        assert!(err.message.contains("nothing there"));
        assert!(ended.recv().is_err());
    }

    #[test]
    fn a_slow_open_failure_is_delivered_once_after_record_returns() {
        let opened = Arc::new(AtomicBool::new(false));
        let release = opened.clone();
        let opener: Arc<Opener> = Arc::new(move |_, _| {
            while !release.load(Ordering::Acquire) {
                std::thread::sleep(CHECK);
            }
            Err("nothing there".into())
        });
        let threads = Threads::default();
        let microphone = Microphone::with_opener(threads.clone(), opener);
        let (done, ended) = done();
        let recording = microphone.record(Id(1), options(1.0), done);
        opened.store(true, Ordering::Release);
        assert!(recording.is_ok());
        let err = ended
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err();
        assert_eq!(err.code, Code::Unsupported);
        assert!(threads.wait(Duration::from_secs(5)));
        assert!(ended.recv().is_err());
    }

    #[test]
    fn odd_options_are_refused_before_the_device_is_opened() {
        let (microphone, open, _) = microphone(1.0);
        for bad in [
            options(0.0),
            RecordOptions {
                sample_rate: 0,
                ..options(1.0)
            },
        ] {
            let err = microphone.record(Id(1), bad, done().0).unwrap_err();
            assert_eq!(err.code, Code::InvalidArgument);
        }
        assert!(!open.load(Ordering::SeqCst));
    }

    #[test]
    fn the_meter_rises_fast_and_falls_slowly() {
        let mut loudness = Loudness::default();
        let speech = [0.2_f32; 480];
        let silence = [0.0_f32; 480];
        for _ in 0..4 {
            loudness.add(&speech, 48_000.0);
        }
        assert!(loudness.level > 0.8, "{}", loudness.level);
        for _ in 0..4 {
            loudness.add(&silence, 48_000.0);
        }
        assert!(loudness.level > 0.6);
        for _ in 0..200 {
            loudness.add(&silence, 48_000.0);
        }
        assert!(loudness.level < 0.01);
    }
}
