//! The daemon's side of the script thread: what it runs, and what becomes of its output.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use calloop::{
    channel,
    timer::{TimeoutAction, Timer},
};
use handos::{
    project::{Project, ProjectError},
    settings::Settings,
};
use handos_model::{Command, Ids, Owner, Role, command::Level};
use handos_platform::Features;
use handos_script::{
    BindingReport, Bundle, LoadError, Notice, Options, Report, Runtime, Scripts, World, std_lib,
};
use handos_services::HostServices;
use serde_json::{Map, Value, json};

use super::Daemon;
use crate::{
    clock::Clock,
    control::{self, RpcError},
    notice,
};

/// The scripts did not load.
const LOAD_FAILED: i64 = -32001;
/// `scripts.eval` ran into an error.
const EVAL_FAILED: i64 = -32002;
/// `control.eval` is off.
const EVAL_OFF: i64 = -32003;

/// A daemon that dies this soon after an apply starts with the scripts before.
const PROBATION: Duration = Duration::from_secs(5);
/// A turn may take 50 ms. After this many seconds a library function hangs.
const HANGS_S: f32 = 2.0;
/// A replay goes on after so many turns, even if a script always has more to do.
const TURNS: usize = 200;
/// Scripts that stop their thread twice within this time are not started a third time.
const DEAD_AGAIN: Duration = Duration::from_secs(60);

/// Who waits for an answer on the control socket.
pub(super) struct Caller {
    pub conn: u64,
    /// `None` for a notification, which gets no answer.
    pub id: Option<Value>,
}

/// From the script thread, in order.
pub(super) enum Message {
    /// What scripts asked for and said in one turn.
    Turn(Vec<Command>, Vec<Notice>),
    Loaded(Box<Loaded>),
    /// Everything that was sent before [`Deck::ask`] has had its effect. With it comes the time of
    /// the next timer.
    Answered(Option<u64>),
    Report(Viewer, Option<Report>),
}

pub(super) struct Loaded {
    caller: Option<Caller>,
    load: Load,
    result: Result<Running, LoadError>,
    /// What was tried first, when the daemon starts.
    failures: Vec<LoadError>,
    /// The settings that took effect with the scripts.
    settings: Option<Settings>,
}

struct Running {
    generation: u32,
    packages: Vec<String>,
    /// It is new and has to prove itself.
    recorded: bool,
}

#[derive(Clone)]
pub(super) enum Load {
    /// The daemon starts: the user's scripts, or the last ones that worked.
    Start,
    /// The script thread died: something that is known to work.
    Safe,
    Apply(Option<PathBuf>),
    Rollback,
    Preview(Option<PathBuf>),
    StopPreview,
}

/// Who wants to see what is going on.
pub(super) enum Viewer {
    Caller(Caller),
    /// `inspect.subscribe` on this connection.
    Subscriber(u64),
}

/// Everything about scripts that the daemon keeps.
pub(super) struct Deck {
    scripts: Scripts,
    services: Arc<HostServices>,
    project: Project,
    world: World,
    ids: Ids,
    features: Features,
    clock: Clock,
    messages: channel::Sender<Message>,
    /// Answers of `scripts.eval` that are still to come.
    evals: HashMap<u64, Caller>,
    next_eval: u64,
    /// The first scripts have loaded, or failed to.
    started: bool,
    /// How many calls of [`Deck::ask`] have not been answered.
    asked: u32,
    /// The next timer of a script, as of the last answer.
    deadline: Option<u64>,
    pub generation: Option<u32>,
    pub packages: Vec<String>,
    /// The connection that asked for the running preview, which ends with it.
    pub preview: Option<u64>,
    settles: Option<Instant>,
    hangs: bool,
    died: Option<Instant>,
}

fn thread(
    settings: &Settings,
    services: &Arc<HostServices>,
    world: &World,
    ids: &Ids,
    features: Features,
    clock: &Clock,
    messages: &channel::Sender<Message>,
) -> Result<Scripts> {
    let options = Options {
        services: services.clone(),
        ids: ids.clone(),
        world: world.clone(),
        limits: settings.limits(),
        ceilings: settings.ceilings(),
        features: supported(features),
        config: settings.script_config(),
        allow_eval: settings.control.eval,
    };
    let (clock, messages) = (clock.clone(), messages.clone());
    let output = move |commands, notices| {
        let _ = messages.send(Message::Turn(commands, notices));
    };
    Scripts::spawn(options, move || clock.now(), output).context("start the script thread")
}

