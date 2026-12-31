//! What the script thread needs from outside the canvas: network, providers, sound, files.
//! `handos-services` implements it; tests use their own.

use std::{path::Path, sync::Arc, time::Duration};

use serde_json::Value;

use crate::{ApiError, Id, Owner, event::Reply, item::ImageData, signal::Cell};

/// Called once, from any thread, when an async job ends. Never after [`Services::cancel`]
/// returned.
pub type Done = Box<dyn FnOnce(Result<Reply, ApiError>) + Send>;

pub trait Services: Send + Sync {
    /// Queues blocking work on an I/O worker.
    fn start(&self, id: Id, job: Job, done: Done);

    /// Gives up on a job or a recording: closes the connection, tells the provider, kills the
    /// process, stops the microphone. Unknown ids are ignored.
    fn cancel(&self, id: Id);

    /// Opens the microphone. `done` is called with [`Reply::Done`] when `max` is reached.
    fn record(&self, id: Id, options: RecordOptions, done: Done) -> Result<Meter, ApiError>;

    /// Closes the microphone and returns what it heard. Also works, once, after `max` ended the
    /// recording by itself.
    fn stop_recording(&self, id: Id) -> Result<Arc<AudioClip>, ApiError>;

    /// Starts a sound and returns at once. The first call opens the audio device.
    fn play(&self, sound: Sound, owner: Owner) -> Result<(), ApiError>;

    /// Fades out what `owner` plays. The notes of a process ring out, for they end by themselves
    /// soon; a generation takes everything along, that of its processes included.
    fn silence(&self, owner: Owner);

    /// Reads and decodes a PNG or JPEG file.
    fn load_image(&self, path: &Path) -> Result<Arc<ImageData>, ApiError>;

    /// `package`'s stored value for `key`.
    fn store_get(&self, package: &str, key: &str) -> Result<Option<Value>, ApiError>;
    /// `None` deletes the key.
    fn store_set(&self, package: &str, key: &str, value: Option<Value>) -> Result<(), ApiError>;

    /// From `secrets.yaml`, or the environment variable `HANDOS_SECRET_<NAME>`.
    fn secret(&self, name: &str) -> Result<Option<String>, ApiError>;
}

#[derive(Clone, Debug)]
pub enum Job {
    /// Answers with [`Reply::Http`].
    Http(HttpRequest),
    /// Answers with [`Reply::Json`].
    Provider(ProviderCall),
    /// Answers with [`Reply::Exec`].
    Exec {
        command: String,
        args: Vec<String>,
        timeout: Duration,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct HttpRequest {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout: Duration,
}

#[derive(Clone, Debug)]
pub struct ProviderCall {
    /// A key of `providers:` in `handos.yaml`.
    pub provider: String,
    pub method: String,
    /// JSON parameters. `{"$blob": n}` stands for `blobs[n]`: the service writes it to a private
    /// file under `blobs/`, puts that file's description in its place and deletes it when the
    /// call ends.
    pub params: Value,
    pub blobs: Vec<Blob>,
    pub timeout: Duration,
}

#[derive(Clone, Debug)]
pub enum Blob {
    Audio(Arc<AudioClip>),
    Image(Arc<ImageData>),
}

/// Mono samples in -1..=1, kept in memory.
#[derive(Clone, PartialEq)]
pub struct AudioClip {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

impl AudioClip {
    pub fn seconds(&self) -> f32 {
        self.samples.len() as f32 / self.sample_rate.max(1) as f32
    }
}

impl std::fmt::Debug for AudioClip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "AudioClip({:.2} s at {} Hz)",
            self.seconds(),
            self.sample_rate
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecordOptions {
    pub max: Duration,
    pub sample_rate: u32,
}

/// A recording's live values, read by `rec.level` and `rec.elapsed`.
#[derive(Clone, Debug, Default)]
pub struct Meter {
    /// Loudness, 0..=1.
    pub level: Cell,
    /// Seconds.
    pub elapsed: Cell,
}

#[derive(Clone, Debug)]
pub enum Sound {
    Note(Note),
    Clip { clip: Arc<AudioClip>, gain: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub voice: Voice,
    /// Frequency in Hz.
    pub pitch: f32,
    /// Loudness, 0..=1.
    pub gain: f32,
    /// -1 left, 0 centre, 1 right.
    pub pan: f32,
    /// Seconds until it has faded away.
    pub decay: f32,
    /// 0 dull to 1 bright.
    pub bright: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Voice {
    /// A plucked string.
    #[default]
    String,
    /// A struck bell.
    Bell,
    /// A plain tone.
    Sine,
}
