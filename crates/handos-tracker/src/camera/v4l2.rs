//! What handOs needs of the kernel's interface for cameras, as `linux/videodev2.h` has it.
#![allow(
    unsafe_code,
    reason = "the kernel writes its answers into these structures and shares the memory of its pictures"
)]

use std::{fs::File, io, os::fd::AsRawFd, ptr::NonNull, slice};

pub const YUYV: u32 = u32::from_le_bytes(*b"YUYV");
pub const MJPG: u32 = u32::from_le_bytes(*b"MJPG");

pub const VIDEO_CAPTURE: u32 = 1;
pub const STREAMING: u32 = 0x0400_0000;
const DEVICE_CAPS: u32 = 0x8000_0000;

/// Pictures come from the camera, in memory that the kernel provides.
const CAPTURE: u32 = 1;
const MMAP: u32 = 1;

const DAMAGED: u32 = 0x40;
const CLOCK: u32 = 0xe000;
const MONOTONIC: u32 = 0x2000;

const DISCRETE: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Capability {
    names: [[u8; 16]; 5],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

/// How the pictures of a camera lie in memory.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Format {
    kind: u32,
    _align: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: u32,
    field: u32,
    /// The length of a row in bytes.
    pub stride: u32,
    pub size: u32,
    more: [u64; 22],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rate {
    kind: u32,
    capability: u32,
    mode: u32,
    /// Seconds from one picture to the next, as a fraction.
    interval: [u32; 2],
    more: [u32; 23],
    rest: [u32; 23],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Interval {
    index: u32,
    pixels: u32,
    width: u32,
    height: u32,
    kind: u32,
    shortest: [u32; 2],
    others: [u32; 4],
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Buffers {
    count: u32,
    kind: u32,
    memory: u32,
    capabilities: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Buffer {
    index: u32,
    kind: u32,
    used: u32,
    flags: u32,
    field: u32,
    taken: [i64; 2],
    timecode: [u32; 4],
    sequence: u32,
    memory: u32,
    offset: u64,
    length: u32,
    reserved: [u32; 2],
}

impl Buffer {
    fn new(index: u32) -> Self {
        Self {
            index,
            kind: CAPTURE,
            memory: MMAP,
            ..Self::default()
        }
    }

    pub fn is_damaged(&self) -> bool {
        self.flags & DAMAGED != 0 || self.used == 0
    }

    /// In microseconds of `CLOCK_MONOTONIC`, if the camera says so.
    pub fn taken_us(&self) -> Option<u64> {
        let [seconds, micros] = self.taken;
        (self.flags & CLOCK == MONOTONIC)
            .then(|| u64::try_from(seconds * 1_000_000 + micros).ok())?
    }
}

const QUERYCAP: libc::Ioctl = libc::_IOR::<Capability>(b'V' as u32, 0);
const S_FMT: libc::Ioctl = libc::_IOWR::<Format>(b'V' as u32, 5);
const REQBUFS: libc::Ioctl = libc::_IOWR::<Buffers>(b'V' as u32, 8);
const QUERYBUF: libc::Ioctl = libc::_IOWR::<Buffer>(b'V' as u32, 9);
const QBUF: libc::Ioctl = libc::_IOWR::<Buffer>(b'V' as u32, 15);
const DQBUF: libc::Ioctl = libc::_IOWR::<Buffer>(b'V' as u32, 17);
const STREAMON: libc::Ioctl = libc::_IOW::<libc::c_int>(b'V' as u32, 18);
const S_PARM: libc::Ioctl = libc::_IOWR::<Rate>(b'V' as u32, 22);
const ENUM_FRAMEINTERVALS: libc::Ioctl = libc::_IOWR::<Interval>(b'V' as u32, 75);

/// Each request has to go with its structure.
fn ask<T>(camera: &File, request: libc::Ioctl, value: &mut T) -> io::Result<()> {
    loop {
        // SAFETY: the request's number has the size of the structure that the kernel reads and writes, and
        // `value` is one.
        if unsafe { libc::ioctl(camera.as_raw_fd(), request, std::ptr::from_mut(value)) } >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// What the device can do.
pub fn capabilities(camera: &File) -> io::Result<u32> {
    let mut answer = Capability::default();
    ask(camera, QUERYCAP, &mut answer)?;
    // All nodes of a device share the first number.
    let own = answer.capabilities & DEVICE_CAPS != 0;
    Ok(if own {
        answer.device_caps
    } else {
        answer.capabilities
    })
}

/// The shortest times between two pictures of this kind and size that the camera offers, in seconds.
pub fn intervals(camera: &File, pixels: u32, width: u32, height: u32) -> Vec<f32> {
    let mut intervals = Vec::new();
    for index in 0..64 {
        let mut answer = Interval {
            index,
            pixels,
            width,
            height,
            ..Interval::default()
        };
        if ask(camera, ENUM_FRAMEINTERVALS, &mut answer).is_err() {
            break;
        }
        intervals.extend(seconds(answer.shortest));
        if answer.kind != DISCRETE {
            break;
        }
    }
    intervals
}

fn seconds([numerator, denominator]: [u32; 2]) -> Option<f32> {
    (numerator != 0 && denominator != 0).then_some(numerator as f32 / denominator as f32)
}

/// Asks for a kind and a size of pictures. The camera answers with what it will deliver.
pub fn set_format(camera: &File, pixels: u32, width: u32, height: u32) -> io::Result<Format> {
    const NONE: u32 = 1;
    let mut format = Format {
        kind: CAPTURE,
        width,
        height,
        pixels,
        field: NONE,
        ..Format::default()
    };
    ask(camera, S_FMT, &mut format)?;
    Ok(format)
}

/// Asks for pictures per second. The camera answers with what it will deliver, if it knows.
pub fn set_rate(camera: &File, fps: f32) -> Option<f32> {
    let interval = [1000, (fps * 1000.0).round() as u32];
    let mut rate = Rate {
        kind: CAPTURE,
        interval,
        ..Rate::default()
    };
    ask(camera, S_PARM, &mut rate).ok()?;
    seconds(rate.interval).map(f32::recip)
}

pub fn queue(camera: &File, buffer: &mut Buffer) -> io::Result<()> {
    ask(camera, QBUF, buffer)
}

/// The next picture, or `WouldBlock`.
pub fn dequeue(camera: &File) -> io::Result<Buffer> {
    let mut buffer = Buffer::new(0);
    ask(camera, DQBUF, &mut buffer)?;
    Ok(buffer)
}

pub fn start(camera: &File) -> io::Result<()> {
    ask(camera, STREAMON, &mut (CAPTURE as libc::c_int))
}

/// Memory that the camera's pictures come in.
pub struct Memory {
    start: NonNull<u8>,
    len: usize,
}

impl Memory {
    /// Lets the camera fill `count` of them in turn.
    pub fn share(camera: &File, count: u32) -> io::Result<Vec<Self>> {
        let mut buffers = Buffers {
            count,
            kind: CAPTURE,
            memory: MMAP,
            ..Buffers::default()
        };
        ask(camera, REQBUFS, &mut buffers)?;
        let mut shared = Vec::new();
        for index in 0..buffers.count {
            let mut buffer = Buffer::new(index);
            ask(camera, QUERYBUF, &mut buffer)?;
            shared.push(Self::map(
                camera,
                buffer.offset & u64::from(u32::MAX),
                buffer.length as usize,
            )?);
            queue(camera, &mut buffer)?;
        }
        Ok(shared)
    }

    fn map(camera: &File, offset: u64, len: usize) -> io::Result<Self> {
        let offset = offset.try_into().map_err(io::Error::other)?;
        // SAFETY: the kernel chooses a free place for memory that only this value knows about.
        let start = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                camera.as_raw_fd(),
                offset,
            )
        };
        if start == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let start = NonNull::new(start.cast()).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Self { start, len })
    }

    /// The picture that `buffer` says is here. The camera writes here again once it is queued.
    pub fn of<'a>(shared: &'a [Self], buffer: &Buffer) -> Option<&'a [u8]> {
        let memory = shared.get(buffer.index as usize)?;
        // SAFETY: the kernel mapped that many bytes, which stay until this is dropped. They are bytes, and
        // the camera does not change them while the buffer is not queued.
        let bytes = unsafe { slice::from_raw_parts(memory.start.as_ptr(), memory.len) };
        bytes.get(..buffer.used as usize)
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: nobody borrows what was mapped with this start and length any more.
        unsafe { libc::munmap(self.start.as_ptr().cast(), self.len) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_have_the_sizes_that_the_kernel_expects() {
        let requests = [
            QUERYCAP,
            S_FMT,
            REQBUFS,
            QUERYBUF,
            QBUF,
            DQBUF,
            STREAMON,
            S_PARM,
            ENUM_FRAMEINTERVALS,
        ];
        let expected = [
            0x8068_5600,
            0xc0d0_5605,
            0xc014_5608,
            0xc058_5609,
            0xc058_560f,
            0xc058_5611,
            0x4004_5612,
            0xc0cc_5616,
            0xc034_564b,
        ];
        assert_eq!(requests, expected.map(|number: u32| number as libc::Ioctl));
        assert_eq!(std::mem::offset_of!(Capability, capabilities), 84);
        assert_eq!(std::mem::offset_of!(Format, stride), 24);
        assert_eq!(std::mem::offset_of!(Rate, interval), 12);
        assert_eq!(std::mem::offset_of!(Interval, shortest), 20);
        assert_eq!(
            [
                std::mem::offset_of!(Buffer, taken),
                std::mem::offset_of!(Buffer, sequence)
            ],
            [24, 56]
        );
        assert_eq!(
            [
                std::mem::offset_of!(Buffer, offset),
                std::mem::offset_of!(Buffer, length)
            ],
            [64, 72]
        );
    }

    #[test]
    fn the_time_of_a_picture_counts_only_on_the_right_clock() {
        let buffer = |flags| Buffer {
            flags,
            taken: [12, 345],
            ..Buffer::new(0)
        };
        assert_eq!(buffer(MONOTONIC).taken_us(), Some(12_000_345));
        assert_eq!(buffer(0x4000).taken_us(), None);
        assert!(buffer(DAMAGED).is_damaged());
    }
}
