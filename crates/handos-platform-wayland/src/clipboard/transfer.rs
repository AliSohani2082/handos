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

use super::{Content, Format, Unread};
use crate::wayland_error;

const LIMIT: usize = 64 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);
/// For all formats together: a paste waits for them.
const KEEP: Duration = Duration::from_millis(700);
/// For each one after that, which is enough if it is already there.
const LAST_LOOK: Duration = Duration::from_millis(2);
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
    end: Instant,
    mut step: impl FnMut(&mut File) -> io::Result<bool>,
) -> io::Result<()> {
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

fn read(file: File, end: Instant, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 16384];
    transfer(file, PollFlags::IN, end, |file| {
        let n = file.read(&mut chunk)?;
        if bytes.len() + n > limit {
            return Err(io::Error::other("clipboard exceeds 64 MiB"));
        }
        bytes.extend_from_slice(&chunk[..n]);
        Ok(n == 0)
    })?;
    Ok(bytes)
}

/// All the formats that arrive in time. One that fails does not take the others with it.
pub(super) fn keep(unread: Vec<Unread>) -> Vec<Format> {
    let end = Instant::now() + KEEP;
    let mut left = LIMIT;
    let mut kept = Vec::new();
    for (mime, file) in unread {
        let end = end.max(Instant::now() + LAST_LOOK);
        if let Ok(bytes) = read(file, end, left) {
            left -= bytes.len();
            kept.push((mime, bytes));
        }
    }
    kept
}

pub(super) fn receive(file: File, mime: &str) -> Result<SystemReply, PlatformError> {
    let bytes = read(file, Instant::now() + TIMEOUT, LIMIT).map_err(wayland_error)?;
    decode(&bytes, mime)
}

pub(super) fn decode(bytes: &[u8], mime: &str) -> Result<SystemReply, PlatformError> {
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
            str::from_utf8(bytes)
                .map_err(|_| wayland_error("clipboard is not UTF-8"))?
                .to_owned(),
        ),
    };
    Ok(SystemReply::Clipboard(Some(clip)))
}

pub(super) fn send(file: File, content: &Content, mime: &str) -> io::Result<()> {
    let mut png = Vec::new();
    let mut remaining = match content {
        Content::Kept(formats) => formats
            .iter()
            .find_map(|(name, bytes)| (name == mime).then_some(bytes.as_slice()))
            .ok_or(io::ErrorKind::InvalidInput)?,
        Content::Own(Clip::Text(text)) if TEXT.contains(&mime) => text.as_bytes(),
        Content::Own(Clip::Image(image)) if mime == PNG => {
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
    transfer(file, PollFlags::OUT, Instant::now() + TIMEOUT, |file| {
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

    fn pipe_of(bytes: &[u8]) -> File {
        let (reader, writer) = rustix::pipe::pipe().unwrap();
        File::from(writer).write_all(bytes).unwrap();
        reader.into()
    }

    #[test]
    fn a_jpeg_offer_becomes_opaque_rgba() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(&[255, 255, 255], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        let SystemReply::Clipboard(Some(Clip::Image(image))) = decode(&bytes, JPEG).unwrap() else {
            panic!()
        };
        assert_eq!((image.width, image.height), (1, 1));
        assert_eq!(image.rgba[3], 255);
    }

    #[test]
    fn malformed_data_does_not_leak_into_errors() {
        for mime in [PNG, JPEG, TEXT[0]] {
            let error = receive(pipe_of(b"private\xff"), mime).unwrap_err();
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

    #[test]
    fn a_format_that_never_comes_does_not_cost_the_others() {
        let (silent, _writer) = rustix::pipe::pipe().unwrap();
        let unread = [
            ("text/html".to_owned(), pipe_of(b"<b>hi</b>")),
            ("text/plain".to_owned(), silent.into()),
            ("text/markdown".to_owned(), pipe_of(b"**hi**")),
        ];
        let start = Instant::now();
        let kept = keep(unread.into());
        let expected = [
            ("text/html".to_owned(), b"<b>hi</b>".to_vec()),
            ("text/markdown".to_owned(), b"**hi**".to_vec()),
        ];
        assert_eq!(kept, expected);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
