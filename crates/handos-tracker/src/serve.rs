//! Tells the daemon which hands there are, at the rate that it asks for.

use std::{
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::Path,
};

use anyhow::{Context, Result, bail};
use handos_proto::{
    FLAG_WORLD, Hand, HandFrame, PROTOCOL,
    control::{DaemonMsg, MAX_PACKET, TrackerMode, TrackerMsg, decode_control, encode_control},
    encode_frame,
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
    net::{
        AddressFamily, RecvFlags, SendFlags, SocketAddrUnix, SocketFlags, SocketType, connect,
        recv, send, socket_with,
    },
};

use crate::{
    camera::{Camera, Ready, now_us},
    hands::HANDS,
    picture::Rgb,
};

/// How often the daemon hears how things are, in microseconds.
const REPORT_US: u64 = 1_000_000;
/// A camera that has no picture for so long is broken. It may take longer for the first one.
const STALLED_US: u64 = 1_000_000;
const FIRST_US: u64 = 5_000_000;
/// The slowest rate that the daemon can ask for.
const SLOWEST: f32 = 0.1;

/// Finds hands in pictures, which have to come in the order in which they were taken.
pub trait Eyes {
    fn find(&mut self, picture: &Rgb, taken_us: u64) -> Vec<Hand>;

    /// The camera was closed: whoever comes next may be someone else.
    fn forget(&mut self);
}

/// The daemon's socket.
pub struct Daemon(OwnedFd);

impl Daemon {
    pub fn connect(path: &Path) -> Result<Self> {
        let socket = socket_with(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )?;
        let address = SocketAddrUnix::new(path)?;
        connect(&socket, &address)
            .with_context(|| format!("no daemon listens at {}", path.display()))?;
        Ok(Self(socket))
    }

