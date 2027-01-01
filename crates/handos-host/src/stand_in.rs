//! Services without devices, network or clock: sounds are written down, the microphone hears a
//! made-up voice, and providers and web addresses give prepared answers.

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

impl State {
    /// The next prepared answer of this name.
    fn answer(&mut self, name: &str) -> Option<Value> {
        let answers = self.answers.get_mut(name)?;
        if answers.len() > 1 {
            Some(answers.remove(0))
        } else {
            answers.first().cloned()
        }
    }
}

/// How loud the made-up voice is, 0 to 1: something like syllables.
fn loudness(seconds: f32) -> f32 {
    0.45 + 0.3 * (seconds * 19.0).sin() * (seconds * 5.3).cos()
}

/// A sample of the made-up voice: somebody who hums.
fn voice(seconds: f32) -> f32 {
    let turn = seconds * 140.0 * std::f32::consts::TAU;
    let hum: f32 = [(1.0, 0.5), (2.0, 0.3), (3.0, 0.15), (5.0, 0.05)]
        .map(|(overtone, share)| share * (turn * overtone).sin())
        .iter()
        .sum();
    hum * loudness(seconds)
}

/// A prepared web page.
fn page(answer: &Value) -> Reply {
    let headers = answer["headers"].as_object().into_iter().flatten();
    Reply::Http {
        status: answer["status"].as_u64().unwrap_or(200) as u16,
        headers: headers
            .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
            .collect(),
        body: answer["body"].as_str().unwrap_or_default().into(),
    }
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
    /// `answers` are the providers', by `provider.method`, and those of the web, by a method and an
    /// address such as `GET https://example.com/`: `{"status": 200, "body": "…"}`. The last one of
    /// each stays.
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
            recording.meter.level.set(loudness(seconds));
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
                state.answer(&name).map(Reply::Json).ok_or_else(|| {
                    ApiError::new(
                        Code::ProviderError,
                        format!("nobody prepared an answer for {name}"),
                    )
                })
            }
            Job::Http(request) => {
                let name = format!("{} {}", request.method, request.url);
                state.answer(&name).as_ref().map(page).ok_or_else(|| {
                    ApiError::new(
                        Code::Unsupported,
                        format!("there is no network here, and nobody prepared {name}"),
                    )
                })
            }
            Job::Exec { .. } => Err(ApiError::new(
                Code::Unsupported,
                "there are no programs here",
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
            samples: (0..samples)
                .map(|i| voice(i as f32 / recording.sample_rate as f32))
                .collect(),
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

#[cfg(test)]
mod tests {
    use handos_model::service::HttpRequest;
    use serde_json::json;

    use super::*;

    fn ask(services: &StandIn, url: &str) -> Result<Reply, ApiError> {
        let request = HttpRequest {
            url: url.into(),
            method: "GET".into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: Duration::from_secs(1),
        };
        let (tell, told) = std::sync::mpsc::channel();
        let done: Done = Box::new(move |result| tell.send(result).unwrap());
        services.start(Id(1), Job::Http(request), done);
        services.tick(services.deadline().unwrap());
        told.try_recv().unwrap()
    }

    #[test]
    fn a_web_address_answers_only_what_was_prepared() {
        let answer = json!({ "status": 404, "headers": { "server": "none" }, "body": "gone" });
        let answers = BTreeMap::from([("GET https://example.com/".to_owned(), vec![answer])]);
        let services = StandIn::new(answers, None);
        let Ok(Reply::Http {
            status,
            headers,
            body,
        }) = ask(&services, "https://example.com/")
        else {
            panic!("no page");
        };
        assert_eq!((status, &body[..]), (404, &b"gone"[..]));
        assert_eq!(headers, [("server".to_owned(), "none".to_owned())]);
        assert!(ask(&services, "https://example.org/").is_err());
    }

    #[test]
    fn a_recording_is_as_long_as_it_took_and_can_be_heard() {
        let services = StandIn::default();
        let options = RecordOptions {
            max: Duration::from_secs(3),
            sample_rate: 16_000,
        };
        services.record(Id(1), options, Box::new(|_| ())).unwrap();
        services.tick(500_000);
        let clip = services.stop_recording(Id(1)).unwrap();
        assert_eq!(clip.samples.len(), 8_000);
        let peak = clip.samples.iter().fold(0.0_f32, |a, b| a.max(b.abs()));
        assert!((0.2..=1.0).contains(&peak), "{peak}");
    }
}
