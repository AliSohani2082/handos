//! `handos pkg add|remove|update|list`, `handos grant` and `handos revoke`.

use std::{path::Path, process::ExitCode};

use anyhow::{Result, anyhow};
use handos::{
    packages::{self, Installer, Lock, Manifest, Updated, risky_combinations},
    project::Project,
};

use crate::{
    client::Client,
    scripts_cmd::{clean, out},
};

/// Commits are shown this short.
const SHORT: usize = 12;

/// An installer for the project of the settings file `config`.
struct Packages<'a> {
    project: Project,
    config: &'a Path,
}

impl<'a> Packages<'a> {
    fn open(config: &'a Path) -> Result<Self> {
        Ok(Self {
            project: Project::open(config)?,
            config,
        })
    }

    fn installer(&self) -> Installer<'_> {
        Installer {
            paths: &self.project.paths,
            config: self.config,
        }
    }
}

/// Error text holds what Git and the package's author wrote.
fn failed(error: packages::Error) -> anyhow::Error {
    anyhow!(clean(&error.to_string()))
}

fn short(commit: &str) -> &str {
    commit.get(..SHORT).unwrap_or(commit)
}

/// The daemon keeps running what it loaded until it is told to load again.
fn suggest_apply() {
    if Client::connect().is_ok() {
        out("run `handos apply` to load the change");
    }
}

fn warn_risky(capabilities: &[String]) {
    for risk in risky_combinations(capabilities) {
        out(format_args!("! dangerous combination: {risk}"));
    }
}

fn warn_gestures(manifest: &Manifest) {
    if !manifest.gestures.is_empty() {
        out("note: the package brings gesture samples, which are not supported yet");
    }
}

fn print_grant(name: &str, capability: &str) {
    out(clean(&format!("  handos grant {name} '{capability}'")));
}

pub fn add(config: &Path, spec: &str) -> Result<ExitCode> {
    let packages = Packages::open(config)?;
    let added = packages.installer().add(spec).map_err(failed)?;
    let manifest = &added.manifest;
    out(clean(&format!(
        "installed {} {} (commit {})",
        manifest.name,
        manifest.version,
        short(&added.commit)
    )));
    if !manifest.description.is_empty() {
        out(clean(&format!("  {}", manifest.description)));
    }
    warn_gestures(manifest);
    if manifest.capabilities.is_empty() {
        out("it asks for no capabilities");
    } else {
        out("it asks for:");
        for capability in &manifest.capabilities {
            out(clean(&format!("  {capability}")));
        }
        warn_risky(&manifest.capabilities);
        out("nothing is granted yet; to allow something:");
        for capability in &manifest.capabilities {
            print_grant(&manifest.name, capability);
        }
    }
    suggest_apply();
    Ok(ExitCode::SUCCESS)
}

pub fn remove(config: &Path, name: &str) -> Result<ExitCode> {
    let packages = Packages::open(config)?;
    packages.installer().remove(name).map_err(failed)?;
    out(format_args!("removed {name}"));
    suggest_apply();
    Ok(ExitCode::SUCCESS)
}

/// Updates one package or all of them; one that fails does not stop the others.
pub fn update(config: &Path, name: Option<&str>) -> Result<ExitCode> {
    let packages = Packages::open(config)?;
    let installer = packages.installer();
    let names: Vec<String> = match name {
        Some(name) => vec![name.to_owned()],
        None => installer
            .settings()
            .map_err(failed)?
            .packages
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
    };
    if names.is_empty() {
        out("no packages installed");
        return Ok(ExitCode::SUCCESS);
    }
    let mut exit = ExitCode::SUCCESS;
    let mut changed = false;
    for name in names {
        match installer.update(&name) {
            Ok(Updated::Current { commit }) => {
                out(format_args!("{name}: up to date ({})", short(&commit)));
            }
            Ok(Updated::Replaced {
                manifest,
                commit,
                previous,
                added,
                dropped,
                revoked,
            }) => {
                changed = true;
                let from = previous.map_or_else(String::new, |old| format!("{old} -> "));
                out(clean(&format!(
                    "{name}: {from}{} (commit {})",
                    manifest.version,
                    short(&commit)
                )));
                warn_gestures(&manifest);
                for capability in &dropped {
                    out(clean(&format!("  no longer asks for {capability}")));
                }
                for capability in &revoked {
                    out(clean(&format!("  its grant for {capability} was removed")));
                }
                for capability in &added {
                    out(clean(&format!("  now asks for {capability} (not granted)")));
                }
                if !added.is_empty() {
                    warn_risky(&manifest.capabilities);
                    out("to allow something new:");
                    for capability in &added {
                        print_grant(&name, capability);
                    }
                }
            }
            Err(err) => {
                eprintln!("handos: {name}: {}", clean(&err.to_string()));
                exit = ExitCode::FAILURE;
            }
        }
    }
    if changed {
        suggest_apply();
    }
    Ok(exit)
}

pub fn list(config: &Path) -> Result<ExitCode> {
    let packages = Packages::open(config)?;
    let settings = packages.installer().settings().map_err(failed)?;
    if settings.packages.is_empty() {
        out("no packages installed; add one with `handos pkg add <git-url>`");
        return Ok(ExitCode::SUCCESS);
    }
    let lock = Lock::load(&packages.project.paths);
    for (name, listed) in &settings.packages {
        let manifest = Manifest::installed(name, &packages.project.package_dir(name));
        let version = manifest.as_ref().map_or("?", |m| m.version.as_str());
        let commit = lock
            .packages
            .get(name)
            .map_or("unknown commit", |locked| short(&locked.commit));
        let rev = listed
            .rev
            .as_ref()
            .map_or_else(String::new, |rev| format!("@{rev}"));
        let off = if listed.enabled { "" } else { "  (disabled)" };
        out(clean(&format!(
            "{name} {version}  {commit}  {}{rev}{off}",
            listed.source
        )));
        if !listed.allow.is_empty() {
            out(clean(&format!("  allowed: {}", listed.allow.join(", "))));
        }
        match manifest {
            Ok(manifest) => {
                let missing: Vec<&str> = manifest
                    .capabilities
                    .iter()
                    .filter(|cap| !listed.allow.contains(cap))
                    .map(String::as_str)
                    .collect();
                if !missing.is_empty() {
                    out(clean(&format!("  not granted: {}", missing.join(", "))));
                }
                warn_risky(&listed.allow);
            }
            Err(err) => {
                out(clean(&format!("  {err}")));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn grant(config: &Path, name: &str, capability: &str) -> Result<ExitCode> {
    let packages = Packages::open(config)?;
    let installer = packages.installer();
    if !installer.grant(name, capability).map_err(failed)? {
        out(clean(&format!("{name} already has {capability}")));
        return Ok(ExitCode::SUCCESS);
    }
    out(clean(&format!("{name} may now use {capability}")));
    let settings = installer.settings().map_err(failed)?;
    if !settings.ceilings().allows(capability) {
        out("note: `permissions:` in handos.yaml still switches it off for every script");
    }
    if let Some(listed) = settings.package(name) {
        warn_risky(&listed.allow);
    }
    suggest_apply();
    Ok(ExitCode::SUCCESS)
}

pub fn revoke(config: &Path, name: &str, capability: &str) -> Result<ExitCode> {
    let packages = Packages::open(config)?;
    if packages
        .installer()
        .revoke(name, capability)
        .map_err(failed)?
    {
        out(clean(&format!("{name} may no longer use {capability}")));
        suggest_apply();
    } else {
        out(clean(&format!("{name} did not have {capability}")));
    }
    Ok(ExitCode::SUCCESS)
}