/// What `h.backend.supports` knows.
fn supported(features: Features) -> Vec<String> {
    let names = features.names().into_iter().filter(|(_, has)| *has);
    names.map(|(name, _)| name.into()).collect()
}

impl Deck {
    pub fn new(
        settings: &Settings,
        project: Project,
        world: World,
        features: Features,
        clock: Clock,
        messages: channel::Sender<Message>,
    ) -> Result<Self> {
        let services = Arc::new(HostServices::new(settings.services(&project.paths)));
        let ids = Ids::default();
        Ok(Self {
            scripts: thread(
                settings, &services, &world, &ids, features, &clock, &messages,
            )?,
            services,
            project,
            world,
            ids,
            features,
            clock,
            messages,
            evals: HashMap::new(),
            next_eval: 0,
            started: false,
            asked: 0,
            deadline: None,
            generation: None,
            packages: Vec::new(),
            preview: None,
            settles: None,
            hangs: false,
            died: None,
        })
    }

    pub fn send(&self, events: Vec<handos_model::HostEvent>) {
        self.scripts.send(events);
    }

    /// The desktop learns as well: a window manager or a keyboard may come after handOs.
    pub fn tell(&mut self, features: Features) {
        if self.features != features {
            self.features = features;
            let run = move |runtime: &mut Runtime, _| runtime.set_features(supported(features));
            self.scripts.run(run);
        }
    }

    /// Loads on the script thread; the answer comes as [`Message::Loaded`]. `settings` are those
    /// the new scripts run with, `before` those that hold if they do not load.
    pub fn load(&self, load: Load, caller: Option<Caller>, settings: Settings, before: Settings) {
        let project = self.project.clone();
        let services = self.services.clone();
        let messages = self.messages.clone();
        // Whatever is on probation has worked until now, and may be what a rollback wants.
        let worked = self.settles.is_some();
        self.scripts.run(move |runtime, now_us| {
            configure(runtime, &settings);
            let mut loader = Loader {
                runtime,
                project: &project,
                settings: &settings,
                worked,
                failures: Vec::new(),
                now_us,
            };
            let result = loader.run(&load);
            let failures = loader.failures;
            match &result {
                Ok(_) => services.reconfigure(settings.services(&project.paths)),
                Err(_) => configure(runtime, &before),
            }
            // The host takes over the new scripts before anybody hears that they run.
            let turn = Message::Turn(runtime.take_commands(), runtime.take_notices());
            let _ = messages.send(turn);
            let _ = messages.send(Message::Loaded(Box::new(Loaded {
                settings: result.is_ok().then_some(settings),
                caller,
                load,
                result,
                failures,
            })));
        });
    }

    /// The scripts are there and have answered, or never will.
    pub fn idle(&self) -> bool {
        self.started && (self.asked == 0 || self.hangs)
    }

    pub fn deadline(&self) -> Option<u64> {
        self.deadline
    }

    /// Lets the scripts take their turn; after all they want comes [`Message::Answered`].
    pub fn ask(&mut self) {
        if !self.scripts.alive() {
            return;
        }
        self.asked += 1;
        let messages = self.messages.clone();
        self.scripts.run(move |runtime, now_us| {
            for _ in 0..TURNS {
                if !runtime.step(now_us) {
                    break;
                }
            }
            let turn = Message::Turn(runtime.take_commands(), runtime.take_notices());
            let _ = messages.send(turn);
            let _ = messages.send(Message::Answered(runtime.next_deadline()));
        });
    }

    /// Asks for a report; it comes as [`Message::Report`].
    pub fn inspect(&self, viewer: Viewer) {
        let messages = self.messages.clone();
        self.scripts.run(move |runtime, _| {
            let _ = messages.send(Message::Report(viewer, runtime.inspect()));
        });
    }

