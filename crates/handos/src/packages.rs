//! Packages: their manifests and sources, the Git checkouts they are staged in, and installing,
//! updating and removing them. No code from a repository runs while this happens.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Component, Path, PathBuf},
    process::{Command, Output, Stdio},
};

use handos_script::{Grants, Package, bundle::USER, caps};
use serde::{Deserialize, Serialize};

use crate::{
    paths::{self, Paths},
    settings::{self, ConfigError, PackageSettings, Settings},
    yaml_edit::{self, Edit, Prepared},
};

/// Package manifest compatibility, matching `handos.api`.
const API: u32 = 1;
const MAX_SCRIPT_BYTES: u64 = 4 << 20;
const MAX_MODULE_DEPTH: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("{path}: {source}", path = .path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{0}")]
    Invalid(String),
    #[error("git {action}: {message}")]
    Git {
        action: &'static str,
        message: String,
    },
    #[error("package {package:?} does not request {capability:?}")]
    Grant { package: String, capability: String },
    #[error(transparent)]
    Edit(#[from] yaml_edit::Error),
    /// `handos.yaml` could not be edited, and the package operation needs the edit.
    #[error("{edit}\nThen {then}.")]
    Manual {
        edit: Box<yaml_edit::Error>,
        then: String,
    },
}

impl Error {
    fn io(path: &Path) -> impl FnOnce(io::Error) -> Self + '_ {
        |source| Self::Io {
            path: path.to_owned(),
            source,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub api: u32,
    pub entry: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub gestures: Vec<String>,
}

pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name != USER
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

impl Manifest {
    pub fn load(dir: &Path) -> Result<Self, Error> {
        let root = dir.canonicalize().map_err(Error::io(dir))?;
        let path = root.join("package.yaml");
        let text = read_inside(&root, &path)?;
        // A newer manifest may have keys this version does not know, so ask for its API first.
        #[derive(Deserialize)]
        struct Needs {
            api: u32,
        }
        if let Ok(needs) = settings::parse_yaml::<Needs>(&text, &path)
            && needs.api > API
        {
            return Err(Error::Invalid(format!(
                "{} needs handOs API {}, this handOs supports {API}; upgrade handOs or select an \
                 older package revision",
                path.display(),
                needs.api
            )));
        }
        let manifest: Self = settings::parse_yaml(&text, &path)?;
        if !valid_name(&manifest.name) {
            return Err(Error::Invalid(format!(
                "{}: invalid package name {:?} (use 1–64 lowercase letters, digits or hyphens; init is reserved)",
                path.display(),
                manifest.name
            )));
        }
        if manifest.version.trim().is_empty() {
            return Err(Error::Invalid(format!(
                "{}: version must not be empty",
                path.display()
            )));
        }
        let entry = Path::new(&manifest.entry);
        if !entry
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            || entry.extension().is_none_or(|ext| ext != "luau")
        {
            return Err(Error::Invalid(format!(
                "{}: entry must be a relative .luau path",
                path.display()
            )));
        }
        if let Some(cap) = manifest
            .capabilities
            .iter()
            .find(|cap| !caps::is_known(cap))
        {
            return Err(Error::Invalid(format!(
                "{}: unknown capability {cap:?}",
                path.display()
            )));
        }
        Ok(manifest)
    }

    pub fn installed(name: &str, dir: &Path) -> Result<Self, Error> {
        if !valid_name(name) {
            return Err(Error::Invalid(format!("invalid package name {name:?}")));
        }
        let details = fs::symlink_metadata(dir).map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                Error::Invalid(format!(
                    "package {name:?} is missing from {}; reinstall it with `handos pkg update {name}` or disable it in handos.yaml",
                    dir.display()
                ))
            } else {
                Error::io(dir)(err)
            }
        })?;
        if !details.is_dir() {
            return Err(Error::Invalid(format!(
                "{} must be a package directory",
                dir.display()
            )));
        }
        let manifest = Self::load(dir)?;
        if manifest.name != name {
            return Err(Error::Invalid(format!(
                "{} declares package {:?}, expected {name:?}",
                dir.display(),
                manifest.name
            )));
        }
        Ok(manifest)
    }

    pub fn grants(&self, allow: &[String]) -> Result<Grants, Error> {
        for cap in allow {
            if !self.capabilities.contains(cap) {
                return Err(Error::Grant {
                    package: self.name.clone(),
                    capability: cap.clone(),
                });
            }
        }
        // Sorting makes snapshots of equivalent grants identical.
        Ok(Grants::only(
            allow.iter().collect::<BTreeSet<_>>().into_iter().cloned(),
        ))
    }

    pub fn package(&self, dir: &Path, grants: Grants) -> Result<Package, Error> {
        let root = dir.canonicalize().map_err(Error::io(dir))?;
        let entry = self.entry.clone();
        let mut files = BTreeMap::new();
        collect(&root, &root.join("modules"), 0, &mut files)?;
        files.insert(entry.clone(), read_inside(&root, &root.join(&entry))?);
        Ok(Package {
            name: self.name.clone(),
            root,
            entry,
            files,
            grants,
        })
    }
}

