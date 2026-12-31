//! Clipboard pipe I/O and codecs. All of this runs on workers, including PNG encoding.

use std::{
    fs::File,
    io::{self, Cursor, Read, Write},
    sync::Arc,
    time::{Duration, Instant},
};

use handos_model::{command::Clip, item::ImageData};
use handos_platform::{PlatformError, SystemReply};
use image::{ImageDecoder, ImageFormat, ImageReader};
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
};

use crate::wayland_error;

const LIMIT: usize = 64 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);
pub(super) const TEXT: &[&str] = &["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
pub(super) const PNG: &str = "image/png";
const JPEG: &str = "image/jpeg";

pub(super) fn types() -> impl Iterator<Item = &'static str> {
    TEXT.iter().copied().chain([PNG, JPEG])
}

// Never sleep in read or write, even if the other client disappears halfway through a
// transfer. A single deadline applies across all partial reads or writes.
fn transfer(
    mut file: File,
    flags: PollFlags,
    mut step: impl FnMut(&mut File) -> io::Result<bool>,
) -> io::Result<()> {
    let end = Instant::now() + TIMEOUT;
    fcntl_setfl(&file, fcntl_getfl(&file)? | OFlags::NONBLOCK)?;
    loop {
        let left = end
            .checked_duration_since(Instant::now())
            .ok_or(io::ErrorKind::TimedOut)?;
        let timeout = left.try_into().map_err(|_| io::ErrorKind::InvalidInput)?;
        match poll(&mut [PollFd::new(&file, flags)], Some(&timeout)) {
            Ok(0) => return Err(io::ErrorKind::TimedOut.into()),
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => (),
        }
        match step(&mut file) {
            Ok(true) => return Ok(()),
            Ok(false) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            Err(e) => return Err(e),
        }
    }
}

pub(super) fn receive(file: File, mime: &str) -> Result<SystemReply, PlatformError> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 16384];
    transfer(file, PollFlags::IN, |file| {
        let n = file.read(&mut chunk)?;
        if bytes.len() + n > LIMIT {
            return Err(io::Error::other("clipboard exceeds 64 MiB"));
        }
        bytes.extend_from_slice(&chunk[..n]);
        Ok(n == 0)
    })
    .map_err(wayland_error)?;
    let clip = match mime {
        PNG | JPEG => {
            let format = if mime == PNG {
                ImageFormat::Png
            } else {
                ImageFormat::Jpeg
            };
            let reader = ImageReader::with_format(Cursor::new(bytes), format);
            let decoder = reader
                .into_decoder()
                .map_err(|_| wayland_error("invalid clipboard image"))?;
            let (w, h) = decoder.dimensions();
            if w == 0 || h == 0 || u64::from(w) * u64::from(h) > ImageData::MAX_PIXELS {
                return Err(wayland_error("invalid clipboard dimensions"));
            }
            let rgba = image::DynamicImage::from_decoder(decoder)
                .map_err(|_| wayland_error("invalid clipboard image"))?
                .into_rgba8();
            let image = ImageData::new(w, h, rgba.into_raw())
                .ok_or_else(|| wayland_error("invalid clipboard pixels"))?;
            Clip::Image(Arc::new(image))
        }
        _ => Clip::Text(
            String::from_utf8(bytes).map_err(|_| wayland_error("clipboard is not UTF-8"))?,
        ),
    };
    Ok(SystemReply::Clipboard(Some(clip)))
}

pub(super) fn send(file: File, clip: &Clip, mime: &str) -> io::Result<()> {
    let mut png = Vec::new();
    let mut remaining = match clip {
        Clip::Text(text) if TEXT.contains(&mime) => text.as_bytes(),
        Clip::Image(image) if mime == PNG => {
            use image::{
                ImageEncoder,
                codecs::png::{CompressionType, FilterType, PngEncoder},
            };
            let pixels = u64::from(image.width) * u64::from(image.height);
            if pixels == 0
                || pixels > ImageData::MAX_PIXELS
                || pixels * 4 != image.rgba.len() as u64
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::NoFilter)
                .write_image(
                    &image.rgba,
                    image.width,
                    image.height,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(io::Error::other)?;
            png.as_slice()
        }
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    if remaining.is_empty() {
        return Ok(());
    }
    transfer(file, PollFlags::OUT, |file| {
        let written = file.write(remaining)?;
        if written == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        remaining = &remaining[written..];
        Ok(remaining.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8], mime: &str) -> Result<SystemReply, PlatformError> {
        let (reader, writer) = rustix::pipe::pipe().unwrap();
        File::from(writer).write_all(bytes).unwrap();
        receive(reader.into(), mime)
    }

    #[test]
    fn a_jpeg_offer_becomes_opaque_rgba() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(&[255, 255, 255], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        let SystemReply::Clipboard(Some(Clip::Image(image))) = read(&bytes, JPEG).unwrap() else {
            panic!()
        };
        assert_eq!((image.width, image.height), (1, 1));
        assert_eq!(image.rgba[3], 255);
    }

    #[test]
    fn malformed_data_does_not_leak_into_errors() {
        for mime in [PNG, JPEG, TEXT[0]] {
            let error = read(b"private\xff", mime).unwrap_err();
            assert!(!error.to_string().contains("private"));
        }
    }

    #[test]
    fn a_source_that_never_writes_times_out() {
        let (reader, _writer) = rustix::pipe::pipe().unwrap();
        let start = Instant::now();
        assert!(receive(reader.into(), TEXT[0]).is_err());
        assert!(start.elapsed() < Duration::from_secs(4));
    }
}