    /// The daemon stops in good order, so nothing crashed.
    pub fn close(&mut self) {
        if self.settles.take().is_some() {
            settle(&self.project);
        }
    }
}

/// The newest scripts have proved themselves.
fn settle(project: &Project) {
    if let Err(error) = project.generations().settle() {
        tracing::warn!(%error, "cannot keep the scripts for a rollback");
    }
}

fn configure(runtime: &mut Runtime, settings: &Settings) {
    runtime.reconfigure(
        settings.limits(),
        settings.ceilings(),
        settings.control.eval,
    );
    runtime.set_config(settings.script_config());
}

fn unreadable(error: &ProjectError) -> LoadError {
    LoadError {
        message: error.to_string(),
        ..LoadError::default()
    }
}

fn names(bundle: &Bundle) -> Vec<String> {
    let names = bundle.packages.iter().map(|package| package.name.clone());
    names.collect()
}

/// Loads scripts, on their own thread.
struct Loader<'a> {
    runtime: &'a mut Runtime,
    project: &'a Project,
    settings: &'a Settings,
    /// The scripts on probation have worked until now.
    worked: bool,
    /// What was tried first and did not load.
    failures: Vec<LoadError>,
    now_us: u64,
}

impl Loader<'_> {
    fn run(&mut self, load: &Load) -> Result<Running, LoadError> {
        let saved = self.project.generations();
        match load {
            Load::Start if !saved.died_on_probation() => {
                match self.read(None).and_then(|bundle| self.apply(bundle, true)) {
                    Ok(running) => return Ok(running),
                    Err(error) => self.failures.push(error),
                }
                self.restore(saved.good())
                    .map_or_else(|| self.starter(), Ok)
            }
            Load::Start | Load::Safe => {
                self.failures.push(LoadError {
                    message: "handOs ended abruptly right after the last scripts were loaded; \
                              `handos apply` tries them again"
                        .into(),
                    ..LoadError::default()
                });
                let earlier = saved.earlier();
                // They have been blamed, once.
                if let Err(error) = saved.give_up() {
                    tracing::warn!(%error, "cannot remember which scripts ended handOs");
                }
                self.restore(earlier).map_or_else(|| self.starter(), Ok)
            }
            Load::Apply(path) => self
                .read(path.as_deref())
                .and_then(|bundle| self.apply(bundle, true)),
            Load::Rollback => self.restore(saved.earlier()).ok_or_else(|| {
                self.failures.pop().unwrap_or_else(|| LoadError {
                    message: "there are no earlier scripts to go back to".into(),
                    ..LoadError::default()
                })
            }),
            Load::Preview(path) => {
                let bundle = self.read(path.as_deref())?;
                Ok(Running {
                    generation: self.runtime.preview(&bundle, self.now_us)?,
                    packages: names(&bundle),
                    recorded: false,
                })
            }
            Load::StopPreview => {
                self.runtime.stop_preview(self.now_us)?;
                Ok(Running {
                    generation: self.runtime.generation().unwrap_or_default(),
                    packages: Vec::new(),
                    recorded: false,
                })
            }
        }
    }

    fn read(&self, path: Option<&Path>) -> Result<Bundle, LoadError> {
        let bundle = self.project.bundle(self.settings, path);
        bundle.map_err(|error| unreadable(&error))
    }

    fn apply(&mut self, bundle: Bundle, record: bool) -> Result<Running, LoadError> {
        let packages = names(&bundle);
        let copy = record.then(|| bundle.clone());
        let generation = self.runtime.apply(bundle, self.now_us)?;
        if record && self.worked {
            settle(self.project);
        }
        if let Some(Err(error)) = copy.map(|bundle| self.project.generations().record(&bundle)) {
            tracing::warn!(%error, "cannot save these scripts for a rollback");
        }
        Ok(Running {
            generation,
            packages,
            recorded: record,
        })
    }

    /// Runs the first of these saved scripts that loads. The history changes only when one does.
    fn restore(&mut self, saved: Vec<(String, Bundle)>) -> Option<Running> {
        for (id, bundle) in saved {
            match self.apply(self.project.restored(bundle, self.settings), false) {
                Ok(running) => {
                    if let Err(error) = self.project.generations().go_back(&id) {
                        tracing::warn!(%error, "cannot remember that these scripts run now");
                    }
                    return Some(running);
                }
                Err(error) => self.failures.push(error),
            }
        }
        None
    }

    fn starter(&mut self) -> Result<Running, LoadError> {
        self.apply(Bundle::from_source(std_lib::STARTER), false)
    }
}

