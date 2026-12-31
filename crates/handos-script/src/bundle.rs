//! The source files a generation is made of, read once from disk. Loading, checking and rolling
//! back all work from this copy, so a file that changes meanwhile changes nothing.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::caps::Grants;

/// The name of the user's own scripts, which every capability is granted to.
pub const USER: &str = "init";
const EXTENSION: &str = "luau";
const MODULES: &str = "modules";
/// No script is this large; a wrong path (`handos apply ~/Downloads/big.bin`) might be.
const MAX_FILE: u64 = 4 << 20;

#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    #[error("cannot read {path}: {source}", path = .path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("{} is larger than 4 MiB; is it really a script?", .0.display())]
    TooLarge(PathBuf),
    #[error("{} is not UTF-8 text", .0.display())]
    NotText(PathBuf),
    #[error("there is no script at {}", .0.display())]
    Missing(PathBuf),
    #[error("cannot read the saved generation: {0}")]
    Saved(#[from] serde_json::Error),
}

/// One package: its own environment, its own `handos` table, its own grants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    /// Where pictures and other assets are looked up.
    pub root: PathBuf,
    /// The key in `files` that runs first.
    pub entry: String,
    /// Source text by path relative to `root`, with `/` between the parts.
    pub files: BTreeMap<String, String>,
    pub grants: Grants,
}

impl Package {
    /// Reads the entry script and `modules/` next to it. `path` is the script or the directory that
    /// holds an `init.luau`.
    pub fn read(name: &str, path: &Path, grants: Grants) -> Result<Self, BundleError> {
        let script = if path.is_dir() {
            path.join("init.luau")
        } else {
            path.to_path_buf()
        };
        if !script.is_file() {
            return Err(BundleError::Missing(script));
        }
        let parent = script.parent().filter(|p| !p.as_os_str().is_empty());
        let root = parent.unwrap_or(Path::new(".")).to_path_buf();
        let entry = script
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut files = BTreeMap::from([(entry.clone(), read(&script)?)]);
        collect(&root.join(MODULES), MODULES, 0, &mut files)?;
        Ok(Self {
            name: name.to_owned(),
            root,
            entry,
            files,
            grants,
        })
    }

    /// A package held in memory: the built-in defaults, tests, `handos eval`.
    pub fn from_source(name: &str, source: &str, grants: Grants) -> Self {
        Self {
            name: name.to_owned(),
            root: PathBuf::from("."),
            entry: "init.luau".to_owned(),
            files: BTreeMap::from([("init.luau".to_owned(), source.to_owned())]),
            grants,
        }
    }

    pub fn with_module(mut self, name: &str, source: &str) -> Self {
        self.files
            .insert(format!("{MODULES}/{name}.{EXTENSION}"), source.to_owned());
        self
    }

    /// The file `require(name)` means, if the package has it. Names are plain relative paths, so a
    /// script cannot reach outside its own `modules/`.
    pub fn module(&self, name: &str) -> Option<(&str, &str)> {
        let plain = Path::new(name)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        if !plain || name.is_empty() {
            return None;
        }
        self.files
            .get_key_value(&format!("{MODULES}/{name}.{EXTENSION}"))
            .map(|(path, source)| (path.as_str(), source.as_str()))
    }

    /// How a file of this package is called in errors: `init.luau`, or `voice-notes/init.luau`.
    pub fn chunk_name(&self, file: &str) -> String {
        if self.name == USER {
            file.to_owned()
        } else {
            format!("{}/{file}", self.name)
        }
    }
}

/// Everything one generation loads, in this order; the user's own scripts come last.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bundle {
    pub packages: Vec<Package>,
}

impl Bundle {
    pub fn of(package: Package) -> Self {
        Self {
            packages: vec![package],
        }
    }

    /// The user's own script from a string, with every capability.
    pub fn from_source(source: &str) -> Self {
        Self::of(Package::from_source(USER, source, Grants::everything()))
    }

    pub fn to_json(&self) -> Result<String, BundleError> {
        Ok(serde_json::to_string(self)?)
    }

