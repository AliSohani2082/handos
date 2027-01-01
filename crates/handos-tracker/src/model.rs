//! The file with the two networks, which Google publishes for MediaPipe.

use std::{
    env, fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

const ADDRESS: &str = "https://storage.googleapis.com/mediapipe-models/hand_landmarker/\
                       hand_landmarker/float16/latest/hand_landmarker.task";
const CHECKSUM: &str = "fbc2a30080c3c557093b5ddfc334698132eb341044ccee322ccf8bcf3607cde1";
/// More than enough for it, in bytes.
const LARGEST: u64 = 64 << 20;

/// Where the file lies. `handos doctor` and the Python tracker look there too.
fn path() -> Result<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    };
    let data = absolute("XDG_DATA_HOME")
        .or_else(|| Some(absolute("HOME")?.join(".local/share")))
        .context("set HOME to say where the model belongs")?;
    Ok(data.join("handos/models/hand_landmarker.task"))
}

/// The model. Without the file it is downloaded first.
pub fn read() -> Result<Vec<u8>> {
    let path = path()?;
    if path.exists() {
        let file = fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
        ensure!(
            is_genuine(&file),
            "{} is not the model that handOs was made for; delete it to download it again",
            path.display()
        );
        return Ok(file);
    }
    let file = download().with_context(|| format!("cannot download the model from {ADDRESS}"))?;
    save(&path, &file).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(file)
}

fn is_genuine(file: &[u8]) -> bool {
    let sum = Sha256::digest(file);
    CHECKSUM.len() == 2 * sum.len()
        && sum
            .iter()
            .zip(CHECKSUM.as_bytes().chunks(2))
            .all(|(byte, hex)| {
                std::str::from_utf8(hex).is_ok_and(|hex| u8::from_str_radix(hex, 16) == Ok(*byte))
            })
}

fn download() -> Result<Vec<u8>> {
    let answer = ureq::get(ADDRESS)
        .config()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_recv_body(Some(Duration::from_secs(600)))
        .build()
        .call()?;
    let mut file = Vec::new();
    answer
        .into_body()
        .into_reader()
        .take(LARGEST)
        .read_to_end(&mut file)?;
    ensure!(
        is_genuine(&file),
        "it is not the model that handOs was made for"
    );
    Ok(file)
}

fn save(path: &Path, file: &[u8]) -> Result<()> {
    let folder = path.parent().context("it has no folder")?;
    fs::create_dir_all(folder)?;
    let mut part = tempfile::NamedTempFile::new_in(folder)?;
    part.write_all(file)?;
    part.persist(path)?;
    Ok(())
}

/// A file within a zip archive that has it as it is, without compression.
pub fn entry<'a>(zip: &'a [u8], name: &str) -> Result<&'a [u8]> {
    find(zip, name).with_context(|| format!("the model has no {name}"))
}

fn find<'a>(zip: &'a [u8], name: &str) -> Option<&'a [u8]> {
    let half = |at: usize| {
        Some(usize::from(u16::from_le_bytes(
            *zip.get(at..)?.first_chunk()?,
        )))
    };
    let word = |at: usize| Some(u32::from_le_bytes(*zip.get(at..)?.first_chunk()?) as usize);
    // The list of files is at the end, and behind it a note where it begins.
    let note = zip.windows(4).rposition(|four| four == b"PK\x05\x06")?;
    let mut at = word(note + 16)?;
    for _ in 0..half(note + 10)? {
        let named = half(at + 28)?;
        let compressed = half(at + 10)? != 0;
        if !compressed && zip.get(at + 46..)?.get(..named)? == name.as_bytes() {
            let start = word(at + 42)?;
            return zip
                .get(start + 30 + half(start + 26)? + half(start + 28)?..)?
                .get(..word(at + 20)?);
        }
        at += 46 + named + half(at + 30)? + half(at + 32)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Python's `zipfile` writes it.
    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut zip, mut list) = (Vec::new(), Vec::new());
        for (name, file) in files {
            let (start, len) = (zip.len() as u32, file.len() as u32);
            let named = name.len() as u16;
            zip.extend(b"PK\x03\x04");
            zip.extend([0; 14]);
            zip.extend([len.to_le_bytes(), len.to_le_bytes()].concat());
            zip.extend([named.to_le_bytes(), 3_u16.to_le_bytes()].concat());
            zip.extend([name.as_bytes(), b"???", file].concat());
            list.extend(b"PK\x01\x02");
            list.extend([0; 16]);
            list.extend([len.to_le_bytes(), len.to_le_bytes()].concat());
            list.extend(named.to_le_bytes());
            list.extend([0; 12]);
            list.extend(start.to_le_bytes());
            list.extend(name.as_bytes());
        }
        let start = zip.len() as u32;
        zip.extend(list);
        zip.extend(b"PK\x05\x06\0\0\0\0\0\0");
        zip.extend((files.len() as u16).to_le_bytes());
        zip.extend([0; 4]);
        zip.extend(start.to_le_bytes());
        zip.extend([0; 2]);
        zip
    }

    #[test]
    fn a_file_is_found_in_the_model() {
        let zip = zip(&[
            ("first", b"one"),
            ("second", b"two and more"),
            ("empty", b""),
        ]);
        assert_eq!(entry(&zip, "second").unwrap(), b"two and more");
        assert_eq!(entry(&zip, "empty").unwrap(), b"");
        assert!(entry(&zip, "third").is_err());
    }

    #[test]
    fn a_damaged_model_is_an_error() {
        let zip = zip(&[("first", b"one"), ("second", b"two")]);
        for len in 0..zip.len() {
            let _ = entry(&zip[..len], "second");
            let mut changed = zip.clone();
            changed[len] ^= 0xff;
            let _ = entry(&changed, "second");
        }
        assert!(entry(&zip[..zip.len() - 20], "second").is_err());
    }

    #[test]
    fn only_the_model_that_was_tried_is_used() {
        assert!(!is_genuine(b"something else"));
    }
}
