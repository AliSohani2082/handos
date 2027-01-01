//! Where handOs keeps its files (CLI spec): XDG base directories with the usual fallbacks.

use std::{
    env,
    ffi::OsString,
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
};

/// The directories used by one project. A custom settings file moves the config directory.
#[derive(Clone, Debug)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
}

impl Paths {
    pub fn for_config(config: &Path) -> io::Result<Self> {
        let absolute = std::path::absolute(config)?;
        let config_dir = absolute.parent().unwrap_or(Path::new("/")).to_owned();
        let missing = |var| io::Error::other(format!("set HOME or {var}"));
        let data_dir = data_dir().ok_or_else(|| missing("XDG_DATA_HOME"))?;
        let state_dir = state_dir().ok_or_else(|| missing("XDG_STATE_HOME"))?;
        let runtime_dir = runtime_dir().unwrap_or_else(|| state_dir.join("run"));
        Ok(Self {
            config_dir,
            data_dir,
            state_dir,
            runtime_dir,
        })
    }
}

/// Syncs 0600 contents in a private sibling file before making them visible in one rename.
pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    write(path, contents, true)
}

/// Like `write_atomic`, with an atomic existence check.
pub fn write_new(path: &Path, contents: &str) -> io::Result<()> {
    write(path, contents, false)
}

fn write(path: &Path, contents: &str, replace: bool) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(contents.as_bytes())?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    fs::File::open(dir)?.sync_all()
}

fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    match env::var_os(var).filter(|v| Path::new(v).is_absolute()) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => home().map(|home| home.join(fallback)),
    }
}

fn home() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// `program` as the shell would find it.
pub fn which(program: &str) -> Option<PathBuf> {
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return is_executable(candidate).then(|| candidate.to_owned());
    }
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `~/.config/handos`: `handos.yaml`.
pub fn config_dir() -> Option<PathBuf> {
    xdg("XDG_CONFIG_HOME", ".config").map(|d| d.join("handos"))
}

/// `~/.local/state/handos`: `calibration.yaml`.
pub fn state_dir() -> Option<PathBuf> {
    xdg("XDG_STATE_HOME", ".local/state").map(|d| d.join("handos"))
}

/// `~/.local/share/handos`: the tracker's model.
pub fn data_dir() -> Option<PathBuf> {
    xdg("XDG_DATA_HOME", ".local/share").map(|d| d.join("handos"))
}

/// `$XDG_RUNTIME_DIR/handos`: the daemon's sockets and lock.
pub fn runtime_dir() -> Option<PathBuf> {
    env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|dir: OsString| PathBuf::from(dir).join("handos"))
}

pub fn calibration_file() -> Option<PathBuf> {
    state_dir().map(|d| d.join("calibration.yaml"))
}

/// `~/.local/state/handos/layout.yaml`: where the monitors are on the desk.
pub fn layout_file() -> Option<PathBuf> {
    state_dir().map(|d| d.join("layout.yaml"))
}

pub fn control_socket() -> Option<PathBuf> {
    runtime_dir().map(|d| d.join("control.sock"))
}

/// The MediaPipe model the tracker downloads, and its pinned SHA-256 (Task A5).
pub fn model_file() -> Option<PathBuf> {
    data_dir().map(|d| d.join("models/hand_landmarker.task"))
}

pub const MODEL_SHA256: &str = "fbc2a30080c3c557093b5ddfc334698132eb341044ccee322ccf8bcf3607cde1";

#[cfg(test)]
mod tests {
    use super::write_atomic;
    use std::fs;

    #[test]
    fn write_atomic_creates_dir_replaces_file_and_leaves_no_temp() -> std::io::Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("nested/handos-calibration.yaml");
        write_atomic(&path, "first")?;
        write_atomic(&path, "second")?;
        assert_eq!(fs::read_to_string(&path)?, "second");
        let names: Vec<_> = fs::read_dir(path.parent().unwrap_or(root.path()))?
            .filter_map(|e| e.ok().map(|e| e.file_name()))
            .collect();
        assert_eq!(names, ["handos-calibration.yaml"]);
        Ok(())
    }
}
