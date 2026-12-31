//! One-shot wlr screencopies. The compositor chooses the buffer dimensions and row stride.

use std::{
    fs::File,
    os::{fd::AsFd, unix::fs::FileExt},
    sync::Arc,
    thread,
};

use handos_model::item::ImageData;
use handos_platform::{OutputId, PlatformError, Rect, SystemReply};
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use smithay_client_toolkit::dispatch2::Dispatch2;
use wayland_client::{
    Connection, Proxy, QueueHandle, WEnum,
    globals::GlobalList,
    protocol::{
        wl_buffer::WlBuffer,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{Event, Flags, ZwlrScreencopyFrameV1 as Frame},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1 as Manager,
};

use crate::{Answer, Wayland, input::NoEvents, wayland_error};

pub(crate) struct Capture {
    globals: Option<(Manager, WlShm)>,
    pending: Vec<Request>,
}

struct Request {
    frame: Frame,
    output: OutputId,
    token: u64,
    buffer: Option<(WlBuffer, Pixels)>,
    inverted: bool,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.frame.destroy();
        if let Some((buffer, _)) = &self.buffer {
            buffer.destroy();
        }
    }
}

impl Capture {
    pub(crate) fn bind(globals: &GlobalList, qh: &QueueHandle<Wayland>) -> Self {
        let globals = globals.bind(qh, 1..=3, NoEvents).ok().and_then(|manager| {
            globals
                .bind(qh, 1..=1, NoEvents)
                .ok()
                .map(|shm| (manager, shm))
        });
        Self {
            globals,
            pending: Vec::new(),
        }
    }

    pub(crate) fn cancel(&mut self, id: u64) {
        self.pending.retain(|r| r.token != id);
    }
    pub(crate) fn available(&self) -> bool {
        self.globals.is_some()
    }
}

impl Wayland {
    pub(crate) fn start_capture(
        &mut self,
        token: u64,
        output: OutputId,
        rect: Option<Rect>,
    ) -> Result<(), PlatformError> {
        let (manager, _) = self
            .capture
            .globals
            .as_ref()
            .ok_or(PlatformError::Unsupported("screen capture"))?;
        let out = self
            .outputs
            .iter()
            .find(|o| o.info.id == output)
            .ok_or(PlatformError::UnknownOutput(output))?;
        let frame = if let Some(r) = rect {
            let x = r.x.max(0);
            let y = r.y.max(0);
            let right = r.x.saturating_add(r.width).min(out.info.logical_rect.width);
            let bottom =
                r.y.saturating_add(r.height)
                    .min(out.info.logical_rect.height);
            if right <= x || bottom <= y {
                return Err(wayland_error("empty capture region"));
            }
            manager.capture_output_region(
                0,
                &out.wl,
                x,
                y,
                right - x,
                bottom - y,
                &self.qh,
                FrameData,
            )
        } else {
            manager.capture_output(0, &out.wl, &self.qh, FrameData)
        };
        self.capture.pending.push(Request {
            frame,
            output,
            token,
            buffer: None,
            inverted: false,
        });
        Ok(())
    }

    pub(crate) fn unplug(&mut self, output: OutputId) {
        self.capture.pending.retain(|request| {
            if request.output != output {
                return true;
            }
            self.replies
                .sender
                .send(request.token, Err(PlatformError::UnknownOutput(output)));
            false
        });
    }
}

struct FrameData;
impl Dispatch2<Frame, Wayland> for FrameData {
    fn event(
        &self,
        state: &mut Wayland,
        frame: &Frame,
        event: Event,
        _: &Connection,
        qh: &QueueHandle<Wayland>,
    ) {
        let Some(index) = state.capture.pending.iter().position(|r| &r.frame == frame) else {
            return;
        };
        let request = &mut state.capture.pending[index];
        let Some((_, shm)) = &state.capture.globals else {
            return;
        };
        let token = request.token;
        let result = match event {
            Event::Buffer {
                format: WEnum::Value(format),
                width,
                height,
                stride,
            } if request.buffer.is_none() => {
                match Pixels::allocate(shm, qh, format, width, height, stride) {
                    Ok((buffer, pixels)) => {
                        if frame.version() < 3 {
                            frame.copy(&buffer);
                        }
                        request.buffer = Some((buffer, pixels));
                        return;
                    }
                    Err(e) => Err(e),
                }
            }
            Event::Buffer { .. } => Err(PlatformError::Unsupported("capture buffer format")),
            Event::BufferDone => {
                if let Some((buffer, _)) = &request.buffer {
                    frame.copy(buffer);
                    return;
                }
                Err(PlatformError::Unsupported("shared memory capture"))
            }
            Event::Flags { flags } => {
                request.inverted = matches!(flags,WEnum::Value(f) if f.contains(Flags::YInvert));
                return;
            }
            Event::Ready { .. } => {
                let inverted = request.inverted;
                let sender = state.replies.sender.clone();
                let mut request = state.capture.pending.swap_remove(index);
                if let Some((buffer, pixels)) = request.buffer.take() {
                    buffer.destroy();
                    if let Err(e) = thread::Builder::new()
                        .spawn(move || sender.send(token, pixels.decode(inverted)))
                    {
                        state.replies.sender.send(token, Err(wayland_error(e)));
                    }
                } else {
                    state
                        .replies
                        .sender
                        .send(token, Err(wayland_error("missing capture buffer")));
                }
                return;
            }
            Event::Failed => Err(wayland_error("screen capture failed")),
            _ => return,
        };
        state.capture.pending.swap_remove(index);
        state.replies.sender.send(token, result);
    }
}