    /// Whether it got the packet. It does not if it is too busy to read.
    fn send(&self, packet: &[u8]) -> Result<bool> {
        match send(&self.0, packet, SendFlags::DONTWAIT | SendFlags::NOSIGNAL) {
            Ok(sent) => Ok(sent == packet.len()),
            Err(Errno::AGAIN) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    fn tell(&self, message: &TrackerMsg) -> Result<bool> {
        self.send(&encode_control(message)?)
    }

    /// The next thing that it says, if it said something.
    fn hear(&self) -> Result<Option<DaemonMsg>> {
        let mut packet = [0; 1024];
        let len = match recv(&self.0, &mut packet, RecvFlags::DONTWAIT | RecvFlags::TRUNC) {
            // It is gone.
            Ok((_, 0)) | Err(Errno::CONNRESET) => return Ok(Some(DaemonMsg::Shutdown)),
            Ok((_, len)) => len,
            Err(Errno::AGAIN | Errno::INTR) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let packet = packet
            .get(..len)
            .filter(|_| len <= MAX_PACKET)
            .context("the daemon says too much")?;
        decode_control(packet)
            .context("the daemon says something else than a tracker knows")
            .map(Some)
    }
}

/// Waits until the daemon says something or the camera has a picture, but not after `until_us`.
pub fn wait(daemon: Option<&Daemon>, camera: Option<&dyn Camera>, mut until_us: u64) -> Result<()> {
    let mut sources: Vec<BorrowedFd> = daemon.iter().map(|daemon| daemon.0.as_fd()).collect();
    match camera.map(Camera::ready) {
        Some(Ready::Readable(camera)) => sources.push(camera),
        Some(Ready::At(due_us)) => until_us = until_us.min(due_us),
        None => {}
    }
    let mut sources: Vec<PollFd> = sources
        .into_iter()
        .map(|fd| PollFd::from_borrowed_fd(fd, PollFlags::IN))
        .collect();
    let left = until_us.saturating_sub(now_us());
    let left = Timespec {
        tv_sec: (left / 1_000_000) as i64,
        tv_nsec: (left % 1_000_000 * 1000) as i64,
    };
    match poll(&mut sources, Some(&left)) {
        Ok(_) | Err(Errno::INTR) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

/// Follows the hands until the daemon has enough. If something fails, it hears about that.
pub fn serve(
    daemon: &Daemon,
    open: impl FnMut() -> Result<Box<dyn Camera>>,
    eyes: &mut dyn Eyes,
    fastest: f32,
) -> Result<()> {
    let result = follow(daemon, open, eyes, fastest);
    if let Err(err) = &result {
        let error = Some(format!("{err:#}"));
        let _ = daemon.tell(&TrackerMsg::Status {
            fps: 0.0,
            infer_ms: 0.0,
            dropped: 0,
            mode: None,
            error,
        });
    }
    result
}

fn follow(
    daemon: &Daemon,
    mut open: impl FnMut() -> Result<Box<dyn Camera>>,
    eyes: &mut dyn Eyes,
    fastest: f32,
) -> Result<()> {
    let mut camera = Some(open()?);
    if let Some(camera) = &camera {
        daemon.tell(&TrackerMsg::Hello {
            protocol: PROTOCOL,
            name: "handos-tracker".into(),
            max_hands: HANDS as u8,
            world: true,
            camera: camera.info(),
        })?;
    }

    let (mut mode, mut rate) = (TrackerMode::Active, Rate::new(fastest));
    let mut picture = Rgb::default();
    let mut packet = Vec::new();
    let mut seq: u32 = 0;
    // Since the last report.
    let (mut reported_us, mut frames, mut infer_ms) = (now_us(), 0, 0.0);
    // Of cameras that are closed, and frames that the daemon did not read.
    let mut dropped = 0;
    let mut late_us = now_us() + FIRST_US;
    loop {
        let mut closed = false;
        while let Some(message) = daemon.hear()? {
            let DaemonMsg::Set { mode: wanted, fps } = message else {
                return Ok(());
            };
            mode = wanted;
            rate = Rate::asked(mode, fps, fastest);
            if mode == TrackerMode::Off {
                if let Some(camera) = camera.take() {
                    dropped += camera.dropped();
                    eyes.forget();
                    closed = true;
                }
            } else if camera.is_none() {
                camera = Some(open()?);
                late_us = now_us() + FIRST_US;
            }
        }

        let now = now_us();
        // The daemon waits to hear that the camera is closed.
        if closed || now >= reported_us + REPORT_US {
            let fps = frames as f32 / (now - reported_us).max(1) as f32 * 1e6;
            daemon.tell(&TrackerMsg::Status {
                fps: if camera.is_some() { fps } else { 0.0 },
                infer_ms,
                dropped: dropped + camera.as_ref().map_or(0, |camera| camera.dropped()),
                mode: Some(mode),
                error: None,
            })?;
            (reported_us, frames) = (now, 0);
        }

        if let Some(camera) = &mut camera {
            let from_us = rate.wants_from(camera.info().fps);
            if let Some(taken_us) = camera.read(from_us, &mut picture)? {
                rate.used(taken_us);
                late_us = now + STALLED_US.max(2 * rate.interval_us);
                let began_us = now_us();
                let hands = eyes.find(&picture, taken_us);
                let t_emit_us = now_us();
                infer_ms = (t_emit_us - began_us) as f32 / 1000.0;
                let frame = HandFrame {
                    flags: FLAG_WORLD,
                    seq,
                    t_capture_us: taken_us,
                    t_emit_us,
                    hands,
                };
                encode_frame(&frame, &mut packet)?;
                dropped += u64::from(!daemon.send(&packet)?);
                seq = seq.wrapping_add(1);
                frames += 1;
            } else if now > late_us {
                bail!("the camera stopped delivering pictures");
            }
        }
        wait(Some(daemon), camera.as_deref(), reported_us + REPORT_US)?;
    }
}

/// Chooses pictures so that there are so many per second on average, whatever the rate of the camera.
struct Rate {
    interval_us: u64,
    due_us: u64,
}

impl Rate {
    fn new(fps: f32) -> Self {
        Self {
            interval_us: (1e6 / fps) as u64,
            due_us: 0,
        }
    }

    /// What the daemon wants, but never more than `fastest`.
    fn asked(mode: TrackerMode, fps: Option<f32>, fastest: f32) -> Self {
        let usual = if mode == TrackerMode::Idle {
            5.0
        } else {
            fastest
        };
        Self::new(fps.unwrap_or(usual).max(SLOWEST).min(fastest))
    }

    /// Pictures that were taken before this are not needed. Of two, the one nearer to when one is due is.
    fn wants_from(&self, camera_fps: f32) -> u64 {
        let half = if camera_fps > 0.0 {
            5e5 / camera_fps
        } else {
            0.0
        };
        self.due_us.saturating_sub(half as u64)
    }

    fn used(&mut self, taken_us: u64) {
        self.due_us = taken_us.max(self.due_us + self.interval_us);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicU32, Ordering},
        },
        thread::{self, JoinHandle},
    };

    use handos_proto::{Handedness, MSG_FRAME, control::CameraInfo, decode_frame};
    use rustix::net::{socketpair, sockopt::set_socket_timeout};

    use super::*;

    /// Has a new picture every 5 ms.
    struct Lamp {
        next_us: u64,
        open: Arc<AtomicU32>,
    }

    impl Camera for Lamp {
        fn info(&self) -> CameraInfo {
            CameraInfo {
                width: 640,
                height: 480,
                fps: 200.0,
            }
        }

        fn ready(&self) -> Ready<'_> {
            Ready::At(self.next_us)
        }

        fn read(&mut self, from_us: u64, into: &mut Rgb) -> Result<Option<u64>> {
            let taken_us = self.next_us;
            if taken_us > now_us() {
                return Ok(None);
            }
            self.next_us += 5000;
            into.resize(4, 4);
            Ok((taken_us >= from_us).then_some(taken_us))
        }

        fn dropped(&self) -> u64 {
            3
        }
    }

    impl Drop for Lamp {
        fn drop(&mut self) {
            self.open.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Sees one hand, with the number of times that it had to forget.
    #[derive(Default)]
    struct One(u32);

    impl Eyes for One {
        fn find(&mut self, picture: &Rgb, _: u64) -> Vec<Hand> {
            assert_eq!(picture.width, 4);
            let points = [[0.1, 0.2, 0.3]; 21];
            vec![Hand {
                track_id: self.0,
                handedness: Handedness::Left,
                handedness_score: 0.9,
                presence: 1.0,
                landmarks: points,
                world: Some(points),
            }]
        }

        fn forget(&mut self) {
            self.0 += 1;
        }
    }

    struct Test {
        daemon: OwnedFd,
        /// How many cameras are open, and how many were opened.
        open: Arc<AtomicU32>,
        opened: Arc<AtomicU32>,
        tracker: JoinHandle<Result<()>>,
    }

    fn start() -> Test {
        let (daemon, ours) = socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )
        .unwrap();
        let patience = Some(std::time::Duration::from_secs(5));
        set_socket_timeout(&daemon, rustix::net::sockopt::Timeout::Recv, patience).unwrap();
        let (open, opened) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let counts = (open.clone(), opened.clone());
        let tracker = thread::spawn(move || {
            let camera = || {
                counts.0.fetch_add(1, Ordering::SeqCst);
                counts.1.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(Lamp {
                    next_us: now_us(),
                    open: counts.0.clone(),
                }) as Box<dyn Camera>)
            };
            serve(&Daemon(ours), camera, &mut One::default(), 100.0)
        });
        Test {
            daemon,
            open,
            opened,
            tracker,
        }
    }

    impl Test {
        fn tell(&self, message: &DaemonMsg) {
            let packet = encode_control(message).unwrap();
            send(&self.daemon, &packet, SendFlags::empty()).unwrap();
        }

        fn packet(&self) -> Vec<u8> {
            let mut packet = vec![0; MAX_PACKET];
            let (_, len) = recv(&self.daemon, &mut packet[..], RecvFlags::empty()).unwrap();
            packet.truncate(len);
            packet
        }

        fn frame(&self) -> HandFrame {
            loop {
                let packet = self.packet();
                if packet[0] == MSG_FRAME {
                    return decode_frame(&packet).unwrap();
                }
            }
        }

        /// The next report, whatever comes before.
        fn status(&self) -> (f32, u64, Option<TrackerMode>, Option<String>) {
            loop {
                let packet = self.packet();
                if packet[0] != MSG_FRAME
                    && let TrackerMsg::Status {
                        fps,
                        dropped,
                        mode,
                        error,
                        ..
                    } = decode_control(&packet).unwrap()
                {
                    return (fps, dropped, mode, error);
                }
            }
        }
    }

    #[test]
    fn the_camera_is_closed_before_the_daemon_hears_so_and_opens_again() {
        let test = start();
        let TrackerMsg::Hello {
            camera, max_hands, ..
        } = decode_control(&test.packet()).unwrap()
        else {
            panic!("it does not say hello");
        };
        assert_eq!((camera.width, max_hands), (640, 2));
        let frame = test.frame();
        assert_eq!(
            (frame.hands.len(), frame.seq, frame.hands[0].track_id),
            (1, 0, 0)
        );
        assert!(0 < frame.t_capture_us && frame.t_capture_us <= frame.t_emit_us);

        test.tell(&DaemonMsg::Set {
            mode: TrackerMode::Off,
            fps: None,
        });
        assert_eq!(test.status(), (0.0, 3, Some(TrackerMode::Off), None));
        assert_eq!(test.open.load(Ordering::SeqCst), 0);
        // It says so every second, and sends no frames.
        let packet = test.packet();
        assert!(matches!(
            decode_control(&packet).unwrap(),
            TrackerMsg::Status {
                mode: Some(TrackerMode::Off),
                fps: 0.0,
                ..
            }
        ));
        assert_eq!(test.opened.load(Ordering::SeqCst), 1);

        test.tell(&DaemonMsg::Set {
            mode: TrackerMode::Idle,
            fps: Some(5.0),
        });
        assert_eq!(
            test.frame().hands[0].track_id,
            1,
            "it should forget the hands"
        );
        assert_eq!(test.opened.load(Ordering::SeqCst), 2);

        test.tell(&DaemonMsg::Shutdown);
        test.tracker.join().unwrap().unwrap();
        assert_eq!(test.open.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn it_ends_with_the_daemon() {
        let test = start();
        test.frame();
        drop(test.daemon);
        // It notices when it says or hears something.
        let _ = test.tracker.join().unwrap();
        assert_eq!(test.open.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn what_fails_is_told_to_the_daemon() {
        let test = start();
        test.frame();
        send(
            &test.daemon,
            b"\x02{\"type\":\"dance\"}",
            SendFlags::empty(),
        )
        .unwrap();
        let error = loop {
            if let (.., Some(error)) = test.status() {
                break error;
            }
        };
        assert!(error.contains("a tracker knows"), "{error}");
        assert!(test.tracker.join().unwrap().is_err());
    }

    #[test]
    fn the_daemon_asks_for_a_rate_within_reason() {
        for (mode, fps, fastest, interval_us) in [
            (TrackerMode::Active, None, 30.0, 33_333),
            (TrackerMode::Active, Some(15.0), 30.0, 66_666),
            (TrackerMode::Active, Some(60.0), 30.0, 33_333),
            (TrackerMode::Idle, None, 30.0, 200_000),
            (TrackerMode::Idle, None, 2.0, 500_000),
            (TrackerMode::Idle, Some(0.001), 30.0, 10_000_000),
            // The user wanted it slower than the slowest.
            (TrackerMode::Idle, Some(0.05), 0.05, 20_000_000),
        ] {
            assert_eq!(Rate::asked(mode, fps, fastest).interval_us, interval_us);
        }
    }

    #[test]
    fn pictures_are_used_at_the_rate_that_the_daemon_asks_for() {
        // (the camera's rate, the wanted one, how many of 300 pictures are used)
        for (camera, fps, used) in [
            (30.0, 30.0, 300),
            (30.0, 5.0, 50),
            (30.0, 20.0, 200),
            (30.0, 15.0, 150),
            (15.0, 30.0, 300),
        ] {
            let mut rate = Rate::new(fps);
            let mut count = 0_i32;
            for i in 0..300_u64 {
                // Pictures do not come quite regularly.
                let taken_us =
                    1_000_000 + (i as f32 * 1e6 / camera) as u64 + [0, 4000, 1500][i as usize % 3];
                if taken_us >= rate.wants_from(camera) {
                    rate.used(taken_us);
                    count += 1;
                }
            }
            assert!(
                (count - used).abs() <= 2,
                "{count} of 300 at {camera} for {fps}"
            );
        }
    }
}