/// The three combinations of capabilities that let a package send away what it can see, hear or
/// type (security spec).
pub fn risky_combinations(capabilities: &[String]) -> Vec<&'static str> {
    let has = |family: &str| {
        capabilities
            .iter()
            .any(|name| name.split(':').next() == Some(family))
    };
    let network = has("net");
    [
        (
            has("input.keyboard") || has("process.spawn"),
            "keyboard or process spawning with network access",
        ),
        (has("screen.capture"), "screen capture with network access"),
        (
            has("audio.record"),
            "microphone recording with network access",
        ),
    ]
    .into_iter()
    .filter_map(|(risky, text)| (network && risky).then_some(text))
    .collect()
}

fn read_inside(root: &Path, path: &Path) -> Result<String, Error> {
    let source = path.canonicalize().map_err(Error::io(path))?;
    let details = source.metadata().map_err(Error::io(path))?;
    if !source.starts_with(root) || !details.is_file() || details.len() > MAX_SCRIPT_BYTES {
        return Err(Error::Invalid(format!(
            "{} must be a regular file of at most 4 MiB inside the package",
            path.display()
        )));
    }
    fs::read_to_string(source).map_err(Error::io(path))
}

/// Preserve the logical names of in-package links, following neither outside links nor deep cycles.
fn collect(
    root: &Path,
    dir: &Path,
    depth: usize,
    files: &mut BTreeMap<String, String>,
) -> Result<(), Error> {
    if depth > MAX_MODULE_DEPTH {
        return Ok(());
    }
    let source = match dir.canonicalize() {
        Ok(path) => path,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(Error::io(dir)(err)),
    };
    if !source.starts_with(root) {
        tracing::warn!(path = %dir.display(), "skipping a modules directory outside the package");
        return Ok(());
    }
    for entry in fs::read_dir(dir).map_err(Error::io(dir))? {
        let path = entry.map_err(Error::io(dir))?.path();
        if path.is_dir() {
            collect(root, &path, depth + 1, files)?;
        } else if path.extension().is_some_and(|ext| ext == "luau") {
            if fs::symlink_metadata(&path).is_ok_and(|info| info.is_symlink())
                && !path
                    .canonicalize()
                    .is_ok_and(|target| target.starts_with(root))
            {
                tracing::warn!(path = %path.display(), "skipping a module linked outside the package");
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|err| Error::Invalid(err.to_string()))?;
            files.insert(
                relative.to_string_lossy().into_owned(),
                read_inside(root, &path)?,
            );
        }
    }
    Ok(())
}

pub struct Source {
    pub url: String,
    pub rev: Option<String>,
}

