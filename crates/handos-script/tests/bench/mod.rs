//! Drives a runtime without a host, a clock or services: tests say what the hands do and look at
//! what the scripts asked for.
#![allow(dead_code)] // Not every test file uses all of it.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};

use handos_model::{
    ApiError, Command, HostEvent, Id, Ids, Owner, Role, Snapshot,
    command::{DesktopAction, GrabSpec, TargetSpec},
    event::{Detail, GrabEvent, GrabPhase, Phase, Reply, TargetEvent, TargetPhase, TriggerEvent},
    item::{ImageData, ItemSpec, Prop},
    service::{AudioClip, Done, Job, Meter, RecordOptions, Services, Sound},
    snapshot::{ItemView, OutputView},
    trigger::Listen,
};
use handos_script::{Bundle, Ceilings, Limits, LoadError, Notice, Options, Runtime, World};
use serde_json::Value;

/// Services that do nothing by themselves: a test answers for them.
#[derive(Default)]
pub struct Fake {
    pub state: Mutex<FakeState>,
}

#[derive(Default)]
pub struct FakeState {
    pub jobs: Vec<(Id, Job)>,
    pub waiting: HashMap<Id, Done>,
    pub recordings: Vec<(Id, RecordOptions, Meter)>,
    pub stopped: Vec<Id>,
    pub cancelled: Vec<Id>,
    pub played: Vec<(Sound, Owner)>,
    pub silenced: Vec<Owner>,
    pub store: HashMap<(String, String), Value>,
    pub images: Vec<String>,
}

impl Fake {
    pub fn with<T>(&self, f: impl FnOnce(&mut FakeState) -> T) -> T {
        f(&mut self.state.lock().unwrap())
    }

    /// Finishes the job or recording `id`.
    pub fn finish(&self, id: Id, result: Result<Reply, ApiError>) {
        let done = self.with(|s| s.waiting.remove(&id)).expect("nobody waits");
        done(result);
    }

    pub fn last_job(&self) -> (Id, Job) {
        self.with(|s| s.jobs.last().cloned()).expect("no job")
    }

    /// Answers the newest job with JSON.
    pub fn answer(&self, json: Value) {
        self.finish(self.last_job().0, Ok(Reply::Json(json)));
    }
}

impl Services for Fake {
    fn start(&self, id: Id, job: Job, done: Done) {
        self.with(|s| {
            s.jobs.push((id, job));
            s.waiting.insert(id, done);
        });
    }
    fn cancel(&self, id: Id) {
        self.with(|s| {
            s.waiting.remove(&id);
            s.cancelled.push(id);
        });
    }
    fn record(&self, id: Id, options: RecordOptions, done: Done) -> Result<Meter, ApiError> {
        let meter = Meter::default();
        self.with(|s| {
            s.recordings.push((id, options, meter.clone()));
            s.waiting.insert(id, done);
        });
        Ok(meter)
    }
    fn stop_recording(&self, id: Id) -> Result<Arc<AudioClip>, ApiError> {
        self.with(|s| {
            s.waiting.remove(&id);
            s.stopped.push(id);
        });
        Ok(Arc::new(AudioClip {
            sample_rate: 16_000,
            samples: vec![0.0; 8_000],
        }))
    }
    fn play(&self, sound: Sound, owner: Owner) -> Result<(), ApiError> {
        self.with(|s| s.played.push((sound, owner)));
        Ok(())
    }
    fn silence(&self, owner: Owner) {
        self.with(|s| s.silenced.push(owner));
    }
    fn load_image(&self, path: &Path) -> Result<Arc<ImageData>, ApiError> {
        self.with(|s| s.images.push(path.display().to_string()));
        Ok(Arc::new(ImageData::new(2, 1, vec![255; 8]).unwrap()))
    }
    fn store_get(&self, package: &str, key: &str) -> Result<Option<Value>, ApiError> {
        Ok(self.with(|s| s.store.get(&(package.into(), key.into())).cloned()))
    }
    fn store_set(&self, package: &str, key: &str, value: Option<Value>) -> Result<(), ApiError> {
        self.with(|s| {
            let key = (package.to_owned(), key.to_owned());
            match value {
                Some(value) => s.store.insert(key, value),
                None => s.store.remove(&key),
            }
        });
        Ok(())
    }
    fn secret(&self, name: &str) -> Result<Option<String>, ApiError> {
        Ok((name == "KEY").then(|| "s3cret".to_owned()))
    }
}

pub struct Bench {
    pub runtime: Runtime,
    pub world: World,
    pub snapshot: Snapshot,
    pub services: Arc<Fake>,
    /// Microseconds.
    pub now: u64,
    /// Every command so far, with the setup of each generation in its place.
    pub commands: Vec<Command>,
    pub notices: Vec<Notice>,
}

pub fn hand(role: Role, palm: [f32; 2]) -> handos_model::HandView {
    handos_model::snapshot::test_hand(role, palm)
}

fn family(groups: &HashMap<Id, Vec<Id>>, id: Id) -> Vec<Id> {
    let mut family = vec![id];
    for child in groups.get(&id).into_iter().flatten() {
        family.extend(self::family(groups, *child));
    }
    family
}

