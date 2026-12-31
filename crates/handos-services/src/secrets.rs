//! Named secrets from `secrets.yaml` and the environment.
//!
//! Neither a value nor a piece of the file ever goes into a message or the log.

use std::{
    collections::BTreeMap,
    fs::Metadata,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::Mutex,
};

use handos_model::ApiError;

use crate::{files::open_regular, sync::lock};

pub const ENV_PREFIX: &str = "HANDOS_SECRET_";

pub struct Secrets(Mutex<State>);

struct State {
    path: PathBuf,
    /// What the file held when it looked like this.
    read: Option<(Stamp, BTreeMap<String, String>)>,
}

/// Tells whether a file was changed or replaced.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    inode: u64,
    len: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            inode: meta.ino(),
            len: meta.len(),
            changed: (meta.ctime(), meta.ctime_nsec()),
            modified: (meta.mtime(), meta.mtime_nsec()),
        }
    }
}

impl Secrets {
    pub fn new(path: PathBuf) -> Self {
        Self(Mutex::new(State { path, read: None }))
    }

    pub fn set_path(&self, path: PathBuf) {
        let mut state = lock(&self.0);
        if state.path != path {
            *state = State { path, read: None };
        }
    }

    pub fn get(&self, name: &str) -> Result<Option<String>, ApiError> {
        if let Some(value) = from_env(name) {
            return Ok(Some(value));
        }
        let mut state = lock(&self.0);
        state.refresh()?;
        Ok(state
            .read
            .as_ref()
            .and_then(|(_, secrets)| secrets.get(name).cloned()))
    }
}

fn from_env(name: &str) -> Option<String> {
    let plain: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    std::env::var(format!("{ENV_PREFIX}{plain}")).ok()
}

impl State {
    fn refresh(&mut self) -> Result<(), ApiError> {
        let path = self.path.display();
        let failed =
            |err: io::Error| ApiError::unsupported(format!("cannot read {path}: {}", err.kind()));
        let file = match open_regular(&self.path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.read = None;
                return Ok(());
            }
            Err(err) => return Err(failed(err)),
        };
        let meta = file.metadata().map_err(failed)?;
        if meta.mode() & 0o077 != 0 {
            self.read = None;
            return Err(ApiError::unsupported(format!(
                "{path} is not used because other users can read it; run `chmod 600 {path}`"
            )));
        }
        let stamp = Stamp::from(&meta);
        if self.read.as_ref().is_some_and(|(read, _)| *read == stamp) {
            return Ok(());
        }
        self.read = None;
        let mut text = String::new();
        const LIMIT: u64 = 1024 * 1024;
        file.take(LIMIT + 1)
            .read_to_string(&mut text)
            .map_err(failed)?;
        if text.len() as u64 > LIMIT {
            return Err(ApiError::unsupported(format!("{path} exceeds 1 MiB")));
        }
        let secrets = parse(&text).ok_or_else(|| {
            ApiError::unsupported(format!(
                "{path} is not valid: it must hold `NAME: value` lines whose values are strings \
                 (put numbers in quotes)"
            ))
        })?;
        self.read = Some((stamp, secrets));
        Ok(())
    }
}

/// The parser's own message quotes the file, so it is dropped.
fn parse(text: &str) -> Option<BTreeMap<String, String>> {
    let options = serde_saphyr::options! {
        strict_booleans: true,
        reject_unsupported_tags: true,
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
        merge_keys: serde_saphyr::MergeKeyPolicy::Error,
        budget: serde_saphyr::budget! { max_anchors: 0 },
    };
    serde_saphyr::from_str_with_options::<Option<_>>(text, options)
        .ok()
        .map(Option::unwrap_or_default)
}

#[cfg(test)]
mod tests {
    use std::{
        fs::{self, Permissions},
        os::unix::fs::PermissionsExt,
        path::Path,
    };

    use super::*;

    fn write(path: &Path, text: &str, mode: u32) {
        fs::write(path, text).unwrap();
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_secret_is_read_and_read_again_when_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.yaml");
        let secrets = Secrets::new(path.clone());
        assert_eq!(secrets.get("KEY").unwrap(), None, "no file, no secrets");
        write(&path, "KEY: one\n", 0o600);
        assert_eq!(secrets.get("KEY").unwrap().as_deref(), Some("one"));
        assert_eq!(secrets.get("OTHER").unwrap(), None);
        write(&path, "KEY: two\n", 0o600);
        assert_eq!(secrets.get("KEY").unwrap().as_deref(), Some("two"));
        write(&path, "", 0o600);
        assert_eq!(secrets.get("KEY").unwrap(), None);
    }

    #[test]
    fn a_file_others_can_read_is_refused_with_the_remedy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.yaml");
        for mode in [0o644, 0o640, 0o604] {
            write(&path, "KEY: hunter2\n", mode);
            let err = Secrets::new(path.clone()).get("KEY").unwrap_err();
            assert!(err.message.contains("chmod 600"), "{err}");
            assert!(!err.message.contains("hunter2"));
        }
    }

    #[test]
    fn a_broken_file_is_reported_without_quoting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.yaml");
        for text in [
            "KEY: [hunter2\n",
            "- hunter2\n",
            "KEY: {hunter2: 1}\n",
            "hunter2",
        ] {
            write(&path, text, 0o600);
            let err = Secrets::new(path.clone()).get("KEY").unwrap_err();
            assert!(!err.message.contains("hunter2"), "{err}");
        }
    }
}
