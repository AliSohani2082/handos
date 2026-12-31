//! Installing from real Git repositories made in temporary directories.

use super::*;

struct World {
    root: tempfile::TempDir,
    paths: Paths,
    config: PathBuf,
}

impl World {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = |name: &str| root.path().join(name);
        let paths = Paths {
            config_dir: dir("config"),
            data_dir: dir("data"),
            state_dir: dir("state"),
            runtime_dir: dir("run"),
        };
        fs::create_dir_all(&paths.config_dir).unwrap();
        let config = paths.config_dir.join("handos.yaml");
        Self {
            root,
            paths,
            config,
        }
    }

    fn installer(&self) -> Installer<'_> {
        Installer {
            paths: &self.paths,
            config: &self.config,
        }
    }

    /// Writes `files` into the repository `name` and commits them.
    fn commit(&self, name: &str, files: &[(&str, &str)]) -> String {
        let repo = self.root.path().join(name);
        fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        if !repo.join(".git").exists() {
            git(&["init", "--quiet", "--initial-branch=main"]);
        }
        for (path, text) in files {
            let path = repo.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        git(&["add", "--all"]);
        git(&["commit", "--quiet", "--allow-empty", "-m", "change"]);
        repo.to_str().unwrap().to_owned()
    }

    fn notes(&self, version: &str, capabilities: &str) -> String {
        self.commit(
            "notes-repo",
            &[
                ("package.yaml", &manifest("notes", version, capabilities)),
                ("init.luau", "return 1"),
                ("modules/a.luau", "return 2"),
            ],
        )
    }

    /// Everything below the data directory, to see that nothing was left behind.
    fn installed(&self) -> Vec<String> {
        let mut names = Vec::new();
        for dir in [
            self.paths.data_dir.clone(),
            self.paths.data_dir.join("packages"),
        ] {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        names.retain(|name| name != "packages");
        names
    }

    fn settings(&self) -> Settings {
        self.installer().settings().unwrap()
    }
}

fn manifest(name: &str, version: &str, capabilities: &str) -> String {
    format!(
        "name: {name}\nversion: {version}\napi: 1\nentry: init.luau\ncapabilities: {capabilities}\n"
    )
}

#[test]
fn adding_installs_the_commit_and_grants_nothing() {
    let w = World::new();
    fs::write(&w.config, "# mine\n").unwrap();
    let repo = w.notes("1.0", "[audio.record, input.keyboard]");
    let added = w.installer().add(&repo).unwrap();
    assert_eq!(added.manifest.name, "notes");
    assert_eq!(added.commit.len(), 40);
    assert_eq!(w.installed(), ["notes"]);
    let settings = w.settings();
    let entry = settings.package("notes").unwrap();
    assert!(entry.allow.is_empty() && entry.enabled && entry.rev.is_none());
    assert!(
        fs::read_to_string(&w.config)
            .unwrap()
            .starts_with("# mine\n")
    );
    assert_eq!(Lock::load(&w.paths).packages["notes"].commit, added.commit);
    assert!(w.paths.state_dir.join("handos.lock").is_file());

    let again = w.installer().add(&repo).unwrap_err().to_string();
    assert!(again.contains("already installed"), "{again}");
    assert_eq!(w.installed(), ["notes"]);
}

#[test]
fn a_failed_installation_leaves_nothing_behind() {
    let w = World::new();
    let good = w.notes("1.0", "[]");
    let unknown = w.commit(
        "camera",
        &[
            ("package.yaml", &manifest("camera", "1", "[camera]")),
            ("init.luau", ""),
        ],
    );
    let newer = w.commit(
        "newer",
        &[("package.yaml", "name: newer\napi: 9\nshiny: true\n")],
    );
    let no_entry = w.commit("empty", &[("package.yaml", &manifest("empty", "1", "[]"))]);
    let reserved = w.commit(
        "reserved",
        &[
            ("package.yaml", &manifest("init", "1", "[]")),
            ("init.luau", ""),
        ],
    );
    let plain = w.root.path().join("plain");
    fs::create_dir(&plain).unwrap();
    for (spec, expected) in [
        (unknown.as_str(), "unknown capability \"camera\""),
        (newer.as_str(), "needs handOs API 9"),
        (no_entry.as_str(), "init.luau"),
        (reserved.as_str(), "invalid package name"),
        (plain.to_str().unwrap(), "git clone"),
        (&format!("{good}@no-such-tag"), "git rev-parse"),
        ("--upload-pack=touch", "cannot start with '-'"),
        ("ext::sh -c true", "https://"),
        ("http://example.com/x", "https://"),
    ] {
        let err = w.installer().add(spec).unwrap_err().to_string();
        assert!(err.contains(expected), "{spec}: {err}");
        assert_eq!(w.installed(), Vec::<String>::new(), "{spec}");
        assert!(!w.config.exists(), "{spec}");
    }
}

#[test]
fn settings_that_cannot_be_edited_stop_the_installation() {
    let w = World::new();
    let text = "packages:\n  ? a\n  : {source: a}\n";
    fs::write(&w.config, text).unwrap();
    let repo = w.notes("1.0", "[]");
    let err = w.installer().add(&repo).unwrap_err().to_string();
    assert!(err.contains("Add this entry"), "{err}");
    assert!(err.contains("handos pkg update notes"), "{err}");
    assert_eq!(fs::read_to_string(&w.config).unwrap(), text);
    assert_eq!(w.installed(), Vec::<String>::new());
}

#[test]
fn updating_reports_new_capabilities_and_drops_withdrawn_grants() {
    let w = World::new();
    let repo = w.notes("1.0", "[audio.record, input.keyboard]");
    let first = w.installer().add(&repo).unwrap();
    assert!(w.installer().grant("notes", "audio.record").unwrap());
    assert!(!w.installer().grant("notes", "audio.record").unwrap());
    assert_eq!(
        w.installer().update("notes").unwrap(),
        Updated::Current {
            commit: first.commit.clone()
        }
    );

    w.notes("2.0", "[input.keyboard, 'net:example.com']");
    let Updated::Replaced {
        manifest,
        commit,
        previous,
        added,
        dropped,
        revoked,
    } = w.installer().update("notes").unwrap()
    else {
        panic!("nothing changed");
    };
    assert_eq!(
        (previous.as_deref(), manifest.version.as_str()),
        (Some("1.0"), "2.0")
    );
    assert_ne!(commit, first.commit);
    assert_eq!(added, ["net:example.com"]);
    assert_eq!(dropped, ["audio.record"]);
    assert_eq!(revoked, ["audio.record"]);
    assert!(w.settings().package("notes").unwrap().allow.is_empty());
    assert_eq!(Lock::load(&w.paths).packages["notes"].commit, commit);
    assert_eq!(w.installed(), ["notes"]);

    // A missing directory is downloaded again, and a broken new revision changes nothing.
    fs::remove_dir_all(w.installer().package_dir("notes")).unwrap();
    assert!(matches!(
        w.installer().update("notes").unwrap(),
        Updated::Replaced { .. }
    ));
    w.notes("3.0", "[camera]");
    w.installer().update("notes").unwrap_err();
    let installed = Manifest::installed("notes", &w.installer().package_dir("notes")).unwrap();
    assert_eq!(installed.version, "2.0");
    assert_eq!(w.installed(), ["notes"]);
}

#[test]
fn a_tag_pins_the_commit() {
    let w = World::new();
    let repo = w.notes("1.0", "[]");
    let tag = Command::new("git")
        .args(["-C", &repo, "tag", "v1"])
        .status()
        .unwrap();
    assert!(tag.success());
    w.notes("2.0", "[]");
    let added = w.installer().add(&format!("{repo}@v1")).unwrap();
    assert_eq!(added.manifest.version, "1.0");
    assert_eq!(
        w.settings().package("notes").unwrap().rev.as_deref(),
        Some("v1")
    );
    assert!(matches!(
        w.installer().update("notes").unwrap(),
        Updated::Current { .. }
    ));
}

#[test]
fn grants_need_a_request_and_removing_cleans_up() {
    let w = World::new();
    let repo = w.notes("1.0", "[audio.record]");
    w.installer().add(&repo).unwrap();
    let installer = w.installer();
    let err = installer.grant("notes", "input.keyboard").unwrap_err();
    assert!(err.to_string().contains("asks for audio.record"), "{err}");
    let err = installer.grant("notes", "camera").unwrap_err();
    assert!(err.to_string().contains("unknown capability"), "{err}");
    installer.grant("other", "audio.record").unwrap_err();
    assert!(!installer.revoke("notes", "audio.record").unwrap());
    installer.grant("notes", "audio.record").unwrap();
    assert!(installer.revoke("notes", "audio.record").unwrap());

    for name in ["..", "../config", "/tmp", "init", "nope"] {
        installer.remove(name).unwrap_err();
    }
    installer.remove("notes").unwrap();
    assert!(w.settings().packages.is_empty());
    assert!(Lock::load(&w.paths).packages.is_empty());
    assert_eq!(w.installed(), Vec::<String>::new());
    assert!(w.config.is_file());
}

#[test]
fn network_access_makes_a_combination_risky() {
    let risky = |caps: &[&str]| {
        let caps: Vec<String> = caps.iter().map(|cap| (*cap).to_owned()).collect();
        risky_combinations(&caps).len()
    };
    assert_eq!(
        risky(&["input.keyboard", "screen.capture", "audio.record"]),
        0
    );
    assert_eq!(risky(&["net:a.com"]), 0);
    assert_eq!(risky(&["net:a.com", "process.spawn:ls"]), 1);
    assert_eq!(
        risky(&["net:*", "input.keyboard", "screen.capture", "audio.record"]),
        3
    );
}
