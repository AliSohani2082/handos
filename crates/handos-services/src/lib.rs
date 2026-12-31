//! What scripts reach outside the canvas: HTTP, providers, sound, files and secrets.
//!
//! Jobs and audio run off the script thread. File reads and store writes follow the synchronous
//! methods of [`Services`].
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod audio;
mod exec;
mod files;
mod http;
mod images;
mod jobs;
mod process;
mod provider;
mod secrets;
mod store;
mod sync;
pub mod wav;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use handos_model::{
    ApiError, Id, Owner,
    item::ImageData,
    service::{AudioClip, Done, Job, Meter, RecordOptions, Services, Sound},
};
use serde_json::Value;

pub use audio::synth::Synth;

use crate::{
    audio::{microphone::Microphone, speaker::Speaker},
    images::Images,
    jobs::{Jobs, Work},
    provider::{Limits, Providers},
    secrets::Secrets,
    store::Store,
    sync::{Threads, lock},
};

/// How long dropping the services waits for processes and devices to end.
const FAREWELL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `~/.local/state/handos/store`.
    pub store_dir: PathBuf,
    /// `$XDG_RUNTIME_DIR/handos/blobs`.
    pub blob_dir: PathBuf,
    /// `~/.config/handos/secrets.yaml`.
    pub secrets_file: PathBuf,
    /// The `providers:` section of `handos.yaml`.
    pub providers: BTreeMap<String, Provider>,
    /// The longest recording allowed.
    pub audio_max: Duration,
    /// `false`: [`Services::play`] succeeds silently.
    pub sound: bool,
}

/// How to start a provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    pub command: Vec<String>,
    /// The secrets it gets, as environment variables of the same names.
    pub secrets: Vec<String>,
}

/// The services of the running daemon. Dropping it stops every thread and process it started.
pub struct HostServices {
    settings: Mutex<Settings>,
    jobs: Jobs,
    providers: Arc<Providers>,
    speaker: Speaker,
    microphone: Microphone,
    images: Images,
    store: Store,
    secrets: Arc<Secrets>,
    threads: Threads,
}

struct Settings {
    audio_max: Duration,
    sound: bool,
}

impl HostServices {
    pub fn new(config: Config) -> Self {
        files::clean_blobs(&config.blob_dir);
        let threads = Threads::default();
        let secrets = Arc::new(Secrets::new(config.secrets_file));
        Self {
            settings: Mutex::new(Settings {
                audio_max: config.audio_max,
                sound: config.sound,
            }),
            jobs: Jobs::new(threads.clone()),
            providers: Arc::new(Providers::new(
                config.providers,
                config.blob_dir,
                secrets.clone(),
                Limits::default(),
                threads.clone(),
            )),
            speaker: Speaker::new(threads.clone()),
            microphone: Microphone::new(threads.clone()),
            images: Images::default(),
            store: Store::new(config.store_dir),
            secrets,
            threads,
        }
    }

    /// `handos apply` read the settings again: stops the providers whose entry changed or is
    /// gone. Everything else goes on.
    pub fn reconfigure(&self, config: Config) {
        *lock(&self.settings) = Settings {
            audio_max: config.audio_max,
            sound: config.sound,
        };
        self.store.set_dir(config.store_dir);
        self.secrets.set_path(config.secrets_file);
        self.providers
            .reconfigure(config.providers, config.blob_dir);
    }
}

impl Drop for HostServices {
    fn drop(&mut self) {
        self.jobs.close();
        self.microphone.close();
        self.speaker.close();
        self.providers.close();
        if !self.threads.wait(FAREWELL) {
            tracing::warn!("a service is still busy and is left behind");
        }
    }
}

impl Services for HostServices {
    fn start(&self, id: Id, job: Job, done: Done) {
        let (timeout, work): (Duration, Work) = match job {
            Job::Http(request) => (
                request.timeout,
                Box::new(move |abort, deadline| http::run(request, abort, deadline)),
            ),
            Job::Provider(call) => {
                let providers = self.providers.clone();
                (
                    call.timeout,
                    Box::new(move |abort, _| providers.call(call, abort)),
                )
            }
            Job::Exec {
                command,
                args,
                timeout,
            } => (
                timeout,
                Box::new(move |abort, _| exec::run(&command, &args, abort)),
            ),
        };
        self.jobs.start(id, timeout, work, done);
    }

    fn cancel(&self, id: Id) {
        self.jobs.cancel(id);
        self.microphone.cancel(id);
    }

    fn record(&self, id: Id, options: RecordOptions, done: Done) -> Result<Meter, ApiError> {
        let max = options.max.min(lock(&self.settings).audio_max);
        self.microphone
            .record(id, RecordOptions { max, ..options }, done)
    }

    fn stop_recording(&self, id: Id) -> Result<Arc<AudioClip>, ApiError> {
        self.microphone.stop(id)
    }

    fn play(&self, sound: Sound, owner: Owner) -> Result<(), ApiError> {
        if !lock(&self.settings).sound {
            return Ok(());
        }
        if let Sound::Note(note) = &sound {
            tracing::debug!(pitch = note.pitch, "note");
        }
        self.speaker.play(sound, owner)
    }

    fn silence(&self, owner: Owner) {
        self.speaker.silence(owner);
    }

    fn load_image(&self, path: &Path) -> Result<Arc<ImageData>, ApiError> {
        self.images.load(path)
    }

    fn store_get(&self, package: &str, key: &str) -> Result<Option<Value>, ApiError> {
        self.store.get(package, key)
    }

    fn store_set(&self, package: &str, key: &str, value: Option<Value>) -> Result<(), ApiError> {
        self.store.set(package, key, value)
    }

    fn secret(&self, name: &str) -> Result<Option<String>, ApiError> {
        self.secrets.get(name)
    }
}

#[cfg(test)]
mod tests;
