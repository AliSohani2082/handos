//! The script thread. The host sends events and never waits for it; whatever scripts ask for
//! comes back through one callback.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use handos_model::{Command, HostEvent};
use rustix::time::{ClockId, clock_gettime};

use crate::{Notice, Options, Runtime};

/// Cleanups get their 200 ms, and a little for everything else.
const GOODBYE: Duration = Duration::from_millis(500);
/// The thread does not look at the clock more often than this.
const SHORTEST: Duration = Duration::from_millis(1);

type Job = Box<dyn FnOnce(&mut Runtime, u64) + Send>;

enum Message {
    Events(Vec<HostEvent>),
    Run(Job),
    Wake,
    Stop,
}

pub struct Scripts {
    sender: mpsc::Sender<Message>,
    /// When the turn that runs now began, in microseconds; 0 between turns.
    busy: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

/// Microseconds of `CLOCK_MONOTONIC`. It measures how long a turn takes, whatever time scripts are told.
fn now_us() -> u64 {
    let t = clock_gettime(ClockId::Monotonic);
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1_000
}

impl Scripts {
    /// `clock` tells scripts the time, in microseconds and on the clock of the events. `output` is
    /// called on the script thread after every turn that asked for something.
    pub fn spawn(
        options: Options,
        clock: impl Fn() -> u64 + Send + 'static,
        output: impl FnMut(Vec<Command>, Vec<Notice>) + Send + 'static,
    ) -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let busy = Arc::new(AtomicU64::new(0));
        let (wake, watched) = (sender.clone(), busy.clone());
        let thread = thread::Builder::new()
            .name("scripts".into())
            // Tracebacks and JSON recurse; Luau's own stack is on the heap.
            .stack_size(4 << 20)
            .spawn(move || {
                let wake = Arc::new(move || {
                    let _ = wake.send(Message::Wake);
                });
                run(
                    Runtime::new(options, wake),
                    &receiver,
                    &clock,
                    output,
                    &watched,
                );
            })?;
        Ok(Self {
            sender,
            busy,
            thread: Some(thread),
        })
    }

    pub fn send(&self, events: Vec<HostEvent>) {
        if !events.is_empty() {
            let _ = self.sender.send(Message::Events(events));
        }
    }

    /// Runs a request, such as an apply, on the script thread. It gets the current time.
    pub fn run(&self, job: impl FnOnce(&mut Runtime, u64) + Send + 'static) {
        let _ = self.sender.send(Message::Run(Box::new(job)));
    }

    /// How long the current turn has been running, in seconds. The interrupt stops a turn after
    /// 50 ms; if this grows to seconds, a library function hangs.
    pub fn busy_for(&self) -> f32 {
        match self.busy.load(Ordering::Relaxed) {
            0 => 0.0,
            since => now_us().saturating_sub(since) as f32 * 1e-6,
        }
    }

    pub fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Scripts {
    fn drop(&mut self) {
        let _ = self.sender.send(Message::Stop);
        let Some(thread) = self.thread.take() else {
            return;
        };
        let until = Instant::now() + GOODBYE;
        while !thread.is_finished() && Instant::now() < until {
            thread::sleep(Duration::from_millis(2));
        }
        if thread.is_finished() {
            let _ = thread.join();
        } else {
            tracing::warn!("the script thread did not stop in time; leaving it behind");
        }
    }
}

fn run(
    mut runtime: Runtime,
    receiver: &mpsc::Receiver<Message>,
    clock: &impl Fn() -> u64,
    mut output: impl FnMut(Vec<Command>, Vec<Notice>),
    busy: &AtomicU64,
) {
    let mut more = false;
    loop {
        let message = if more {
            receiver.try_recv().ok()
        } else {
            busy.store(0, Ordering::Relaxed);
            match wait(receiver, runtime.next_deadline(), clock) {
                Ok(message) => message,
                Err(()) => break,
            }
        };
        busy.store(now_us(), Ordering::Relaxed);
        let mut next = message;
        let mut stop = false;
        while let Some(message) = next {
            match message {
                Message::Events(events) => {
                    for event in events {
                        runtime.handle(event);
                    }
                }
                Message::Run(job) => job(&mut runtime, clock()),
                Message::Wake => {}
                Message::Stop => {
                    stop = true;
                    break;
                }
            }
            next = receiver.try_recv().ok();
        }
        if stop {
            runtime.unload(clock());
        } else {
            busy.store(now_us(), Ordering::Relaxed);
            more = runtime.step(clock());
        }
        let (commands, notices) = (runtime.take_commands(), runtime.take_notices());
        if !commands.is_empty() || !notices.is_empty() {
            output(commands, notices);
        }
        if stop {
            break;
        }
    }
    busy.store(0, Ordering::Relaxed);
}

/// The next message, or `None` when the deadline came first. `Err` when nobody can send any more.
fn wait(
    receiver: &mpsc::Receiver<Message>,
    deadline: Option<u64>,
    clock: &impl Fn() -> u64,
) -> Result<Option<Message>, ()> {
    let Some(deadline) = deadline else {
        return receiver.recv().map(Some).map_err(|_| ());
    };
    let left = match deadline.saturating_sub(clock()) {
        0 => Duration::ZERO,
        // The clock may stand still just before the deadline.
        left => Duration::from_micros(left).max(SHORTEST),
    };
    match receiver.recv_timeout(left) {
        Ok(message) => Ok(Some(message)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err(()),
    }
}
