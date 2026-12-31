//! When a tracker may start, when it has stalled or keeps the camera open, and which of its frames
//! are fresh. Only times here: no process and no socket.

use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use handos_proto::HandFrame;

/// A tracker loads its model and opens the camera before the first frame.
const STARTUP: Duration = Duration::from_secs(30);
const NEXT_FRAME: Duration = Duration::from_secs(1);
/// After `off`, a tracker opens the camera again before frames resume.
const RESUME: Duration = Duration::from_secs(5);
/// How long a tracker may take to say that the camera is closed.
const CLOSE: Duration = Duration::from_secs(3);
/// With the camera closed, the only sign of life is a status every second.
const NEXT_STATUS: Duration = Duration::from_secs(5);
/// Between two starts.
const BACKOFF: [u64; 3] = [1, 2, 5];
/// The daemon asks four times a second. A longer gap means that it was busy elsewhere, with what
/// the tracker sent still unread.
const BUSY: Duration = Duration::from_millis(500);
/// An older frame says nothing about where the hands are now.
const STALE_US: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    /// No tracker runs. One may start from then on.
    Down(Instant),
    /// A frame has to come by then.
    Up(Instant),
    /// The camera has to be closed by then.
    Closing(Instant),
    /// The camera is closed. The tracker has to say so again by then.
    Closed(Instant),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Due {
    Start,
    /// It delivers no frames, or no longer says that the camera is closed.
    Stalled,
    /// It was told to close the camera and did not say that it did.
    Open,
}

pub struct Watch {
    state: State,
    /// Losses since the last frame.
    losses: usize,
    /// When the newest frame was captured.
    captured_us: u64,
    asked: Instant,
}

impl Watch {
    pub fn new(now: Instant) -> Self {
        Self {
            state: State::Down(now),
            losses: 0,
            captured_us: 0,
            asked: now,
        }
    }

    pub fn started(&mut self, now: Instant) {
        self.state = State::Up(now + STARTUP);
    }

    pub fn lost(&mut self, now: Instant) {
        let wait = BACKOFF[self.losses.min(BACKOFF.len() - 1)];
        self.state = State::Down(now + Duration::from_secs(wait));
        self.losses += 1;
    }

    /// Whether the camera should be `off`, whenever that is decided or repeated.
    pub fn want(&mut self, off: bool, now: Instant) {
        self.state = match self.state {
            State::Up(_) if off => State::Closing(now + CLOSE),
            State::Closing(_) | State::Closed(_) if !off => State::Up(now + RESUME),
            state => state,
        };
    }

    /// The tracker says whether the camera is closed.
    pub fn status(&mut self, closed: bool, now: Instant) {
        self.state = match self.state {
            State::Closing(_) | State::Closed(_) if closed => State::Closed(now + NEXT_STATUS),
            State::Closed(_) => State::Closing(now + CLOSE),
            state => state,
        };
    }

    /// Accepts a frame that is newer than the one before. Others neither count as a sign of life
    /// nor reach the hands.
    pub fn frame(&mut self, frame: &HandFrame, now: Instant, now_us: u64) -> Result<()> {
        let captured = frame.t_capture_us;
        if captured <= self.captured_us {
            bail!("a frame that is no newer than the one before");
        }
        match now_us.checked_sub(captured) {
            None => bail!("a frame from the future; its times have to be CLOCK_MONOTONIC"),
            Some(age) if age > STALE_US => bail!("a frame that is {} ms old", age / 1000),
            Some(_) => {}
        }
        self.captured_us = captured;
        self.losses = 0;
        self.state = match self.state {
            State::Up(_) => State::Up(now + NEXT_FRAME),
            // It said that the camera was closed.
            State::Closed(_) => State::Closing(now),
            state => state,
        };
        Ok(())
    }