struct Pixels {
    file: File,
    width: u32,
    height: u32,
    stride: u32,
    channels: Channels,
}

impl Pixels {
    fn allocate(
        shm: &WlShm,
        qh: &QueueHandle<Wayland>,
        format: Format,
        width: u32,
        height: u32,
        stride: u32,
    ) -> Result<(WlBuffer, Self), PlatformError> {
        let channels =
            Channels::new(format).ok_or(PlatformError::Unsupported("capture buffer format"))?;
        let size = u64::from(stride) * u64::from(height);
        if width == 0
            || height == 0
            || u64::from(width) * u64::from(height) > ImageData::MAX_PIXELS
            || stride < width * 4
            || size > 128 * 1024 * 1024
        {
            return Err(wayland_error("invalid capture dimensions"));
        }
        let file = File::from(
            memfd_create(
                "handos-capture",
                MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
            )
            .map_err(wayland_error)?,
        );
        file.set_len(size).map_err(wayland_error)?;
        fcntl_add_seals(&file, SealFlags::SHRINK | SealFlags::GROW).map_err(wayland_error)?;
        let pool = shm.create_pool(file.as_fd(), size as i32, qh, NoEvents);
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            format,
            qh,
            NoEvents,
        );
        pool.destroy();
        Ok((
            buffer,
            Self {
                file,
                width,
                height,
                stride,
                channels,
            },
        ))
    }

    fn decode(self, inverted: bool) -> Answer {
        let row_size = self.width as usize * 4;
        let mut rgba = vec![0; row_size * self.height as usize];
        for (i, row) in rgba.chunks_exact_mut(row_size).enumerate() {
            let y = if inverted {
                self.height as usize - 1 - i
            } else {
                i
            };
            self.file
                .read_exact_at(row, y as u64 * u64::from(self.stride))
                .map_err(wayland_error)?;
            for pixel in row.as_chunks_mut::<4>().0 {
                *pixel = self.channels.rgba(u32::from_le_bytes(*pixel));
            }
        }
        let image = ImageData::new(self.width, self.height, rgba)
            .ok_or_else(|| wayland_error("invalid capture pixels"))?;
        Ok(SystemReply::Capture(Arc::new(image)))
    }
}

struct Channels {
    red_low: bool,
    bits: u32,
}

impl Channels {
    fn new(format: Format) -> Option<Self> {
        use Format::*;
        let (red_low, bits) = match format {
            Argb8888 | Xrgb8888 => (false, 8),
            Abgr8888 | Xbgr8888 => (true, 8),
            Argb2101010 | Xrgb2101010 => (false, 10),
            Abgr2101010 | Xbgr2101010 => (true, 10),
            _ => return None,
        };
        Some(Self { red_low, bits })
    }

    fn rgba(&self, word: u32) -> [u8; 4] {
        let channel = |i: u32| (word >> (self.bits * i + self.bits - 8)) as u8;
        if self.red_low {
            [channel(0), channel(1), channel(2), 255]
        } else {
            [channel(2), channel(1), channel(0), 255]
        }
    }
}

no_events!(Manager, WlShm, WlShmPool, WlBuffer);

#[cfg(test)]
mod tests {
    use super::*;
    use Format::*;

    #[test]
    fn all_eight_formats_give_opaque_rgba() {
        for (formats, word) in [
            ([Argb8888, Xrgb8888], 0x00ff8001),
            ([Abgr8888, Xbgr8888], 0x000180ff),
            ([Argb2101010, Xrgb2101010], (1023 << 20) | (512 << 10) | 4),
            ([Abgr2101010, Xbgr2101010], (4 << 20) | (512 << 10) | 1023),
        ] {
            for format in formats {
                assert_eq!(
                    Channels::new(format).unwrap().rgba(word),
                    [255, 128, 1, 255]
                );
            }
        }
        assert!(Channels::new(Rgb565).is_none());
    }
}
