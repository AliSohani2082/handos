//! Pictures as they are taken: from a webcam, or from a film that plays in its place.

use std::{
    fs::{File, OpenOptions},
    io::ErrorKind,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::OpenOptionsExt,
    },
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use handos_proto::control::CameraInfo;
use rustix::time::{ClockId, clock_gettime};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

use crate::{film::Film, picture::Rgb};
use v4l2::{MJPG, Memory, YUYV};

mod v4l2;

/// The camera writes one picture while another one is read, and there is room for some more when that takes
/// longer.
const BUFFERS: u32 = 4;

/// After the end of a film there is a dark picture this often, in microseconds.
const DARK_US: u64 = 33_333;

/// The time of `CLOCK_MONOTONIC` in microseconds. The daemon uses the same clock.
pub fn now_us() -> u64 {
    let now = clock_gettime(ClockId::Monotonic);
    (now.tv_sec * 1_000_000 + now.tv_nsec / 1000) as u64
}

/// What says that there is a picture.
pub enum Ready<'a> {
    /// It can be read.
    Readable(BorrowedFd<'a>),
    /// The clock, which is at this microsecond then.
    At(u64),
}

pub trait Camera {
    fn info(&self) -> CameraInfo;

    fn ready(&self) -> Ready<'_>;

    /// Reads the newest picture and says when it was taken, unless there is no new one, or it was taken
    /// before `from_us`. The next call only looks at newer ones.
    fn read(&mut self, from_us: u64, into: &mut Rgb) -> Result<Option<u64>>;

    /// How many pictures were passed over.
    fn dropped(&self) -> u64;
}

/// Opens a video device, or a film in its place.
pub fn open(path: &Path, width: u32, height: u32, fps: f32) -> Result<Box<dyn Camera>> {
    Ok(if path.is_file() {
        Box::new(Cinema::open(path, width, height, fps)?)
    } else {
        Box::new(
            Webcam::open(path, width, height, fps)
                .with_context(|| format!("cannot use the camera {}", path.display()))?,
        )
    })
}

struct Webcam {
    device: File,
    shared: Vec<Memory>,
    format: v4l2::Format,
    fps: f32,
    dropped: u64,
}

impl Webcam {
    fn open(path: &Path, width: u32, height: u32, fps: f32) -> Result<Self> {
        let open = || {
            OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
        };
        let device = open()?;
        let can = v4l2::capabilities(&device).context("it is not a video device")?;
        let needed = v4l2::VIDEO_CAPTURE | v4l2::STREAMING;
        ensure!(
            can & needed == needed,
            "it delivers no pictures; cameras often have a second device"
        );

        // Pictures that are not compressed need no work, but not every camera delivers them fast enough.
        let wanted = 1.05 / fps;
        let plain = v4l2::intervals(&device, YUYV, width, height)
            .iter()
            .any(|interval| *interval <= wanted);
        let kinds = if plain { [YUYV, MJPG] } else { [MJPG, YUYV] };
        let mut failed = None;
        for pixels in kinds {
            // A device that could not start with one kind of pictures has to be opened again for another.
            match Self::start(open()?, pixels, width, height, fps) {
                Ok(Some(camera)) => return Ok(camera),
                Ok(None) => {}
                Err(err) => failed = Some(err),
            }
        }
        Err(failed.unwrap_or_else(|| anyhow::anyhow!("it has neither YUYV nor MJPG pictures")))
    }

    /// `None` if the camera has no pictures of this kind.
    fn start(device: File, pixels: u32, width: u32, height: u32, fps: f32) -> Result<Option<Self>> {
        let busy = |err: std::io::Error| match err.kind() {
            ErrorKind::ResourceBusy => anyhow::Error::new(err).context("another program uses it"),
            ErrorKind::StorageFull => {
                anyhow::Error::new(err).context("USB has no room for its pictures")
            }
            _ => err.into(),
        };
        let format = v4l2::set_format(&device, pixels, width, height).map_err(busy)?;
        if format.pixels != pixels {
            return Ok(None);
        }
        ensure!(
            format.width >= 2 && format.height >= 2,
            "its pictures have no size"
        );
        let fps = v4l2::set_rate(&device, fps).unwrap_or(fps);
        let shared = Memory::share(&device, BUFFERS).map_err(busy)?;
        v4l2::start(&device).map_err(busy)?;
        Ok(Some(Self {
            device,
            shared,
            format,
            fps,
            dropped: 0,
        }))
    }

    /// Reads a picture, unless it is damaged.
    fn decode(&self, buffer: &v4l2::Buffer, into: &mut Rgb) -> Option<()> {
        let bytes = Memory::of(&self.shared, buffer)?;
        into.resize(self.format.width as usize, self.format.height as usize);
        if self.format.pixels == YUYV {
            let stride = self.format.stride as usize;
            let whole = bytes.len() >= stride * (into.height - 1) + 2 * into.width;
            whole.then(|| into.fill_from_yuyv(bytes, stride))
        } else {
            decode_jpeg(bytes, into)
        }
    }
}

impl Camera for Webcam {
    fn info(&self) -> CameraInfo {
        CameraInfo {
            width: self.format.width,
            height: self.format.height,
            fps: self.fps,
        }
    }

