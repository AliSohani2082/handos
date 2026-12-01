//! Where handOs keeps its files (CLI spec): XDG base directories with the usual fallbacks.

use std::{
    env,
    ffi::OsString,
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
};

/// Replaces `path` with `contents` atomically, creating its directory: writes a sibling
/// `<path>.tmp`, syncs it, renames it over `path`, then syncs the directory, so a crash leaves
/// either the old file or the new one, never a truncated one.
pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
    if let Some(dir) = dir {
        fs::create_dir_all(dir)?;
    }
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    let mut file = fs::File::create(&tmp)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)?;
    fs::File::open(dir.unwrap_or(Path::new(".")))?.sync_all()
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