    /// What to do now. The daemon asks regularly.
    pub fn due(&mut self, now: Instant, off: bool) -> Option<Due> {
        self.want(off, now);
        let gap = now - self.asked;
        self.asked = now;
        if let State::Up(by) | State::Closing(by) | State::Closed(by) = &mut self.state
            && gap > BUSY
        {
            *by += gap;
        }
        match self.state {
            State::Down(from) => (!off && now >= from).then_some(Due::Start),
            State::Up(by) | State::Closed(by) => (now >= by).then_some(Due::Stalled),
            State::Closing(by) => (now >= by).then_some(Due::Open),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// A clock that starts at 10 s, and a watch the daemon asks every 250 ms.
    struct Bench {
        watch: Watch,
        now: Instant,
        us: u64,
        off: bool,
    }

    impl Bench {
        fn new() -> Self {
            let now = Instant::now();
            Self {
                watch: Watch::new(now),
                now,
                us: 10_000_000,
                off: false,
            }
        }

        /// The first thing that is due within `ms`, and after how many.
        fn wait(&mut self, ms: u32) -> Option<(u32, Due)> {
            for passed in (250..=ms).step_by(250) {
                self.now += 250 * MS;
                self.us += 250_000;
                if let Some(due) = self.watch.due(self.now, self.off) {
                    return Some((passed, due));
                }
            }
            None
        }

        fn frame(&mut self, age_us: u64) -> Result<()> {
            let frame = HandFrame {
                t_capture_us: self.us - age_us,
                ..HandFrame::default()
            };
            self.watch.frame(&frame, self.now, self.us)
        }

        fn start(&mut self) {
            assert_eq!(self.wait(10_000).map(|(_, due)| due), Some(Due::Start));
            self.watch.started(self.now);
        }

        fn running() -> Self {
            let mut bench = Self::new();
            bench.start();
            bench.frame(30_000).unwrap();
            bench
        }
    }

    #[test]
    fn a_tracker_that_stops_sending_frames_is_replaced_after_growing_pauses() {
        let mut bench = Bench::new();
        bench.start();
        assert_eq!(bench.wait(60_000), Some((30_000, Due::Stalled)));
        for seconds in [1, 2, 5, 5] {
            bench.watch.lost(bench.now);
            assert_eq!(bench.wait(60_000), Some((seconds * 1000, Due::Start)));
            bench.watch.started(bench.now);
        }
        // One frame, and the next failure is the first again.
        bench.frame(30_000).unwrap();
        assert_eq!(bench.wait(60_000), Some((1000, Due::Stalled)));
        bench.watch.lost(bench.now);
        assert_eq!(bench.wait(60_000), Some((1000, Due::Start)));
    }

    #[test]
    fn a_change_of_mind_does_not_shorten_the_pause_between_starts() {
        let mut bench = Bench::running();
        for _ in 0..3 {
            bench.watch.lost(bench.now);
        }
        assert_eq!(bench.wait(1000), None);
        bench.off = true;
        assert_eq!(bench.wait(1000), None);
        bench.off = false;
        assert_eq!(bench.wait(10_000), Some((3000, Due::Start)));
    }

    #[test]
    fn a_tracker_that_does_not_close_the_camera_is_stopped() {
        let mut bench = Bench::running();
        bench.off = true;
        // Whatever it sends in the meantime.
        assert_eq!(bench.wait(1500), None);
        bench.frame(30_000).unwrap();
        bench.watch.status(false, bench.now);
        assert_eq!(bench.wait(10_000), Some((1750, Due::Open)));
        bench.watch.lost(bench.now);
        // No tracker starts while the camera should be off.
        assert_eq!(bench.wait(60_000), None);
        bench.off = false;
        assert_eq!(bench.wait(1000), Some((250, Due::Start)));
    }

    #[test]
    fn a_closed_camera_stays_closed_as_long_as_the_tracker_says_so() {
        let mut bench = Bench::running();
        bench.off = true;
        for _ in 0..20 {
            assert_eq!(bench.wait(1000), None);
            bench.watch.status(true, bench.now);
        }
        // Opening it again takes longer than a frame.
        bench.off = false;
        assert_eq!(bench.wait(4000), None);
        bench.frame(30_000).unwrap();
        assert_eq!(bench.wait(10_000), Some((1000, Due::Stalled)));
    }

    #[test]
    fn a_tracker_that_says_the_camera_is_closed_has_to_keep_to_it() {
        let closed = || {
            let mut bench = Bench::running();
            bench.off = true;
            assert_eq!(bench.wait(250), None);
            bench.watch.status(true, bench.now);
            assert_eq!(bench.wait(250), None);
            bench
        };
        let mut silent = closed();
        assert_eq!(silent.wait(10_000), Some((4750, Due::Stalled)));

        let mut filming = closed();
        filming.frame(30_000).unwrap();
        assert_eq!(filming.wait(10_000), Some((250, Due::Open)));

        let mut opened = closed();
        opened.watch.status(false, opened.now);
        assert_eq!(opened.wait(10_000), Some((3000, Due::Open)));
    }

    #[test]
    fn only_fresh_frames_are_a_sign_of_life() {
        let mut bench = Bench::running();
        for _ in 0..3 {
            assert_eq!(bench.wait(250), None);
            assert!(bench.frame(1_500_000).is_err(), "an old one");
        }
        assert_eq!(bench.wait(1000), Some((250, Due::Stalled)));

        let mut bench = Bench::running();
        assert!(bench.frame(30_000).is_err(), "the same again");
        assert!(bench.frame(40_000).is_err(), "an earlier one");
        let ahead = HandFrame {
            t_capture_us: bench.us + 1,
            ..HandFrame::default()
        };
        assert!(bench.watch.frame(&ahead, bench.now, bench.us).is_err());
        assert!(bench.frame(20_000).is_ok());

        // One that waited for long is newer than the last, but still old.
        bench.us += 5_000_000;
        assert!(bench.frame(1_100_000).is_err());
        assert!(bench.frame(900_000).is_ok());
    }

    #[test]
    fn time_the_daemon_spent_elsewhere_does_not_count() {
        let mut bench = Bench::running();
        assert_eq!(bench.wait(500), None);
        bench.now += 5000 * MS;
        assert_eq!(bench.watch.due(bench.now, false), None);
        assert_eq!(bench.wait(1000), Some((500, Due::Stalled)));
    }
}