impl Source {
    pub fn parse(spec: &str) -> Result<Self, Error> {
        if Path::new(spec).exists() {
            return Self::new(spec, None);
        }
        let after_user = if spec.starts_with("git@") {
            spec.find(':').unwrap_or(spec.len())
        } else {
            spec.split_once("://").map_or(0, |(scheme, rest)| {
                rest.find('/')
                    .map_or(spec.len(), |slash| scheme.len() + 3 + slash)
            })
        };
        let (url, rev) = if let Some(at) = spec.rfind('@').filter(|&at| at > after_user) {
            (&spec[..at], Some(&spec[at + 1..]))
        } else {
            (spec, None)
        };
        Self::new(url, rev)
    }

    pub fn new(url: &str, rev: Option<&str>) -> Result<Self, Error> {
        if url.is_empty()
            || url.starts_with('-')
            || rev.is_some_and(|r| r.is_empty() || r.starts_with('-'))
        {
            return Err(Error::Invalid(
                "a Git source and revision must be nonempty and cannot start with '-'".into(),
            ));
        }
        let url = if Path::new(url).exists() {
            Path::new(url)
                .canonicalize()
                .map_err(Error::io(Path::new(url)))?
                .into_os_string()
                .into_string()
                .map_err(|_| Error::Invalid("the local Git path must be UTF-8".into()))?
        } else if url.starts_with("https://")
            || url.starts_with("ssh://")
            || url.strip_prefix("git@").is_some_and(|rest| {
                rest.split_once(':').is_some_and(|(host, path)| {
                    !host.is_empty() && !host.starts_with('-') && !path.is_empty()
                })
            })
        {
            url.to_owned()
        } else {
            return Err(Error::Invalid(
                "use an https://, ssh:// or git@ Git source, or an existing local path".into(),
            ));
        };
        Ok(Self {
            url,
            rev: rev.map(str::to_owned),
        })
    }

    pub fn checkout(&self, data_dir: &Path) -> Result<Checkout, Error> {
        fs::create_dir_all(data_dir).map_err(Error::io(data_dir))?;
        let temp = tempfile::Builder::new()
            .prefix(".package-")
            .tempdir_in(data_dir)
            .map_err(Error::io(data_dir))?;
        let path = temp.path().join("checkout");
        let mut clone = git();
        clone
            .args([
                "clone",
                "--no-checkout",
                "--no-recurse-submodules",
                "--no-local",
                "--",
                &self.url,
            ])
            .arg(&path);
        run("clone", &mut clone)?;

        let resolve = |rev: &str| {
            run(
                "rev-parse",
                git().arg("-C").arg(&path).args([
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{rev}^{{commit}}"),
                ]),
            )
        };
        let rev = self.rev.as_deref().unwrap_or("HEAD");
        let commit = resolve(rev).or_else(|first| {
            if self.rev.is_some() {
                resolve(&format!("refs/remotes/origin/{rev}")).or(Err(first))
            } else {
                Err(first)
            }
        })?;
        let commit = String::from_utf8_lossy(&commit.stdout).trim().to_owned();
        if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Error::Invalid("Git did not return a commit id".into()));
        }
        run(
            "checkout",
            git().arg("-C").arg(&path).args([
                "checkout",
                "--detach",
                "--no-recurse-submodules",
                &commit,
            ]),
        )?;
        let manifest = Manifest::load(&path)?;
        // Validate the sources before publishing the installation.
        manifest.package(&path, Grants::default())?;
        Ok(Checkout {
            temp,
            path,
            commit,
            manifest,
        })
    }
}

/// The staging tree is removed when dropped, even after a failed clone or checkout.
pub struct Checkout {
    pub temp: tempfile::TempDir,
    pub path: PathBuf,
    pub commit: String,
    pub manifest: Manifest,
}

fn git() -> Command {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(|name| name.starts_with("GIT_")) {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "init.templateDir=",
            "-c",
            "submodule.recurse=false",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "protocol.ssh.allow=always",
            "-c",
            "protocol.file.allow=always",
        ])
        .stdin(Stdio::null());
    command
}