    fn ready(&self) -> Ready<'_> {
        Ready::Readable(self.device.as_fd())
    }

    fn read(&mut self, from_us: u64, into: &mut Rgb) -> Result<Option<u64>> {
        let now = now_us();
        let mut newest: Option<v4l2::Buffer> = None;
        let mut full = 0;
        loop {
            let buffer = match v4l2::dequeue(&self.device) {
                Ok(buffer) if buffer.is_damaged() => Some(buffer),
                Ok(buffer) => newest.replace(buffer),
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) => return Err(err).context("the camera delivers no more pictures"),
            };
            full += 1;
            if let Some(mut older) = buffer {
                self.dropped += 1;
                v4l2::queue(&self.device, &mut older)?;
            }
        }
        let Some(mut buffer) = newest else {
            return Ok(None);
        };
        // The kernel writes down when a picture began to arrive. Some drivers use another clock.
        let taken_us = buffer
            .taken_us()
            .filter(|taken| now.saturating_sub(*taken) < 1_000_000);
        let taken_us = taken_us.map_or(now, |taken| taken.min(now));
        // With no room left, the camera could not store what came after it. Who knows how old it is; the next
        // one comes soon.
        let old = full >= self.shared.len();
        let read = !old && taken_us >= from_us && self.decode(&buffer, into).is_some();
        self.dropped += u64::from(!read);
        v4l2::queue(&self.device, &mut buffer)?;
        Ok(read.then_some(taken_us))
    }

    fn dropped(&self) -> u64 {
        self.dropped
    }
}

/// Webcams compress every picture as a JPEG of its own, without the tables that all of them share.
fn decode_jpeg(bytes: &[u8], into: &mut Rgb) -> Option<()> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().ok()?;
    let size = decoder
        .info()
        .map(|info| (usize::from(info.width), usize::from(info.height)));
    let pixels = into.pixels.as_flattened_mut();
    (size == Some((into.width, into.height)) && decoder.output_buffer_size() == Some(pixels.len()))
        .then(|| decoder.decode_into(pixels).ok())?
}

/// A film in place of a camera. It plays in real time, and then the camera sees nothing.
struct Cinema {
    film: Film,
    fps: f32,
    began_us: u64,
    /// The next picture, and when it is due. After the last one it is dark.
    next: Rgb,
    next_us: u64,
    over: bool,
    dropped: u64,
}

impl Cinema {
    fn open(path: &Path, width: u32, height: u32, fps: f32) -> Result<Self> {
        let mut film = Film::open(path, width, height)?;
        let mut next = Rgb::new(width as usize, height as usize);
        ensure!(film.read(&mut next)?.is_some(), "the film has no pictures");
        let began_us = now_us();
        Ok(Self {
            film,
            fps,
            began_us,
            next,
            next_us: began_us,
            over: false,
            dropped: 0,
        })
    }

    fn advance(&mut self) -> Result<()> {
        if !self.over {
            if let Some(taken_us) = self.film.read(&mut self.next)? {
                self.next_us = self.began_us + taken_us;
                return Ok(());
            }
            self.over = true;
        }
        self.next.pixels.fill([0; 4]);
        self.next_us = self.next_us.max(now_us() - DARK_US) + DARK_US;
        Ok(())
    }
}

impl Camera for Cinema {
    fn info(&self) -> CameraInfo {
        CameraInfo {
            width: self.next.width as u32,
            height: self.next.height as u32,
            fps: self.fps,
        }
    }

    fn ready(&self) -> Ready<'_> {
        Ready::At(self.next_us)
    }

    fn read(&mut self, from_us: u64, into: &mut Rgb) -> Result<Option<u64>> {
        let mut newest = None;
        while self.next_us <= now_us() {
            self.dropped += u64::from(newest.is_some());
            newest = Some(self.next_us);
            into.resize(self.next.width, self.next.height);
            std::mem::swap(into, &mut self.next);
            self.advance()?;
        }
        Ok(newest.filter(|taken_us| *taken_us >= from_us))
    }

    fn dropped(&self) -> u64 {
        self.dropped
    }
}

/// How fast and how bright the pictures of a camera are.
pub fn probe(camera: &mut dyn Camera) -> Result<(f32, f32)> {
    let mut picture = Rgb::default();
    let (mut first_us, mut last_us, mut count, mut brightness) = (None, 0, 0_u32, 0.0);
    let began_us = now_us();
    while now_us() < first_us.unwrap_or(began_us + 1_000_000) + 2_000_000 {
        crate::serve::wait(None, Some(camera), now_us() + 100_000)?;
        if let Some(taken_us) = camera.read(0, &mut picture)? {
            first_us.get_or_insert(taken_us);
            last_us = taken_us;
            count += 1;
            brightness += picture.brightness();
        }
    }
    let Some(first_us) = first_us.filter(|first_us| last_us > *first_us) else {
        bail!("the camera delivers no pictures");
    };
    Ok((
        (count - 1) as f32 / (last_us - first_us) as f32 * 1e6,
        brightness / count as f32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compressed_picture_of_a_webcam_is_read() {
        // Red beside blue, 64 × 32 pixels, without the tables that files have.
        let jpeg = include_bytes!("../tests/webcam.jpg");
        let mut picture = Rgb::new(64, 32);
        decode_jpeg(jpeg, &mut picture).unwrap();
        for (i, [r, g, b, _]) in picture.pixels.iter().enumerate() {
            let red = i % 64 < 32;
            let (strong, weak) = if red { (r, b) } else { (b, r) };
            // The colours mix where they meet.
            assert!(
                (30..34).contains(&(i % 64)) || (*strong > 240 && *weak < 15 && *g < 15),
                "{i}: {r} {g} {b}"
            );
        }

        assert!(
            decode_jpeg(&jpeg[..100], &mut picture).is_none(),
            "only the beginning of a picture"
        );
        assert!(decode_jpeg(b"", &mut picture).is_none());
        assert!(
            decode_jpeg(jpeg, &mut Rgb::new(32, 64)).is_none(),
            "a picture of another size"
        );
    }
}
