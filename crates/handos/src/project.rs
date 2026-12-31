//! Scripts and saved generations belonging to one handOs project.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use handos_script::{Bundle, BundleError, Grants, Package, bundle::USER, std_lib};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    packages::{self, Manifest},
    paths::{self, Paths},
    settings::Settings,
};

const HISTORY_SIZE: usize = 5;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("{path}: {source}", path = .path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Package(#[from] packages::Error),
    #[error(transparent)]
    Bundle(#[from] BundleError),
    #[error("cannot encode generation history: {0}")]
    History(#[from] serde_json::Error),
}

impl ProjectError {
    fn io(path: &Path) -> impl FnOnce(io::Error) -> Self + '_ {
        |source| Self::Io {
            path: path.to_owned(),
            source,
        }
    }
}

/// The scripts, packages and saved generations of one user.
#[derive(Clone, Debug)]
pub struct Project {
    pub paths: Paths,
}

impl Project {
    pub fn open(config_file: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            paths: Paths::for_config(config_file)?,
        })
    }

    pub fn package_dir(&self, name: &str) -> PathBuf {
        self.paths.data_dir.join("packages").join(name)
    }

    /// The enabled packages in settings order, followed by the user's scripts. An explicit
    /// path replaces the user's entry, or a built-in starter is used when there is no entry.
    pub fn bundle(&self, settings: &Settings, path: Option<&Path>) -> Result<Bundle, ProjectError> {
        let data = &self.paths.data_dir;
        // The package manager holds an exclusive lock while publishing a checkout and its grants.
        let _lock = match File::open(data) {
            Ok(dir) => {
                dir.lock_shared().map_err(ProjectError::io(data))?;
                Some(dir)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(ProjectError::io(data)(err)),
        };
        let mut packages = Vec::new();
        for (name, settings) in &settings.packages {
            if !settings.enabled {
                continue;
            }
            let dir = self.package_dir(name);
            let manifest = Manifest::installed(name, &dir)?;
            let grants = manifest.grants(&settings.allow)?;
            if !manifest.gestures.is_empty() {
                tracing::warn!(
                    package = name,
                    "package gesture samples are not supported yet"
                );
            }
            packages.push(manifest.package(&dir, grants)?);
        }
        let init = self.paths.config_dir.join("init.luau");
        let user = if let Some(path) = path {
            Package::read(USER, path, Grants::everything())?
        } else if fs::symlink_metadata(&init).is_ok() {
            Package::read(USER, &init, Grants::everything())?
        } else {
            let mut starter = Package::from_source(USER, std_lib::STARTER, Grants::everything());
            starter.root = self.paths.config_dir.clone();
            starter
        };
        packages.push(user);
        Ok(Bundle { packages })
    }

    /// A saved bundle as it may run today. A permission the user has taken from a package since
    /// does not come back with the package's older scripts.
    pub fn restored(&self, mut bundle: Bundle, settings: &Settings) -> Bundle {
        for package in &mut bundle.packages {
            if package.name != USER {
                let mut enabled = settings.packages.iter().filter(|(_, now)| now.enabled);
                let now = enabled.find(|(name, _)| *name == package.name);
                let allow = now.map_or(&[][..], |(_, now)| &now.allow);
                package.grants = package.grants.intersection(&Grants::only(allow));
            }
        }
        bundle
    }

    pub fn generations(&self) -> Generations {
        Generations {
            dir: self.paths.state_dir.join("generations"),
        }
    }
}

/// A bundle may enter probation without evicting any of the five settled bundles.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct History {
    good: Vec<String>,
    probation: Option<String>,
}

/// The last five working bundles and the bundle on probation.
pub struct Generations {
    dir: PathBuf,
}

impl Generations {
    /// Saves a newly applied bundle and marks it as on probation until `settle`.
    pub fn record(&self, bundle: &Bundle) -> Result<(), ProjectError> {
        let _lock = self.lock()?;
        let mut history = self.history();
        let data = bundle.to_json()?;
        let id = format!("{:x}", Sha256::digest(data.as_bytes()));
        let path = self.dir.join(format!("{id}.json"));
        paths::write_atomic(&path, &data).map_err(ProjectError::io(&path))?;
        history.probation = Some(id);
        self.save(&history)
    }