fn refused(error: &LoadError) -> RpcError {
    RpcError {
        code: LOAD_FAILED,
        message: error.message.clone(),
        data: Some(json!({
            "package": error.package,
            "message": error.message,
            "traceback": error.traceback,
        })),
    }
}

impl Daemon {
    pub(super) fn hear(&mut self, message: Message) {
        match message {
            Message::Turn(commands, notices) => {
                self.host
                    .apply(commands, self.clock.now(), &mut self.desktop);
                for notice in notices {
                    self.note(notice);
                }
            }
            Message::Loaded(loaded) => self.loaded(*loaded),
            Message::Answered(deadline) => {
                self.deck.asked = self.deck.asked.saturating_sub(1);
                self.deck.deadline = deadline;
            }
            Message::Report(viewer, report) => {
                let state = self.state_json(report.as_ref());
                match viewer {
                    Viewer::Caller(caller) => self.answer(caller, Ok(state)),
                    Viewer::Subscriber(conn) => {
                        self.notify(conn, &control::notification("inspect", state));
                    }
                }
            }
        }
    }

    pub(super) fn answer(&mut self, caller: Caller, result: Result<Value, RpcError>) {
        if let Some(id) = &caller.id {
            self.reply(caller.conn, id, result);
        }
    }

    fn loaded(&mut self, loaded: Loaded) {
        self.deck.started = true;
        for error in &loaded.failures {
            tracing::error!(package = error.package, "{}", error.message);
            self.host
                .toast(&error.message, Level::Error, self.clock.now());
        }
        if let Some(settings) = loaded.settings {
            self.take_settings(settings);
        }
        let result = match loaded.result {
            Ok(running) => {
                let generation = running.generation;
                let preview = matches!(loaded.load, Load::Preview(_));
                if preview {
                    self.deck.preview = loaded.caller.as_ref().map(|caller| caller.conn);
                } else {
                    self.deck.preview = None;
                    if !matches!(loaded.load, Load::StopPreview) {
                        self.deck.packages.clone_from(&running.packages);
                    }
                }
                self.deck.generation = Some(generation);
                if running.recorded {
                    self.deck.settles = Some(Instant::now() + PROBATION);
                }
                tracing::info!(generation, preview, "scripts running");
                let changed = json!({ "generation": generation, "preview": preview });
                self.broadcast("generation.changed", changed);
                Ok(match loaded.load {
                    Load::StopPreview => json!({ "stopped": true }),
                    Load::Apply(_) => {
                        json!({ "generation": generation, "packages": running.packages })
                    }
                    _ => json!({ "generation": generation }),
                })
            }
            Err(error) => {
                if matches!(loaded.load, Load::StopPreview) {
                    self.deck.preview = None;
                }
                tracing::warn!(package = error.package, "not loaded: {}", error.message);
                Err(refused(&error))
            }
        };
        if let Some(caller) = loaded.caller {
            self.answer(caller, result);
        }
        // Whoever asked for the preview may have left while it loaded.
        if let Some(conn) = self.deck.preview
            && !self.conns.contains_key(&conn)
        {
            self.end_preview();
        }
    }

    fn note(&mut self, notice: Notice) {
        notice::log(&notice);
        if let Some((topic, params)) = notice::announcement(&notice) {
            self.broadcast(topic, params);
        }
        if let Notice::Evaluated { id, result } = notice
            && let Some(caller) = self.deck.evals.remove(&id)
        {
            let result = result
                .map(|value| json!({ "value": value }))
                .map_err(|message| RpcError::new(EVAL_FAILED, message));
            self.answer(caller, result);
        }
    }

