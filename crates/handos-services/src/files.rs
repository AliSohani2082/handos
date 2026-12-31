//! Private files: the directories only the user may enter, and the blobs handed to providers.

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use handos_model::{ApiError, item::ImageData, service::Blob};
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use serde_json::{Value, json};

use crate::wav;

const BLOB_PREFIX: &str = "handos-";

/// Creates `dir` and its parents, and makes sure that no other user can enter it.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(io::Error::other("expected a directory"));
    }
    if meta.permissions().mode() & 0o777 != 0o700 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Opens once and checks the open file. Nonblocking mode keeps a FIFO from stalling the caller.
pub fn open_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::Error::other("expected a regular file"))
    }
}

/// Creates a new private file. The caller owns cleanup as soon as creation succeeds.
pub fn create_private(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Removes the blobs a crashed daemon left behind, and nothing else.
pub fn clean_blobs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_str().is_some_and(is_blob_name)
            && let Err(err) = fs::remove_file(entry.path())
        {
            tracing::warn!("cannot remove {}: {err}", entry.path().display());
        }
    }
}

fn is_blob_name(name: &str) -> bool {
    name.strip_prefix(BLOB_PREFIX)
        .and_then(|rest| rest.split_once('.'))
        .is_some_and(|(id, extension)| {
            id.len() == 32
                && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                && matches!(extension, "wav" | "png")
        })
}

/// The files of one provider call; they are deleted with this value.
#[derive(Default)]
pub struct Blobs {
    paths: Vec<PathBuf>,
}

impl Drop for Blobs {
    fn drop(&mut self) {
        for path in &self.paths {
            if let Err(err) = fs::remove_file(path)
                && err.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!("cannot remove {}: {err}", path.display());
            }
        }
    }
}

impl Blobs {
    /// Writes the blobs that `params` mentions and puts their descriptions in place of the
    /// `{"$blob": n}` markers.
    pub fn place(
        &mut self,
        dir: &Path,
        params: &mut Value,
        blobs: &[Blob],
    ) -> Result<(), ApiError> {
        let mut written = vec![None; blobs.len()];
        self.replace(dir, params, blobs, &mut written)
    }

    fn replace(
        &mut self,
        dir: &Path,
        value: &mut Value,
        blobs: &[Blob],
        written: &mut [Option<Value>],
    ) -> Result<(), ApiError> {
        if let Some(marker) = marker(value) {
            let at = marker
                .as_u64()
                .and_then(|at| usize::try_from(at).ok())
                .filter(|at| *at < blobs.len())
                .ok_or_else(|| ApiError::invalid("the parameters name a blob that is missing"))?;
            let description = match written[at].take() {
                Some(description) => description,
                None => self.write(dir, &blobs[at]).map_err(|err| {
                    ApiError::unsupported(format!("cannot write to {}: {err}", dir.display()))
                })?,
            };
            written[at] = Some(description.clone());
            *value = description;
            return Ok(());
        }
        match value {
            Value::Array(items) => items
                .iter_mut()
                .try_for_each(|item| self.replace(dir, item, blobs, written)),
            Value::Object(fields) => fields
                .values_mut()
                .try_for_each(|field| self.replace(dir, field, blobs, written)),
            _ => Ok(()),
        }
    }

    fn write(&mut self, dir: &Path, blob: &Blob) -> io::Result<Value> {
        private_dir(dir)?;
        let extension = match blob {
            Blob::Audio(_) => "wav",
            Blob::Image(_) => "png",
        };
        let path = dir.join(format!("{BLOB_PREFIX}{}.{extension}", random_name()?));
        let mut file = create_private(&path)?;
        self.paths.push(path.clone());
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("the path is not valid UTF-8"))?;
        match blob {
            Blob::Audio(clip) => {
                file.write_all(&wav::encode(clip.sample_rate, 1, &clip.samples))?;
                Ok(json!({"path": path, "sample_rate": clip.sample_rate}))
            }
            Blob::Image(image) => {
                let pixels = u64::from(image.width) * u64::from(image.height);
                if !(1..=ImageData::MAX_PIXELS).contains(&pixels)
                    || image.rgba.len() as u64 != pixels * 4
                {
                    return Err(io::Error::other("invalid RGBA image dimensions"));
                }
                let mut writer = io::BufWriter::new(file);
                PngEncoder::new_with_quality(
                    &mut writer,
                    CompressionType::Fast,
                    FilterType::Adaptive,
                )
                .write_image(
                    &image.rgba,
                    image.width,
                    image.height,
                    ExtendedColorType::Rgba8,
                )
                .map_err(io::Error::other)?;
                writer.flush()?;
                Ok(json!({"path": path, "width": image.width, "height": image.height}))
            }
        }
    }
}