    /// The daemon has survived the new bundle for five seconds.
    pub fn settle(&self) -> Result<(), ProjectError> {
        let _lock = self.lock()?;
        let mut history = self.history();
        let Some(id) = history.probation.take() else {
            return Ok(());
        };
        history
            .good
            .retain(|good| *good != id && self.read(good).is_some());
        if self.read(&id).is_some() {
            history.good.insert(0, id);
        }
        history.good.truncate(HISTORY_SIZE);
        self.save(&history)
    }

    /// Whether the last daemon left a bundle on probation.
    pub fn died_on_probation(&self) -> bool {
        self.history().probation.is_some()
    }

    /// The settled bundles that can still be read, the newest first.
    pub fn good(&self) -> Vec<(String, Bundle)> {
        self.saved(self.history().good)
    }

    /// The settled bundles before the current one, the newest first.
    pub fn earlier(&self) -> Vec<(String, Bundle)> {
        let History {
            mut good,
            probation,
        } = self.history();
        if probation.is_none() && !good.is_empty() {
            good.remove(0);
        }
        self.saved(good)
    }

    fn saved(&self, ids: Vec<String>) -> Vec<(String, Bundle)> {
        let read = |id: String| self.read(&id).map(|bundle| (id, bundle));
        ids.into_iter().filter_map(read).collect()
    }

    /// The bundle `id` runs in place of the newer ones, which are forgotten.
    pub fn go_back(&self, id: &str) -> Result<(), ProjectError> {
        self.change(|history| {
            history.probation = None;
            if let Some(newer) = history.good.iter().position(|good| good == id) {
                history.good.drain(..newer);
            }
        })
    }

    /// The bundle on probation did not pass.
    pub fn give_up(&self) -> Result<(), ProjectError> {
        self.change(|history| history.probation = None)
    }

    fn change(&self, change: impl FnOnce(&mut History)) -> Result<(), ProjectError> {
        let _lock = self.lock()?;
        let mut history = self.history();
        change(&mut history);
        self.save(&history)
    }

    fn lock(&self) -> Result<File, ProjectError> {
        fs::create_dir_all(&self.dir).map_err(ProjectError::io(&self.dir))?;
        let dir = File::open(&self.dir).map_err(ProjectError::io(&self.dir))?;
        dir.lock().map_err(ProjectError::io(&self.dir))?;
        Ok(dir)
    }

    fn history(&self) -> History {
        let path = self.dir.join("history.json");
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(history) => return history,
                Err(err) => tracing::warn!(path = %path.display(), "{err}"),
            },
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(path = %path.display(), "{err}");
            }
            Err(_) => {}
        }
        History::default()
    }

    fn read(&self, id: &str) -> Option<Bundle> {
        if !is_bundle_id(id) {
            tracing::warn!(id, "invalid saved generation id");
            return None;
        }
        let path = self.dir.join(format!("{id}.json"));
        let read = || -> anyhow::Result<Bundle> {
            let text = fs::read_to_string(&path)?;
            anyhow::ensure!(
                format!("{:x}", Sha256::digest(text.as_bytes())) == id,
                "generation content does not match its saved id"
            );
            Ok(Bundle::from_json(&text)?)
        };
        match read() {
            Ok(bundle) => Some(bundle),
            Err(err) => {
                tracing::warn!(path = %path.display(), "skipping saved generation: {err}");
                None
            }
        }
    }

    fn save(&self, history: &History) -> Result<(), ProjectError> {
        let path = self.dir.join("history.json");
        paths::write_atomic(&path, &serde_json::to_string(history)?)
            .map_err(ProjectError::io(&path))?;
        let entries = fs::read_dir(&self.dir).map_err(ProjectError::io(&self.dir))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(id) = path.file_stem().and_then(|id| id.to_str()) else {
                continue;
            };
            if path.extension().is_some_and(|ext| ext == "json")
                && is_bundle_id(id)
                && !history.good.iter().any(|good| good == id)
                && history.probation.as_deref() != Some(id)
                && let Err(err) = fs::remove_file(&path)
            {
                tracing::warn!(path = %path.display(), "cannot remove old generation: {err}");
            }
        }
        Ok(())
    }
}