fn run(action: &'static str, command: &mut Command) -> Result<Output, Error> {
    let result = command.output().map_err(|err| Error::Git {
        action,
        message: err.to_string(),
    })?;
    if !result.status.success() {
        return Err(Error::Git {
            action,
            message: String::from_utf8_lossy(&result.stderr).trim().to_owned(),
        });
    }
    Ok(result)
}

/// Which commit of every installed package is on disk: `handos.lock`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lock {
    pub packages: BTreeMap<String, Locked>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Locked {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    pub commit: String,
}

impl Lock {
    pub fn path(paths: &Paths) -> PathBuf {
        paths.state_dir.join("handos.lock")
    }

    /// A missing or damaged file is an empty lock: `handos pkg update` writes it again.
    pub fn load(paths: &Paths) -> Self {
        let path = Self::path(paths);
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
                tracing::warn!(path = %path.display(), "ignoring a damaged lock file: {err}");
                Self::default()
            }),
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(path = %path.display(), "{err}");
                }
                Self::default()
            }
        }
    }

    fn save(&self, paths: &Paths) -> Result<(), Error> {
        let path = Self::path(paths);
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| Error::Invalid(format!("cannot write the lock file: {err}")))?;
        paths::write_atomic(&path, &(text + "\n")).map_err(Error::io(&path))
    }
}

/// A package that was just installed. Nothing is granted to it yet.
#[derive(Debug)]
pub struct Added {
    pub manifest: Manifest,
    pub commit: String,
}

/// What `handos pkg update` did to one package.
#[derive(Debug, PartialEq)]
pub enum Updated {
    Current {
        commit: String,
    },
    Replaced {
        manifest: Box<Manifest>,
        commit: String,
        /// The version that was installed, when it could still be read.
        previous: Option<String>,
        /// Capabilities the new manifest asks for and the old one did not. None is granted.
        added: Vec<String>,
        /// Capabilities the new manifest no longer asks for.
        dropped: Vec<String>,
        /// The dropped ones that were granted and have been taken out of `allow`.
        revoked: Vec<String>,
    },
}

/// The changes `handos pkg`, `grant` and `revoke` make: the package directories, the lock file and
/// the `packages:` section of the settings file.
pub struct Installer<'a> {
    pub paths: &'a Paths,
    /// `handos.yaml`.
    pub config: &'a Path,
}

