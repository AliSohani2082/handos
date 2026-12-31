//! The clock of hand frames, commands and scripts.

use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use handos_proto::HandFrame;
use rustix::time::{ClockId, clock_gettime};

/// Microseconds of `CLOCK_MONOTONIC`, with which the tracker stamps frames.
pub fn now_us() -> u64 {
    let t = clock_gettime(ClockId::Monotonic);
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1_000
}

/// The time, for every thread. A replay lets it stand still while it waits for the scripts, so on
/// a computer that cannot keep up nothing runs ahead of the hands.
#[derive(Clone)]
pub struct Clock {
    stop: Arc<AtomicU64>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            stop: Arc::new(AtomicU64::new(u64::MAX)),
        }
    }
}

impl Clock {
    pub fn now(&self) -> u64 {
        now_us().min(self.stop.load(Ordering::Relaxed))
    }

    /// It goes no further than this until it is told again.
    pub fn stop_at(&self, us: u64) {
        self.stop.store(us, Ordering::Relaxed);
    }
}

/// The time the host is told. It never goes back, although a frame brings its own.
#[derive(Default)]
pub struct HostClock {
    clock: Clock,
    reached: Cell<u64>,
}

impl HostClock {
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            reached: Cell::new(0),
        }
    }

    pub fn now(&self) -> u64 {
        self.reach(self.clock.now())
    }

    /// When the tracker sent `frame`. Frames that had to wait still follow each other at the speed
    /// at which the hands moved.
    pub fn sent(&self, frame: &HandFrame) -> u64 {
        self.reach(frame.t_emit_us.min(self.clock.now()))
    }

    pub fn stop_at(&self, us: u64) {
        self.clock.stop_at(us);
    }

    /// What the host was told last.
    pub fn reached(&self) -> u64 {
        self.reached.get()
    }

    fn reach(&self, us: u64) -> u64 {
        let us = us.max(self.reached.get());
        self.reached.set(us);
        us
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_that_waited_keep_their_pace_and_time_never_goes_back() {
        let clock = HostClock::default();
        let at = |t_emit_us| {
            clock.sent(&HandFrame {
                t_emit_us,
                ..HandFrame::default()
            })
        };
        let now = now_us();
        assert_eq!(at(now - 66_000), now - 66_000);
        assert_eq!(at(now - 33_000), now - 33_000);
        assert_eq!(at(now - 50_000), now - 33_000);
        let later = at(u64::MAX);
        assert!((now..=now_us()).contains(&later), "not in the future");
        assert!(clock.now() >= later);
        assert!(at(now) >= later);
    }

    #[test]
    fn it_stands_still_for_every_thread_and_never_goes_back() {
        let shared = Clock::default();
        let clock = HostClock::new(shared.clone());
        let start = clock.now();
        clock.stop_at(start + 5);
        while now_us() < start + 1000 {}
        assert_eq!(clock.now(), start + 5);
        let there = std::thread::spawn({
            let shared = shared.clone();
            move || shared.now()
        });
        assert_eq!(there.join().unwrap(), start + 5);
        clock.stop_at(start);
        assert_eq!(clock.now(), start + 5, "never back");
        clock.stop_at(u64::MAX);
        assert!(clock.now() >= start + 1000);
        assert!(shared.now() >= start + 1000);
    }
}