    /// `scripts.*`; the answer may come later.
    pub(super) fn script_request(&mut self, caller: Caller, method: &str, params: &Value) {
        let path = params
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from);
        let load = match method {
            "scripts.eval" => return self.eval(caller, params),
            _ if path.as_ref().is_some_and(|path| !path.is_absolute()) => {
                let error = RpcError::params("expected an absolute path");
                return self.answer(caller, Err(error));
            }
            "scripts.apply" => Load::Apply(path),
            "scripts.rollback" => Load::Rollback,
            _ if params.get("stop").and_then(Value::as_bool) == Some(true) => Load::StopPreview,
            _ => Load::Preview(path),
        };
        let before = self.settings.clone();
        // Only an apply takes over what changed in `handos.yaml`.
        let settings = if matches!(load, Load::Apply(_)) {
            match Settings::load(&self.config_path) {
                Ok(settings) => settings,
                Err(error) => {
                    let error = LoadError {
                        message: error.to_string(),
                        ..LoadError::default()
                    };
                    return self.answer(caller, Err(refused(&error)));
                }
            }
        } else {
            before.clone()
        };
        self.deck.load(load, Some(caller), settings, before);
    }

    fn eval(&mut self, caller: Caller, params: &Value) {
        let Some(code) = params.get("code").and_then(Value::as_str) else {
            return self.answer(caller, Err(RpcError::params("expected {\"code\": \"…\"}")));
        };
        if !self.settings.control.eval {
            let error = RpcError::new(EVAL_OFF, "`control.eval` is off in handos.yaml");
            return self.answer(caller, Err(error));
        }
        let id = self.deck.next_eval;
        self.deck.next_eval += 1;
        self.deck.evals.insert(id, caller);
        let code = code.to_owned();
        let run = move |runtime: &mut Runtime, now_us| runtime.eval(&code, id, now_us);
        self.deck.scripts.run(run);
    }

    /// The connection is gone, and with it what it was looking at.
    pub(super) fn viewer_left(&mut self, conn: u64) {
        self.deck.evals.retain(|_, caller| caller.conn != conn);
        if self.deck.preview == Some(conn) {
            self.end_preview();
        }
    }

    /// Nobody looks at the preview any more.
    fn end_preview(&mut self) {
        tracing::info!("the preview ended");
        self.deck.preview = None;
        let settings = self.settings.clone();
        self.deck
            .load(Load::StopPreview, None, settings.clone(), settings);
    }

    /// `inspect.subscribe {hz}`: the state as a notification, until the connection closes.
    pub(super) fn subscribe_state(&mut self, conn: u64, params: &Value) -> Result<Value, RpcError> {
        let hz = params.get("hz").and_then(Value::as_f64).unwrap_or(5.0);
        if !(0.1..=30.0).contains(&hz) {
            return Err(RpcError::params("hz must be within 0.1..30"));
        }
        let every = Duration::from_secs_f64(1.0 / hz);
        let show = move |_, (): &mut (), daemon: &mut Self| {
            if daemon.conns.contains_key(&conn) {
                daemon.deck.inspect(Viewer::Subscriber(conn));
                TimeoutAction::ToDuration(every)
            } else {
                TimeoutAction::Drop
            }
        };
        self.handle
            .insert_source(Timer::from_duration(every), show)
            .map_err(|error| RpcError::failed(error.to_string()))?;
        Ok(json!({ "hz": hz }))
    }

    /// Looks after the script thread, a few times a second.
    pub(super) fn watch_scripts(&mut self) {
        if self
            .deck
            .settles
            .is_some_and(|settles| Instant::now() >= settles)
        {
            self.deck.settles = None;
            // On their own thread, because scripts that hang there prove nothing.
            let project = self.deck.project.clone();
            self.deck.scripts.run(move |_, _| settle(&project));
        }
        let hangs = self.deck.scripts.busy_for() > HANGS_S;
        if hangs && !self.deck.hangs {
            tracing::error!("the scripts hang; going to sleep");
            self.host.sleep(self.clock.now(), &mut self.desktop);
            let text = "The scripts hang, so handOs went to sleep";
            self.host.toast(text, Level::Error, self.clock.now());
            // For when they get on again.
            self.deck.scripts.run(|runtime, _| runtime.cancel_all());
        }
        self.deck.hangs = hangs;
        if !self.deck.scripts.alive() {
            self.revive();
        }
    }

    /// The script thread died, which only a bug in handOs can do. Another one takes over.
    fn revive(&mut self) {
        let again = self.deck.died.is_some_and(|at| at.elapsed() < DEAD_AGAIN);
        self.deck.died = Some(Instant::now());
        self.host.sleep(self.clock.now(), &mut self.desktop);
        let deck = &mut self.deck;
        let scripts = thread(
            &self.settings,
            &deck.services,
            &deck.world,
            &deck.ids,
            deck.features,
            &deck.clock,
            &deck.messages,
        );
        // The answers it owes will never come.
        (deck.asked, deck.deadline) = (0, None);
        match scripts {
            Ok(scripts) => deck.scripts = scripts,
            Err(error) => return tracing::error!("{error:#}"),
        }
        tracing::error!(again, "the script thread died");
        let settings = self.settings.clone();
        if again {
            let text = "The scripts stopped twice; `handos apply` starts them again";
            self.host.toast(text, Level::Error, self.clock.now());
        } else {
            self.deck.load(Load::Safe, None, settings.clone(), settings);
        }
    }

    /// The state `handos inspect` shows.
    fn state_json(&self, report: Option<&Report>) -> Value {
        let status = self.host.status();
        let bindings: HashMap<u64, &BindingReport> = report
            .into_iter()
            .flat_map(|report| &report.bindings)
            .map(|binding| (binding.id, binding))
            .collect();
        let mut triggers: Vec<Value> = Vec::new();
        let mut places: HashMap<u64, usize> = HashMap::new();
        for trigger in &status.triggers {
            let Some(binding) = bindings.get(&trigger.id.0) else {
                continue; // a grab or a wait
            };
            let active = trigger.state == "active";
            // `any` hand is two, and the better one counts.
            if let Some(&i) = places.get(&binding.id) {
                let seen = &mut triggers[i];
                let score = seen["score"].as_f64().unwrap_or(0.0);
                seen["score"] = json!(score.max(f64::from(trigger.score)));
                seen["active"] = json!(active || seen["active"] == true);
                continue;
            }
            places.insert(binding.id, triggers.len());
            triggers.push(json!({
                "trigger": binding.trigger,
                "place": binding.place,
                "mode": binding.mode,
                "score": trigger.score,
                "active": active,
                "live": handos_gesture::modes::level(&binding.mode, &status.live) > 0,
            }));
        }
        let owner = |owner: Owner| match owner {
            Owner::Host => "handOs".to_owned(),
            Owner::Generation(_) => "a binding".to_owned(),
            Owner::Process { process, .. } => report
                .and_then(|report| report.processes.iter().find(|p| p.id == process))
                .map_or_else(|| format!("process {process}"), |p| p.name.clone()),
        };
        let claims = status
            .claims
            .iter()
            .map(|(resource, by)| json!({ "resource": resource.to_string(), "owner": owner(*by) }));
        let hands = status.hands.iter().flatten().map(|hand| {
            let fingers = |values: &[f32; 5]| -> Map<String, Value> {
                let names = handos_model::Finger::ALL.map(|finger| finger.name().to_owned());
                names
                    .into_iter()
                    .zip(values.iter().map(|v| json!(v)))
                    .collect()
            };
            json!({
                "side": if hand.role == Role::Left { "left" } else { "right" },
                "quality": hand.quality.score(),
                "palm": hand.palm,
                "facing": hand.facing,
                "roll": hand.roll,
                "pinch": fingers(&hand.pinch),
                "extension": hand.extension.as_ref().map(fingers),
            })
        });
        json!({
            "mode": self.host.mode(),
            "asleep": self.host.asleep(),
            "generation": self.deck.generation,
            "preview": self.deck.preview.is_some(),
            "tracker": {
                "state": self.tracker_state(),
                "fps": self.status.fps,
                "infer_ms": self.status.infer_ms,
            },
            "frame_ms": { "host": self.host_ms, "draw": self.draw_ms },
            "hands": hands.collect::<Vec<_>>(),
            "triggers": triggers,
            "claims": claims.collect::<Vec<_>>(),
            "scripts": report,
        })
    }
}