impl Installer<'_> {
    pub fn settings(&self) -> Result<Settings, Error> {
        Ok(Settings::load(self.config)?)
    }

    pub fn package_dir(&self, name: &str) -> PathBuf {
        self.paths.data_dir.join("packages").join(name)
    }

    /// Clones `spec` (`<git-url>[@rev]`), installs it and lists it with an empty `allow`.
    pub fn add(&self, spec: &str) -> Result<Added, Error> {
        // Broken settings should be reported before anything is downloaded.
        self.settings()?;
        let source = Source::parse(spec)?;
        let checkout = source.checkout(&self.paths.data_dir)?;
        let name = checkout.manifest.name.clone();

        let _lock = self.lock()?;
        if self.settings()?.package(&name).is_some() {
            return Err(Error::Invalid(format!(
                "{name} is already installed; use `handos pkg update {name}`, or remove it first"
            )));
        }
        let dir = self.package_dir(&name);
        if fs::symlink_metadata(&dir).is_ok() {
            return Err(Error::Invalid(format!(
                "{} already exists but handos.yaml does not list it; run `handos pkg remove \
                 {name}` first",
                dir.display()
            )));
        }
        let entry = PackageSettings {
            source: source.url.clone(),
            rev: source.rev.clone(),
            allow: Vec::new(),
            enabled: true,
        };
        let edit =
            Prepared::new(self.config, Edit::Add(&name, &entry)).map_err(|edit| Error::Manual {
                edit: Box::new(edit),
                then: format!("run `handos pkg update {name}` to download it"),
            })?;
        create_parent(&dir)?;
        fs::rename(&checkout.path, &dir).map_err(Error::io(&dir))?;
        if let Err(err) = edit.commit() {
            if let Err(undo) = fs::rename(&dir, &checkout.path) {
                tracing::warn!(path = %dir.display(), "cannot undo the installation: {undo}");
            }
            return Err(err.into());
        }
        self.record(&name, &source, &checkout.commit)?;
        Ok(Added {
            manifest: checkout.manifest.clone(),
            commit: checkout.commit.clone(),
        })
    }

    /// Takes a package out of the settings, the lock file and the disk.
    pub fn remove(&self, name: &str) -> Result<(), Error> {
        check_name(name)?;
        let _lock = self.lock()?;
        let listed = self.settings()?.package(name).is_some();
        let dir = self.package_dir(name);
        let present = fs::symlink_metadata(&dir).is_ok();
        if !listed && !present {
            return Err(self.unknown(name));
        }
        // The settings first: a listed package that is not on disk stops every script.
        if listed {
            Prepared::new(self.config, Edit::Remove(name))?.commit()?;
        }
        if present {
            let trash = tempfile::Builder::new()
                .prefix(".package-")
                .tempdir_in(&self.paths.data_dir)
                .map_err(Error::io(&self.paths.data_dir))?;
            fs::rename(&dir, trash.path().join("removed")).map_err(Error::io(&dir))?;
        }
        let mut lock = Lock::load(self.paths);
        if lock.packages.remove(name).is_some() {
            lock.save(self.paths)?;
        }
        Ok(())
    }

    /// Fetches the listed revision again and installs it if it moved or is missing.
    pub fn update(&self, name: &str) -> Result<Updated, Error> {
        check_name(name)?;
        let settings = self.settings()?;
        let Some(listed) = settings.package(name) else {
            return Err(self.unknown(name));
        };
        let source = Source::new(&listed.source, listed.rev.as_deref())?;
        let checkout = source.checkout(&self.paths.data_dir)?;
        if checkout.manifest.name != name {
            return Err(Error::Invalid(format!(
                "{} now calls itself {:?}, not {name:?}; remove it and add it again",
                source.url, checkout.manifest.name
            )));
        }

        let _lock = self.lock()?;
        let settings = self.settings()?;
        let Some(listed) = settings.package(name) else {
            return Err(self.unknown(name));
        };
        let dir = self.package_dir(name);
        let installed = Manifest::installed(name, &dir).ok();
        let locked = Lock::load(self.paths).packages.remove(name);
        if installed.is_some() && locked.is_some_and(|l| l.commit == checkout.commit) {
            return Ok(Updated::Current {
                commit: checkout.commit.clone(),
            });
        }

        let new = checkout.manifest.clone();
        let old = installed
            .as_ref()
            .map_or(&[][..], |manifest| &manifest.capabilities);
        let added = new
            .capabilities
            .iter()
            .filter(|cap| !old.contains(cap))
            .cloned()
            .collect();
        let dropped = old
            .iter()
            .filter(|cap| !new.capabilities.contains(cap))
            .cloned()
            .collect();
        let (allow, revoked): (Vec<String>, Vec<String>) = listed
            .allow
            .iter()
            .cloned()
            .partition(|cap| new.capabilities.contains(cap));
        let edit = if revoked.is_empty() {
            None
        } else {
            Some(
                Prepared::new(self.config, Edit::Allow(name, &allow)).map_err(|edit| {
                    Error::Manual {
                        edit: Box::new(edit),
                        then: format!("run `handos pkg update {name}` again"),
                    }
                })?,
            )
        };

        create_parent(&dir)?;
        let backup = checkout.temp.path().join("previous");
        let had = fs::symlink_metadata(&dir).is_ok();
        if had {
            fs::rename(&dir, &backup).map_err(Error::io(&dir))?;
        }
        let result = fs::rename(&checkout.path, &dir)
            .map_err(Error::io(&dir))
            .and_then(|()| edit.map_or(Ok(()), |edit| edit.commit().map_err(Error::from)));
        if let Err(err) = result {
            let _ = fs::rename(&dir, &checkout.path);
            if had && let Err(undo) = fs::rename(&backup, &dir) {
                tracing::warn!(path = %dir.display(), "cannot restore the package: {undo}");
            }
            return Err(err);
        }
        self.record(name, &source, &checkout.commit)?;
        Ok(Updated::Replaced {
            manifest: Box::new(new),
            commit: checkout.commit.clone(),
            previous: installed.map(|manifest| manifest.version),
            added,
            dropped,
            revoked,
        })
    }

    /// Adds `capability` to the package's `allow`. False when it was there already.
    pub fn grant(&self, name: &str, capability: &str) -> Result<bool, Error> {
        check_name(name)?;
        let _lock = self.lock()?;
        let settings = self.settings()?;
        let Some(listed) = settings.package(name) else {
            return Err(self.unknown(name));
        };
        if !caps::is_known(capability) {
            return Err(Error::Invalid(format!("unknown capability {capability:?}")));
        }
        let manifest = Manifest::installed(name, &self.package_dir(name))?;
        if !manifest.capabilities.iter().any(|cap| cap == capability) {
            let asks = if manifest.capabilities.is_empty() {
                "nothing".to_owned()
            } else {
                manifest.capabilities.join(", ")
            };
            return Err(Error::Invalid(format!(
                "package {name:?} does not request {capability:?}; it asks for {asks}"
            )));
        }
        if listed.allow.iter().any(|cap| cap == capability) {
            return Ok(false);
        }
        let mut allow = listed.allow.clone();
        allow.push(capability.to_owned());
        Prepared::new(self.config, Edit::Allow(name, &allow))?.commit()?;
        Ok(true)
    }

    /// Takes `capability` out of the package's `allow`. False when it was not there.
    pub fn revoke(&self, name: &str, capability: &str) -> Result<bool, Error> {
        check_name(name)?;
        let _lock = self.lock()?;
        let settings = self.settings()?;
        let Some(listed) = settings.package(name) else {
            return Err(self.unknown(name));
        };
        let allow: Vec<String> = listed
            .allow
            .iter()
            .filter(|cap| *cap != capability)
            .cloned()
            .collect();
        if allow.len() == listed.allow.len() {
            return Ok(false);
        }
        Prepared::new(self.config, Edit::Allow(name, &allow))?.commit()?;
        Ok(true)
    }

    /// Held while the directories, the settings and the lock file change, so that a daemon that
    /// loads scripts meanwhile sees all of a change or none of it.
    fn lock(&self) -> Result<fs::File, Error> {
        let data = &self.paths.data_dir;
        fs::create_dir_all(data).map_err(Error::io(data))?;
        let dir = fs::File::open(data).map_err(Error::io(data))?;
        dir.lock().map_err(Error::io(data))?;
        Ok(dir)
    }

    fn record(&self, name: &str, source: &Source, commit: &str) -> Result<(), Error> {
        let mut lock = Lock::load(self.paths);
        lock.packages.insert(
            name.to_owned(),
            Locked {
                source: source.url.clone(),
                rev: source.rev.clone(),
                commit: commit.to_owned(),
            },
        );
        lock.save(self.paths)
    }

    fn unknown(&self, name: &str) -> Error {
        Error::Invalid(format!(
            "there is no package {name:?} in handos.yaml; `handos pkg list` shows them"
        ))
    }
}

/// A name from the command line becomes part of a path, so it has to be a package name.
fn check_name(name: &str) -> Result<(), Error> {
    if valid_name(name) {
        Ok(())
    } else {
        Err(Error::Invalid(format!("{name:?} is not a package name")))
    }
}

fn create_parent(dir: &Path) -> Result<(), Error> {
    match dir.parent() {
        Some(parent) => fs::create_dir_all(parent).map_err(Error::io(parent)),
        None => Ok(()),
    }
}

#[cfg(test)]
#[path = "packages_tests.rs"]
mod tests;
