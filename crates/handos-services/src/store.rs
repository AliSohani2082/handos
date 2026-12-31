//! The small key-value store every package has: one JSON file each.

use std::{
    collections::HashMap,
    fs::{self, Permissions},
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Mutex,
};

use handos_model::ApiError;
use serde_json::{Map, Value};

use crate::{
    files::{create_private, open_regular, private_dir, random_name},
    sync::lock,
};

const MAX_SIZE: usize = 1024 * 1024;

pub struct Store(Mutex<State>);

struct State {
    dir: PathBuf,
    packages: HashMap<String, Map<String, Value>>,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self(Mutex::new(State {
            dir,
            packages: HashMap::new(),
        }))
    }

    pub fn set_dir(&self, dir: PathBuf) {
        let mut state = lock(&self.0);
        if state.dir != dir {
            *state = State {
                dir,
                packages: HashMap::new(),
            };
        }
    }

    pub fn get(&self, package: &str, key: &str) -> Result<Option<Value>, ApiError> {
        Ok(lock(&self.0).package(package)?.get(key).cloned())
    }

    pub fn set(&self, package: &str, key: &str, value: Option<Value>) -> Result<(), ApiError> {
        let mut state = lock(&self.0);
        let values = state.package(package)?;
        if values.get(key) == value.as_ref() {
            return Ok(());
        }
        let previous = match value {
            Some(value) => values.insert(key.to_owned(), value),
            None => values.remove(key),
        };
        let written = state.write(package);
        // What is in memory must be what is on disk, also after a refusal.
        if written.is_err()
            && let Some(values) = state.packages.get_mut(package)
        {
            match previous {
                Some(previous) => values.insert(key.to_owned(), previous),
                None => values.remove(key),
            };
        }
        written
    }
}

impl State {
    fn package(&mut self, package: &str) -> Result<&mut Map<String, Value>, ApiError> {
        let valid = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        if !(1..=64).contains(&package.len()) || !package.chars().all(valid) {
            return Err(ApiError::invalid(format!(
                "`{package}` is not a valid package name: use up to 64 letters, digits, `-` and `_`"
            )));
        }
        if !self.packages.contains_key(package) {
            let values = self.read(package)?;
            self.packages.insert(package.to_owned(), values);
        }
        Ok(self.packages.entry(package.to_owned()).or_default())
    }

    fn path(&self, package: &str, suffix: &str) -> PathBuf {
        self.dir.join(format!("{package}.json{suffix}"))
    }

    fn read(&self, package: &str) -> Result<Map<String, Value>, ApiError> {
        let path = self.path(package, "");
        let read = || -> io::Result<Vec<u8>> {
            let file = open_regular(&path)?;
            private_dir(&self.dir)?;
            if file.metadata()?.permissions().mode() & 0o777 != 0o600 {
                file.set_permissions(Permissions::from_mode(0o600))?;
            }
            let mut bytes = Vec::new();
            file.take(MAX_SIZE as u64 + 1).read_to_end(&mut bytes)?;
            Ok(bytes)
        };
        let bytes = match read() {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(err) => {
                return Err(ApiError::unsupported(format!(
                    "cannot read the store {}: {err}",
                    path.display()
                )));
            }
        };
        let decoded = if bytes.len() <= MAX_SIZE {
            serde_json::from_slice(&bytes).map_err(|_| "invalid JSON")
        } else {
            Err("larger than 1 MiB")
        };
        match decoded {
            Ok(values) => Ok(values),
            Err(err) => {
                let aside = self.path(package, ".corrupt");
                tracing::warn!(
                    "the store {} is damaged ({err}); it was moved to {} and starts empty",
                    path.display(),
                    aside.display()
                );
                fs::rename(&path, &aside).map_err(|err| {
                    ApiError::unsupported(format!(
                        "the store {} is damaged and cannot be moved aside: {err}",
                        path.display()
                    ))
                })?;
                Ok(Map::new())
            }
        }
    }