impl Bench {
    /// A runtime with nothing loaded and both hands open in front of the camera.
    pub fn empty(configure: impl FnOnce(&mut Options)) -> Self {
        let services = Arc::new(Fake::default());
        let world = World::default();
        let mut options = Options {
            services: services.clone(),
            ids: Ids::default(),
            world: world.clone(),
            // Programs under test are slow and computers that test them busy. The tests that are
            // about the limits set them.
            limits: Limits {
                hard_ms: 1000.0,
                ..Limits::default()
            },
            ceilings: Ceilings::default(),
            features: vec!["clipboard".into()],
            config: serde_json::json!({ "pointer": { "hand": "right", "scroll_gain": 1.0 } }),
            allow_eval: true,
        };
        configure(&mut options);
        let mut bench = Self {
            runtime: Runtime::new(options, Arc::new(|| {})),
            world,
            snapshot: Snapshot {
                seq: 1,
                hands: [
                    Some(hand(Role::Left, [400.0, 600.0])),
                    Some(hand(Role::Right, [1200.0, 600.0])),
                ],
                pointer: Some([800.0, 600.0]),
                outputs: vec![OutputView {
                    name: "eDP-1".into(),
                    rect: [0.0, 0.0, 1600.0, 1200.0],
                    primary: true,
                }],
                mode: "default".into(),
                ..Snapshot::default()
            },
            services,
            now: 1_000_000,
            commands: Vec::new(),
            notices: Vec::new(),
        };
        bench.publish();
        bench
    }

    pub fn publish(&mut self) {
        self.world.publish(self.snapshot.clone());
    }

    pub fn apply(&mut self, bundle: Bundle) -> Result<u32, LoadError> {
        let result = self.runtime.apply(bundle, self.now);
        self.settle();
        result
    }

    /// Applies `source` as the user's own script.
    pub fn load(source: &str) -> Result<Self, LoadError> {
        let mut bench = Self::empty(|_| {});
        bench.apply(Bundle::from_source(source))?;
        Ok(bench)
    }

    /// The same, for scripts that have to work.
    #[track_caller]
    pub fn new(source: &str) -> Self {
        match Self::load(source) {
            Ok(bench) => bench,
            Err(error) => panic!("{}\n{}", error.message, error.traceback),
        }
    }

    /// Runs turns until there is nothing left to do now.
    pub fn settle(&mut self) {
        let mut turns = 0;
        while self.runtime.step(self.now) {
            turns += 1;
            assert!(turns < 10_000, "the script never comes to rest");
        }
        for command in self.runtime.take_commands() {
            match command {
                Command::Swap { generation, setup } => {
                    self.commands.push(Command::Swap {
                        generation,
                        setup: Vec::new(),
                    });
                    self.commands.extend(setup);
                }
                command => self.commands.push(command),
            }
        }
        self.notices.append(&mut self.runtime.take_notices());
    }

    /// Lets time pass, stopping wherever a timer is due.
    pub fn advance(&mut self, seconds: f32) {
        let until = self.now + (seconds * 1e6) as u64;
        while let Some(due) = self.runtime.next_deadline().filter(|due| *due <= until) {
            self.now = self.now.max(due);
            self.settle();
        }
        self.now = until;
        self.settle();
    }

    /// Fails the test if a script raised an error since the last call.
    #[track_caller]
    pub fn no_errors(&mut self) {
        for notice in &self.notices {
            if let Notice::Error {
                message, traceback, ..
            } = notice
            {
                panic!("{message}\n{traceback}");
            }
        }
    }

    pub fn errors(&self) -> Vec<String> {
        self.notices
            .iter()
            .filter_map(|notice| match notice {
                Notice::Error { message, .. } => Some(message.clone()),
                _ => None,
            })
            .collect()
    }

