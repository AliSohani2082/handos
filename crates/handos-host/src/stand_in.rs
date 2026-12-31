//! Services without devices, network or clock: sounds are written down, the microphone hears a
//! made-up voice, and providers give prepared answers.

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use handos_model::{
    ApiError, Code, Id, Owner,
    event::Reply,
    item::ImageData,
    service::{AudioClip, Done, Job, Meter, RecordOptions, Services, Sound},
};
use serde_json::Value;

/// How long a provider thinks.
const THINKS_US: u64 = 700_000;

#[derive(Default)]
pub struct StandIn {
    state: Mutex<State>,
    /// Decodes images, if there is one.
    images: Option<Arc<dyn Services>>,
}

#[derive(Default)]
struct State {
    now_us: u64,
    answers: BTreeMap<String, Vec<Value>>,
    heard: Vec<(u64, Heard)>,
    jobs: Vec<Job>,
    waiting: HashMap<Id, Waiting>,
    recordings: HashMap<Id, Recording>,
    store: HashMap<(String, String), Value>,
}

/// What reached the speaker.
#[derive(Clone, Debug)]
pub enum Heard {
    Sound(Sound, Owner),
    /// See [`Services::silence`].
    Silence(Owner),
}

struct Waiting {
    due_us: u64,
    done: Done,
    result: Result<Reply, ApiError>,
}

struct Recording {
    since_us: u64,
    sample_rate: u32,
    meter: Meter,
}

impl StandIn {
    /// `answers` are the providers', by `provider.method`; the last one of each stays.
    pub fn new(answers: BTreeMap<String, Vec<Value>>, images: Option<Arc<dyn Services>>) -> Self {
        Self {
            state: Mutex::new(State {
                answers,
                ..State::default()
            }),
            images,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Everything for the speaker so far, with its time.
    pub fn heard(&self) -> Vec<(u64, Heard)> {
        self.state().heard.clone()
    }

    fn hear(&self, heard: Heard) {
        let mut state = self.state();
        let now_us = state.now_us;
        state.heard.push((now_us, heard));
    }

    /// Every job so far.
    pub fn jobs(&self) -> Vec<Job> {
        self.state().jobs.clone()
    }

    /// When the next answer is ready.
    pub(crate) fn deadline(&self) -> Option<u64> {
        self.state().waiting.values().map(|w| w.due_us).min()
    }

    /// Moves the clock on and gives the answers that are ready by now.
    pub(crate) fn tick(&self, now_us: u64) {
        let mut state = self.state();
        state.now_us = now_us;
        for recording in state.recordings.values() {
            let seconds = now_us.saturating_sub(recording.since_us) as f32 * 1e-6;
            // Something like syllables.
            let level = 0.45 + 0.3 * (seconds * 19.0).sin() * (seconds * 5.3).cos();
            recording.meter.level.set(level);
            recording.meter.elapsed.set(seconds);
        }
        let due = |waiting: &mut Waiting| waiting.due_us <= now_us;
        let ready: Vec<Waiting> = state
            .waiting
            .extract_if(|_, waiting| due(waiting))
            .map(|(_, waiting)| waiting)
            .collect();
        drop(state);
        for Waiting { done, result, .. } in ready {
            done(result);
        }
    }
}

impl Services for StandIn {
    fn start(&self, id: Id, job: Job, done: Done) {
        let mut state = self.state();
        let result = match &job {
            Job::Provider(call) => {
                let name = format!("{}.{}", call.provider, call.method);
                match state.answers.get_mut(&name) {
                    Some(answers) if answers.len() > 1 => Ok(Reply::Json(answers.remove(0))),
                    Some(answers) if answers.len() == 1 => Ok(Reply::Json(answers[0].clone())),
                    _ => Err(ApiError::new(
                        Code::ProviderError,
                        format!("nobody prepared an answer for {name}"),
                    )),
                }
            }
            Job::Http(_) | Job::Exec { .. } => Err(ApiError::new(
                Code::Unsupported,
                "there is no network and there are no programs here",
            )),
        };
        let due_us = state.now_us + THINKS_US;
        state.jobs.push(job);
        let waiting = Waiting {
            due_us,
            done,
            result,
        };
        state.waiting.insert(id, waiting);
    }

    fn cancel(&self, id: Id) {
        let mut state = self.state();
        state.waiting.remove(&id);
        state.recordings.remove(&id);
    }

    fn record(&self, id: Id, options: RecordOptions, done: Done) -> Result<Meter, ApiError> {
        let mut state = self.state();
        let meter = Meter::default();
        let recording = Recording {
            since_us: state.now_us,
            sample_rate: options.sample_rate,
            meter: meter.clone(),
        };
        let full = Waiting {
            due_us: state.now_us + options.max.as_micros() as u64,
            done,
            result: Ok(Reply::Done),
        };
        state.recordings.insert(id, recording);
        state.waiting.insert(id, full);
        Ok(meter)
    }

    fn stop_recording(&self, id: Id) -> Result<Arc<AudioClip>, ApiError> {
        let mut state = self.state();
        state.waiting.remove(&id);
        let recording = state
            .recordings
            .remove(&id)
            .ok_or_else(|| ApiError::new(Code::InvalidArgument, "it does not record"))?;
        let lasted = Duration::from_micros(state.now_us.saturating_sub(recording.since_us));
        let samples = (lasted.as_secs_f32() * recording.sample_rate as f32) as usize;
        Ok(Arc::new(AudioClip {
            sample_rate: recording.sample_rate,
            samples: vec![0.0; samples],
        }))
    }

    fn play(&self, sound: Sound, owner: Owner) -> Result<(), ApiError> {
        self.hear(Heard::Sound(sound, owner));
        Ok(())
    }

    fn silence(&self, owner: Owner) {
        self.hear(Heard::Silence(owner));
    }

    fn load_image(&self, path: &Path) -> Result<Arc<ImageData>, ApiError> {
        match &self.images {
            Some(images) => images.load_image(path),
            None => ImageData::new(2, 2, vec![255; 16])
                .map(Arc::new)
                .ok_or_else(|| ApiError::new(Code::Unsupported, "there are no images here")),
        }
    }

    fn store_get(&self, package: &str, key: &str) -> Result<Option<Value>, ApiError> {
        let key = (package.to_owned(), key.to_owned());
        Ok(self.state().store.get(&key).cloned())
    }

    fn store_set(&self, package: &str, key: &str, value: Option<Value>) -> Result<(), ApiError> {
        let key = (package.to_owned(), key.to_owned());
        let store = &mut self.state().store;
        match value {
            Some(value) => store.insert(key, value),
            None => store.remove(&key),
        };
        Ok(())
    }

    fn secret(&self, _name: &str) -> Result<Option<String>, ApiError> {
        Ok(None)
    }
}