fn is_bundle_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use std::{os::unix::fs::PermissionsExt, slice};

    use super::*;

    #[test]
    fn probation_keeps_the_last_good_bundle_until_settled() {
        let dir = tempfile::tempdir().unwrap();
        let history = Generations {
            dir: dir.path().to_owned(),
        };
        let a = Bundle::from_source("return 1");
        let b = Bundle::from_source("return 2");

        history.record(&a).unwrap();
        assert!(history.died_on_probation());
        assert_eq!(bundles(history.good()), []);
        history.settle().unwrap();
        assert_eq!(bundles(history.good()), slice::from_ref(&a));
        assert_eq!(bundles(history.earlier()), [], "it is the current one");
        history.record(&b).unwrap();
        assert_eq!(bundles(history.earlier()), slice::from_ref(&a));

        // Looking at the earlier ones changes nothing until one of them runs.
        assert!(history.died_on_probation());
        let id = history.earlier()[0].0.clone();
        history.go_back(&id).unwrap();
        assert!(!history.died_on_probation());
        assert_eq!(bundles(history.good()), slice::from_ref(&a));
        assert_eq!(bundles(history.earlier()), []);

        history.record(&b).unwrap();
        history.give_up().unwrap();
        assert!(!history.died_on_probation());
        assert_eq!(bundles(history.good()), [a]);
    }

    fn bundles(saved: Vec<(String, Bundle)>) -> Vec<Bundle> {
        saved.into_iter().map(|(_, bundle)| bundle).collect()
    }

    /// A project in a temporary directory with packages written straight into it.
    fn project(root: &Path) -> Project {
        let dir = |name: &str| root.join(name);
        let paths = Paths {
            config_dir: dir("config"),
            data_dir: dir("data"),
            state_dir: dir("state"),
            runtime_dir: dir("run"),
        };
        fs::create_dir_all(&paths.config_dir).unwrap();
        Project { paths }
    }

    fn install(project: &Project, name: &str, manifest_tail: &str) {
        let dir = project.package_dir(name);
        fs::create_dir_all(&dir).unwrap();
        let manifest = format!("name: {name}\nversion: 1\nentry: init.luau\n{manifest_tail}");
        fs::write(dir.join("package.yaml"), manifest).unwrap();
        fs::write(dir.join("init.luau"), "return 1").unwrap();
    }

    fn settings(yaml: &str) -> Settings {
        Settings::parse(yaml, Path::new("handos.yaml")).unwrap()
    }

    #[test]
    fn a_bundle_is_the_enabled_packages_in_order_then_the_user() {
        let root = tempfile::tempdir().unwrap();
        let project = project(root.path());
        install(
            &project,
            "zed",
            "api: 1\ncapabilities: [audio.record, input.keyboard]\n",
        );
        install(&project, "abe", "api: 1\n");
        let config = settings(
            "packages:\n  zed: {source: z, allow: [audio.record]}\n  off: {source: o, enabled: false}\n  abe: {source: a}\n",
        );

        let bundle = project.bundle(&config, None).unwrap();
        let names: Vec<_> = bundle.packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["zed", "abe", "init"]);
        assert!(bundle.packages[0].grants.allows("audio.record"));
        assert!(!bundle.packages[0].grants.allows("input.keyboard"));
        let starter = &bundle.packages[2];
        assert_eq!(starter.files["init.luau"], std_lib::STARTER);
        assert_eq!(starter.root, project.paths.config_dir);

        fs::write(project.paths.config_dir.join("init.luau"), "return 'mine'").unwrap();
        let bundle = project.bundle(&config, None).unwrap();
        assert_eq!(bundle.packages[2].files["init.luau"], "return 'mine'");

        let other = root.path().join("other.luau");
        fs::write(&other, "return 'other'").unwrap();
        let bundle = project.bundle(&config, Some(&other)).unwrap();
        assert_eq!(bundle.packages[2].entry, "other.luau");

        let missing = root.path().join("missing.luau");
        let err = project.bundle(&config, Some(&missing)).unwrap_err();
        assert!(err.to_string().contains("missing.luau"), "{err}");
    }

    #[test]
    fn a_package_that_cannot_load_says_what_to_do() {
        let root = tempfile::tempdir().unwrap();
        let project = project(root.path());
        install(&project, "a", "api: 1\ncapabilities: [audio.record]\n");
        install(&project, "newer", "api: 2\n");
        for (yaml, expected) in [
            ("packages: {gone: {source: x}}", "handos pkg update gone"),
            ("packages: {newer: {source: x}}", "upgrade handOs"),
            (
                "packages: {a: {source: x, allow: [input.keyboard]}}",
                "does not request \"input.keyboard\"",
            ),
        ] {
            let err = project
                .bundle(&settings(yaml), None)
                .unwrap_err()
                .to_string();
            assert!(err.contains(expected), "{yaml}: {err}");
        }
    }

    #[test]
    fn repeated_bundles_do_not_displace_older_copies_and_damage_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let history = Generations {
            dir: dir.path().to_owned(),
        };
        for index in 0..8 {
            let bundle = Bundle::from_source(&format!("return {index}"));
            history.record(&bundle).unwrap();
            history.settle().unwrap();
        }
        let last = history.good()[0].1.clone();
        history.record(&last).unwrap();
        history.settle().unwrap();
        let files = history.history().good;
        assert_eq!(files.len(), 5);
        let last_file = dir.path().join(format!("{}.json", files[0]));
        assert_eq!(
            fs::metadata(&last_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::write(&last_file, "damaged").unwrap();
        let sources = |saved| {
            bundles(saved)
                .into_iter()
                .map(|bundle| bundle.packages[0].files["init.luau"].clone())
                .collect::<Vec<_>>()
        };
        let readable = ["return 6", "return 5", "return 4", "return 3"];
        assert_eq!(sources(history.good()), readable);
        assert_eq!(
            sources(history.earlier()),
            readable,
            "the damaged one was the current one"
        );
        // Two steps back at once, because the first of them does not load any more.
        let id = history.earlier()[1].0.clone();
        history.go_back(&id).unwrap();
        assert_eq!(
            sources(history.good()),
            ["return 5", "return 4", "return 3"]
        );
    }

    #[test]
    fn older_scripts_do_not_bring_back_what_the_user_has_taken_from_a_package() {
        let root = tempfile::tempdir().unwrap();
        let project = project(root.path());
        for name in ["kept", "less", "off", "gone"] {
            install(
                &project,
                name,
                "api: 1\ncapabilities: [audio.record, input.keyboard]\n",
            );
        }
        let allowed = |allow: &str| format!("{{source: x, allow: [{allow}]}}");
        let both = allowed("audio.record, input.keyboard");
        let then = settings(&format!(
            "packages: {{kept: {both}, less: {both}, off: {both}, gone: {both}}}"
        ));
        let saved = project.bundle(&then, None).unwrap();
        let now = settings(&format!(
            "packages: {{kept: {both}, less: {}, off: {{source: x, enabled: false, allow: [audio.record]}}}}",
            allowed("input.keyboard")
        ));
        let restored = project.restored(saved.clone(), &now);
        let may = |name: &str, capability: &str| {
            let of = |package: &&Package| package.name == name;
            let package = restored.packages.iter().find(of).unwrap();
            package.grants.allows(capability)
        };
        for (name, microphone, keyboard) in [
            ("kept", true, true),
            ("less", false, true),
            ("off", false, false),
            ("gone", false, false),
            (USER, true, true),
        ] {
            assert_eq!(may(name, "audio.record"), microphone, "{name}");
            assert_eq!(may(name, "input.keyboard"), keyboard, "{name}");
        }
        // Nor does it give what the package did not have then.
        let without = settings("packages: {less: {source: x}}");
        let saved = project.bundle(&without, None).unwrap();
        let restored = project.restored(saved, &then);
        assert!(!restored.packages[0].grants.allows("audio.record"));
    }
}