    /// Replaces the file in one step, so a crash leaves the old or the new one. It is not synced
    /// to the disk: that can take longer than a script may be held up, and after a power cut a
    /// damaged file is moved aside anyway.
    fn write(&self, package: &str) -> Result<(), ApiError> {
        let bytes = serde_json::to_vec(&self.packages.get(package))
            .map_err(|err| ApiError::invalid(format!("cannot store this value: {err}")))?;
        if bytes.len() > MAX_SIZE {
            return Err(ApiError::invalid(format!(
                "the store of `{package}` would take {} KiB; the limit is {} KiB",
                bytes.len().div_ceil(1024),
                MAX_SIZE / 1024
            )));
        }
        let replace = || {
            private_dir(&self.dir)?;
            let temporary = self.dir.join(format!(".store-{}.tmp", random_name()?));
            let mut file = create_private(&temporary)?;
            let result = file
                .set_permissions(Permissions::from_mode(0o600))
                .and_then(|()| file.write_all(&bytes))
                .and_then(|()| fs::rename(&temporary, self.path(package, "")));
            if result.is_err() {
                let _ = fs::remove_file(temporary);
            }
            result
        };
        replace().map_err(|err| {
            ApiError::unsupported(format!(
                "cannot write the store in {}: {err}",
                self.dir.display()
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use handos_model::Code;
    use serde_json::json;

    use super::*;

    fn mode(path: &std::path::Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn values_survive_a_restart_in_private_files() {
        let dir = tempfile::tempdir().unwrap();
        let place = dir.path().join("state/store");
        let store = Store::new(place.clone());
        assert_eq!(store.get("notes", "n").unwrap(), None);
        store
            .set("notes", "n", Some(json!({"a": [1, null]})))
            .unwrap();
        store.set("other", "n", Some(json!(2))).unwrap();
        assert_eq!(mode(&place), 0o700);
        assert_eq!(mode(&place.join("notes.json")), 0o600);

        let store = Store::new(place.clone());
        assert_eq!(
            store.get("notes", "n").unwrap(),
            Some(json!({"a": [1, null]}))
        );
        store.set("notes", "n", None).unwrap();
        assert_eq!(Store::new(place).get("notes", "n").unwrap(), None);
    }

    #[test]
    fn a_value_over_the_limit_is_refused_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().into());
        store.set("p", "k", Some(json!("old"))).unwrap();
        for key in ["k", "new"] {
            let err = store
                .set("p", key, Some(json!("x".repeat(MAX_SIZE))))
                .unwrap_err();
            assert_eq!(err.code, Code::InvalidArgument);
        }
        assert_eq!(store.get("p", "k").unwrap(), Some(json!("old")));
        assert_eq!(store.get("p", "new").unwrap(), None);
        let again = Store::new(dir.path().into());
        assert_eq!(again.get("p", "k").unwrap(), Some(json!("old")));
    }

    #[test]
    fn a_failed_rename_keeps_the_cached_value_and_removes_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().into());
        store.set("p", "n", Some(json!(1))).unwrap();
        let path = dir.path().join("p.json");
        let saved = dir.path().join("saved");
        fs::rename(&path, &saved).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(store.set("p", "n", Some(json!(2))).is_err());
        assert_eq!(store.get("p", "n").unwrap(), Some(json!(1)));
        assert_eq!(fs::read(&saved).unwrap(), br#"{"n":1}"#);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn names_that_could_leave_the_directory_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().into());
        for name in ["", "..", "a/b", "a.b", "ä", &"x".repeat(65)] {
            let err = store.set(name, "k", Some(json!(1))).unwrap_err();
            assert_eq!(err.code, Code::InvalidArgument, "{name}");
        }
        store.set(&"x".repeat(64), "k", Some(json!(1))).unwrap();
    }

    #[test]
    fn a_damaged_file_is_moved_aside_and_the_store_works_again() {
        let dir = tempfile::tempdir().unwrap();
        for text in ["{\"k\": ", "[1]"] {
            fs::write(dir.path().join("p.json"), text).unwrap();
            let store = Store::new(dir.path().into());
            assert_eq!(store.get("p", "k").unwrap(), None);
            store.set("p", "k", Some(json!(1))).unwrap();
            let kept = fs::read_to_string(dir.path().join("p.json.corrupt")).unwrap();
            assert_eq!(kept, text);
        }
    }
}