    /// What the script printed.
    pub fn log(&self) -> Vec<String> {
        self.notices
            .iter()
            .filter_map(|notice| match notice {
                Notice::Log { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Takes everything printed so far.
    pub fn take_log(&mut self) -> Vec<String> {
        let log = self.log();
        self.notices.retain(|n| !matches!(n, Notice::Log { .. }));
        log
    }

    // ---- what was asked for ----

    pub fn listens(&self) -> Vec<&Listen> {
        self.commands
            .iter()
            .filter_map(|command| match command {
                Command::Listen(listen) => Some(listen),
                _ => None,
            })
            .collect()
    }

    /// The newest registration of the trigger that reads like `trigger`.
    #[track_caller]
    pub fn listen(&self, trigger: &str) -> Id {
        let listens = self.listens();
        let found = listens
            .iter()
            .rev()
            .find(|l| l.trigger.to_string() == trigger);
        found.map(|l| l.id).unwrap_or_else(|| {
            let known: Vec<_> = listens.iter().map(|l| l.trigger.to_string()).collect();
            panic!("nobody listens to {trigger}; there are {known:#?}")
        })
    }

    pub fn items(&self) -> Vec<&ItemSpec> {
        self.commands
            .iter()
            .filter_map(|command| match command {
                Command::Create(spec) => Some(spec),
                _ => None,
            })
            .collect()
    }

    /// The items that were created and not removed, by a command or with their owner.
    pub fn living(&self) -> Vec<Id> {
        let mut living: Vec<(Id, Owner)> = Vec::new();
        let mut groups: HashMap<Id, Vec<Id>> = HashMap::new();
        for command in &self.commands {
            match command {
                Command::Create(spec) => {
                    living.push((spec.id, spec.owner));
                    for prop in &spec.props {
                        if let Prop::Children(children) = prop {
                            groups.insert(spec.id, children.clone());
                        }
                    }
                }
                Command::Remove { id, .. } => {
                    let gone = family(&groups, *id);
                    living.retain(|(item, _)| !gone.contains(item));
                }
                Command::Own { id, owner } => {
                    let family = family(&groups, *id);
                    for item in living.iter_mut().filter(|(item, _)| family.contains(item)) {
                        item.1 = *owner;
                    }
                }
                Command::Release { owner, .. } => living.retain(|(_, of)| of != owner),
                Command::Swap { .. } => living.clear(),
                _ => {}
            }
        }
        living.into_iter().map(|(id, _)| id).collect()
    }

    pub fn texts(&self) -> Vec<String> {
        self.items()
            .iter()
            .flat_map(|spec| &spec.props)
            .filter_map(|prop| match prop {
                Prop::Text(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn grabs(&self) -> Vec<&GrabSpec> {
        self.commands
            .iter()
            .filter_map(|command| match command {
                Command::Grab(spec) => Some(spec),
                _ => None,
            })
            .collect()
    }

    pub fn targets(&self) -> Vec<&TargetSpec> {
        self.commands
            .iter()
            .filter_map(|command| match command {
                Command::Target(spec) => Some(spec),
                _ => None,
            })
            .collect()
    }

    pub fn actions(&self) -> Vec<String> {
        self.commands
            .iter()
            .filter_map(|command| match command {
                Command::Desktop { action, .. } => Some(format!("{action:?}")),
                _ => None,
            })
            .collect()
    }

    pub fn toasts(&self) -> Vec<String> {
        self.commands
            .iter()
            .filter_map(|command| match command {
                Command::Toast { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// The newest desktop action that waits for an answer.
    #[track_caller]
    pub fn asked(&self) -> (Id, DesktopAction) {
        self.commands
            .iter()
            .rev()
            .find_map(|command| match command {
                Command::Desktop {
                    reply: Some(id),
                    action,
                    ..
                } => Some((*id, action.clone())),
                _ => None,
            })
            .expect("nothing waits for the host")
    }

    // ---- what happens ----

    pub fn event(&mut self, event: HostEvent) {
        self.runtime.handle(event);
        self.settle();
    }

    pub fn trigger(&self, id: Id, phase: Phase, hand: Option<Role>) -> TriggerEvent {
        TriggerEvent {
            id,
            phase,
            hand,
            point: [500.0, 400.0],
            origin: [450.0, 400.0],
            score: 0.9,
            t_us: self.now,
            duration: 0.1,
            detail: None::<Detail>,
        }
    }

    /// The right hand does something to the newest trigger that reads like `trigger`.
    #[track_caller]
    pub fn does(&mut self, trigger: &str, phase: Phase) {
        let event = self.trigger(self.listen(trigger), phase, Some(Role::Right));
        self.event(HostEvent::Trigger(event));
    }

    /// A thirtieth of a second later there is a new frame.
    pub fn frame(&mut self) {
        self.advance(1.0 / 30.0);
        self.snapshot.seq += 1;
        self.publish();
        self.event(HostEvent::Frame);
    }

    pub fn grab(&mut self, index: usize, phase: GrabPhase) {
        let spec = self.grabs()[index];
        let event = GrabEvent {
            id: spec.id,
            item: spec.item,
            hand: Role::Left,
            phase,
            at: [300.0, 200.0],
            target: None,
        };
        self.event(HostEvent::Grab(event));
    }

    pub fn target_event(&mut self, index: usize, item: Id, phase: TargetPhase) {
        let id = self.targets()[index].id;
        self.event(HostEvent::Target(TargetEvent {
            id,
            item,
            hand: Role::Left,
            phase,
            at: [300.0, 200.0],
        }));
    }

    pub fn reply(&mut self, id: Id, result: Result<Reply, ApiError>) {
        self.event(HostEvent::Reply { id, result });
    }

    pub fn mode(&mut self, name: &str, previous: &str) {
        self.snapshot.mode = name.into();
        self.publish();
        self.event(HostEvent::Mode {
            name: name.into(),
            previous: previous.into(),
        });
    }

    /// Shows an item to scripts as the host would after drawing it.
    pub fn show(&mut self, id: Id, at: [f32; 2], size: [f32; 2]) {
        let view = ItemView {
            at,
            bounds: [
                at[0] - size[0] / 2.0,
                at[1] - size[1] / 2.0,
                size[0],
                size[1],
            ],
            visible: true,
            ..ItemView::default()
        };
        self.snapshot.items.insert(id, view);
        self.publish();
    }
}
