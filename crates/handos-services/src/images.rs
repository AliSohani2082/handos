//! Reads PNG and JPEG files, and hands out the same picture again while its file is unchanged.

use std::{
    fs,
    io::BufReader,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

use handos_model::{ApiError, item::ImageData};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

use crate::{files::open_regular, secrets::Stamp, sync::lock};

/// Pictures that are kept although nothing shows them any more.
const KEPT_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;

#[derive(Default)]
pub struct Images(Mutex<Vec<Entry>>);

struct Entry {
    path: PathBuf,
    stamp: Stamp,
    image: Weak<ImageData>,
    kept: Option<Arc<ImageData>>,
}

impl Images {
    pub fn load(&self, path: &Path) -> Result<Arc<ImageData>, ApiError> {
        let failed = |err: &dyn std::fmt::Display| {
            ApiError::invalid(format!("cannot read the image {}: {err}", path.display()))
        };
        let meta = fs::metadata(path).map_err(|err| failed(&err))?;
        if !meta.is_file() {
            return Err(failed(&"it is not a file"));
        }
        let stamp = Stamp::from(&meta);
        let mut entries = lock(&self.0);
        let known = entries
            .iter()
            .position(|entry| entry.path == path)
            .map(|at| entries.remove(at))
            .filter(|entry| entry.stamp == stamp)
            .and_then(|entry| entry.image.upgrade());
        let image = match known {
            Some(image) => image,
            None => Arc::new(decode(path).map_err(|err| failed(&err))?),
        };
        entries.insert(
            0,
            Entry {
                path: path.to_owned(),
                stamp,
                image: Arc::downgrade(&image),
                kept: Some(image.clone()),
            },
        );
        trim(&mut entries);
        Ok(image)
    }
}

/// Lets go of the pictures used longest ago. The one just loaded always stays.
fn trim(entries: &mut Vec<Entry>) {
    let mut bytes = 0;
    for (age, entry) in entries.iter_mut().enumerate() {
        bytes += entry.kept.as_ref().map_or(0, |image| image.rgba.len());
        if age > 0 && bytes > KEPT_BYTES {
            entry.kept = None;
        }
    }
    entries.retain(|entry| entry.image.strong_count() > 0);
    entries.truncate(MAX_ENTRIES);
}

fn decode(path: &Path) -> Result<ImageData, String> {
    let file = open_regular(path).map_err(|err| err.to_string())?;
    let reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|err| err.to_string())?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return Err("it is neither PNG nor JPEG".into());
    }
    let decoder = reader.into_decoder().map_err(|err| err.to_string())?;
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if pixels > ImageData::MAX_PIXELS {
        return Err(format!(
            "{width}×{height} is too large; the limit is {} megapixels",
            ImageData::MAX_PIXELS / 1_000_000
        ));
    }
    let image = DynamicImage::from_decoder(decoder).map_err(|err| err.to_string())?;
    let rgba = image.into_rgba8();
    ImageData::new(width, height, rgba.into_raw()).ok_or_else(|| "it is damaged".into())
}

#[cfg(test)]
mod tests {
    use image::RgbaImage;

    use super::*;

    fn picture(path: &Path, shade: u8) {
        RgbaImage::from_pixel(3, 2, image::Rgba([shade, 0, 0, 128]))
            .save_with_format(path, ImageFormat::Png)
            .unwrap();
    }

    #[test]
    fn an_unchanged_file_gives_the_same_picture_and_a_changed_one_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        picture(&path, 1);
        let images = Images::default();
        let first = images.load(&path).unwrap();
        assert_eq!((first.width, first.height), (3, 2));
        assert_eq!(first.rgba[..4], [1, 0, 0, 128]);
        assert!(Arc::ptr_eq(&first, &images.load(&path).unwrap()));
        picture(&path, 2);
        assert_eq!(images.load(&path).unwrap().rgba[0], 2);
    }

    #[test]
    fn a_jpeg_is_read_whatever_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        image::RgbImage::from_pixel(8, 8, image::Rgb([200, 200, 200]))
            .save_with_format(&path, ImageFormat::Jpeg)
            .unwrap();
        let image = Images::default().load(&path).unwrap();
        assert_eq!((image.width, image.height, image.rgba[3]), (8, 8, 255));
    }

    #[test]
    fn a_huge_picture_is_refused_from_its_header_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        picture(&path, 1);
        // The size is in the header chunk, whose checksum follows it.
        let mut bytes = fs::read(&path).unwrap();
        bytes[16..20].copy_from_slice(&8000_u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&8000_u32.to_be_bytes());
        let crc = crc32(&bytes[12..29]);
        bytes[29..33].copy_from_slice(&crc.to_be_bytes());
        fs::write(&path, bytes).unwrap();
        let err = Images::default().load(&path).unwrap_err();
        assert!(err.message.contains("too large"), "{err}");
    }

    fn crc32(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc: u32, _| {
                (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
            })
        })
    }

    #[test]
    fn what_is_not_a_picture_is_an_error_that_names_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("a.txt");
        fs::write(&text, "hello").unwrap();
        for path in [&text, &dir.path().join("missing.png"), dir.path()] {
            let err = Images::default().load(path).unwrap_err();
            assert!(err.message.contains(&path.display().to_string()), "{err}");
        }
        assert!(Images::default().load(Path::new("/dev/zero")).is_err());
    }
}