/// The `n` of an object that is exactly `{"$blob": n}`.
fn marker(value: &Value) -> Option<&Value> {
    let fields = value.as_object()?;
    fields.get("$blob").filter(|_| fields.len() == 1)
}

pub fn random_name() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use handos_model::{Code, item::ImageData, service::AudioClip};

    use super::*;

    fn blobs() -> [Blob; 2] {
        [
            Blob::Audio(Arc::new(AudioClip {
                sample_rate: 16_000,
                samples: vec![0.0, 0.5, -1.0],
            })),
            Blob::Image(Arc::new(
                ImageData::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap(),
            )),
        ]
    }

    #[test]
    fn markers_become_private_files_that_go_away() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("blobs");
        let mut params = json!({
            "audio": {"$blob": 0},
            "list": [{"image": {"$blob": 1}}, {"$blob": 0}],
            "text": {"$blob": 0, "more": 1},
        });
        let mut files = Blobs::default();
        files.place(&dir, &mut params, &blobs()).unwrap();

        assert_eq!(params["audio"]["sample_rate"], 16_000);
        assert_eq!(params["list"][1], params["audio"], "written only once");
        assert_eq!(params["text"], json!({"$blob": 0, "more": 1}));
        assert_eq!(params["list"][0]["image"]["width"], 2);
        assert_eq!(params["list"][0]["image"]["height"], 1);
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let audio = Path::new(params["audio"]["path"].as_str().unwrap()).to_owned();
        let picture = Path::new(params["list"][0]["image"]["path"].as_str().unwrap()).to_owned();
        for path in [&audio, &picture] {
            let mode = fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            assert!(is_blob_name(path.file_name().unwrap().to_str().unwrap()));
        }
        assert_eq!(fs::read(&audio).unwrap().len(), 44 + 6);
        let decoded = image::open(&picture).unwrap().into_rgba8();
        assert_eq!(decoded.into_raw(), [1, 2, 3, 4, 5, 6, 7, 8]);

        drop(files);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn a_blob_that_does_not_exist_is_an_invalid_argument() {
        let dir = tempfile::tempdir().unwrap();
        for marker in [json!(2), json!(-1), json!("0"), json!(null)] {
            let mut params = json!([{"$blob": 0}, {"$blob": marker}]);
            let mut files = Blobs::default();
            let err = files.place(dir.path(), &mut params, &blobs()).unwrap_err();
            assert_eq!(err.code, Code::InvalidArgument);
            drop(files);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_malformed_image_is_refused_and_its_file_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let image = ImageData {
            id: 0,
            width: u32::MAX,
            height: u32::MAX,
            scale: 1.0,
            rgba: Arc::from([0, 0, 0, 255]),
        };
        let mut files = Blobs::default();
        let err = files
            .place(
                dir.path(),
                &mut json!({"$blob": 0}),
                &[Blob::Image(Arc::new(image))],
            )
            .unwrap_err();
        assert!(err.message.contains("invalid RGBA image dimensions"));
        drop(files);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn cleaning_removes_only_what_was_named_here() {
        let dir = tempfile::tempdir().unwrap();
        let mine = format!("handos-{}.wav", random_name().unwrap());
        let others = ["notes.wav", "handos-12.wav", "handos-notes.png", "a1.png"];
        fs::write(dir.path().join(&mine), "x").unwrap();
        for name in others {
            fs::write(dir.path().join(name), "x").unwrap();
        }
        clean_blobs(dir.path());
        assert!(!dir.path().join(&mine).exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), others.len());
    }
}