    pub fn from_json(text: &str) -> Result<Self, BundleError> {
        Ok(serde_json::from_str(text)?)
    }
}

fn read(path: &Path) -> Result<String, BundleError> {
    let failed = |source| BundleError::Read {
        path: path.to_path_buf(),
        source,
    };
    if fs::metadata(path).map_err(failed)?.len() > MAX_FILE {
        return Err(BundleError::TooLarge(path.to_path_buf()));
    }
    String::from_utf8(fs::read(path).map_err(failed)?)
        .map_err(|_| BundleError::NotText(path.to_path_buf()))
}

/// Reads the `.luau` files below `dir`. Links that lead out of the package are not followed.
fn collect(
    dir: &Path,
    prefix: &str,
    depth: usize,
    files: &mut BTreeMap<String, String>,
) -> Result<(), BundleError> {
    const MAX_DEPTH: usize = 8;
    if depth > MAX_DEPTH || !dir.is_dir() {
        return Ok(());
    }
    let failed = |source| BundleError::Read {
        path: dir.to_path_buf(),
        source,
    };
    for entry in fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let path = entry.path();
        if entry.file_type().map_err(failed)?.is_symlink() && !stays_inside(dir, &path) {
            tracing::warn!(
                "not following {}: it leads out of the package",
                path.display()
            );
            continue;
        }
        let name = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        if path.is_dir() {
            collect(&path, &name, depth + 1, files)?;
        } else if path.extension().is_some_and(|e| e == EXTENSION) {
            files.insert(name, read(&path)?);
        }
    }
    Ok(())
}

fn stays_inside(dir: &Path, link: &Path) -> bool {
    match (dir.canonicalize(), link.canonicalize()) {
        (Ok(dir), Ok(target)) => target.starts_with(dir),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_is_its_entry_and_its_modules() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("init.luau"), "return 1").unwrap();
        fs::write(dir.path().join("notes.txt"), "not a script").unwrap();
        fs::create_dir_all(dir.path().join("modules/ui")).unwrap();
        fs::write(dir.path().join("modules/a.luau"), "return 2").unwrap();
        fs::write(dir.path().join("modules/ui/b.luau"), "return 3").unwrap();

        let package = Package::read(USER, dir.path(), Grants::everything()).unwrap();
        let names: Vec<_> = package.files.keys().map(String::as_str).collect();
        assert_eq!(names, ["init.luau", "modules/a.luau", "modules/ui/b.luau"]);
        assert_eq!(
            package.module("ui/b"),
            Some(("modules/ui/b.luau", "return 3"))
        );
        assert_eq!(package.module("../init"), None);
        assert_eq!(package.module("/etc/passwd"), None);
        assert_eq!(package.module(""), None);

        // A single file works too, with the modules beside it.
        let file = dir.path().join("other.luau");
        fs::write(&file, "return 4").unwrap();
        let single = Package::read(USER, &file, Grants::everything()).unwrap();
        assert_eq!(single.entry, "other.luau");
        assert!(single.module("a").is_some());
    }

    #[test]
    fn links_out_of_the_package_are_ignored() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.luau"), "return 'secret'").unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("init.luau"), "").unwrap();
        fs::create_dir(dir.path().join("modules")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.luau"),
            dir.path().join("modules/secret.luau"),
        )
        .unwrap();
        let package = Package::read(USER, dir.path(), Grants::everything()).unwrap();
        assert_eq!(package.module("secret"), None);
    }

    #[test]
    fn a_missing_script_says_where_it_looked() {
        let dir = tempfile::tempdir().unwrap();
        let err = Package::read(USER, dir.path(), Grants::everything()).unwrap_err();
        assert!(err.to_string().ends_with("init.luau"), "{err}");
    }

    #[test]
    fn a_saved_bundle_comes_back_the_same() {
        let bundle = Bundle::of(
            Package::from_source("notes", "x = 1", Grants::only(["audio.record"]))
                .with_module("a", "return 1"),
        );
        let back = Bundle::from_json(&bundle.to_json().unwrap()).unwrap();
        assert_eq!(back, bundle);
    }
}
