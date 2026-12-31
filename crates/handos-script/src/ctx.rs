//! What the API functions and the scheduler of one generation share.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError, mpsc},
};

use handos_model::{
    ApiError, Code, Command, Id, Ids, Owner, P2, Point, SignalState, Snapshot,
    command::{ANY_MODE, DEFAULT_MODE, Level, SLEEP_MODE},
    event::Reply,
    item::{ImageData, Kind, Prop},
    service::{Done, Services},
};
use mlua::{Lua, MultiValue, Table, Value};

use crate::{
    Notice,
    bundle::Package,
    caps::Ceilings,
    sched::{Arm, Awaited, Job, Ready, Sched, Wait, Watched},
    vm::{Limits, TurnClock},
};

/// The newest [`Snapshot`], written by the main thread once per tracking frame and read by the
/// script thread at the start of every turn.
#[derive(Clone, Debug, Default)]
pub struct World(Arc<Mutex<Arc<Snapshot>>>);

impl World {
    pub fn publish(&self, snapshot: Snapshot) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(snapshot);
    }

    pub fn latest(&self) -> Arc<Snapshot> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

pub(crate) type Completion = (Id, Result<Reply, ApiError>);

/// What outlives a generation.
pub(crate) struct Shared {
    pub ids: Ids,
    pub services: Arc<dyn Services>,
    pub world: World,
    pub ceilings: RefCell<Ceilings>,
    /// Optional abilities of the platform backend, for `h.backend.supports`.
    pub features: RefCell<Vec<String>>,
    /// The part of `handos.yaml` scripts see as `h.config`.
    pub config: RefCell<serde_json::Value>,
    pub done: mpsc::Sender<Completion>,
    /// Called from an I/O worker after it sent a completion.
    pub wake: Arc<dyn Fn() + Send + Sync>,
    pub notices: RefCell<Vec<Notice>>,
}

impl Shared {
    /// What a service calls when the work behind `id` is done.
    pub fn completion(&self, id: Id) -> Done {
        let (done, wake) = (self.done.clone(), self.wake.clone());
        Box::new(move |result| {
            // Nobody listens any more when the runtime is gone.
            let _ = done.send((id, result));
            wake();
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Top-level code runs; only declarations are allowed.
    Loading,
    Running,
}

/// Whose code runs right now.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Running {
    pub task: Option<u64>,
    pub process: Option<u32>,
    pub package: usize,
    /// The registration whose handler it is.
    pub binding: Option<Id>,
}

/// Tables the prelude built for a package and Rust hands out.
pub(crate) struct Parts {
    /// `h.hand.left` and `h.hand.right`.
    pub hands: [Table; 2],
    /// The metatables of items and of processes.
    pub item: Table,
    pub process: Table,
}

pub(crate) struct PackageState {
    pub source: Rc<Package>,
    pub env: Table,
    pub parts: Option<Parts>,
    pub stats: Stats,
    /// Capabilities already reported as denied, so each is logged and shown once.
    pub denied: HashSet<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct Stats {
    pub turns: u64,
    pub total_ms: f64,
    pub longest_ms: f32,
    /// Turns over the soft limit.
    pub slow: u64,
}

impl Stats {
    pub fn add(&mut self, ms: f32, soft_ms: f32) {
        self.turns += 1;
        self.total_ms += f64::from(ms);
        self.longest_ms = self.longest_ms.max(ms);
        self.slow += u64::from(ms > soft_ms);
    }
}

pub(crate) struct Item {
    /// The Luau table the script holds.
    pub handle: Table,
    pub kind: Kind,
    pub owner: Owner,
    pub package: usize,
    pub tags: Vec<String>,
    /// Where it was put, for `item:position():get()` before the host has drawn it once.
    pub at: Option<Point>,
    /// It has an `at`, or an `offset` from the group it goes into, so its `points` are relative.
    pub anchored: bool,
    pub content: Option<Content>,
    /// The ends of a string or a line.
    pub ends: Option<[Point; 2]>,
    /// The group it is in, and what is in it if it is one.
    pub parent: Option<Id>,
    pub children: Vec<Id>,
}

/// What a double pinch on an item would type or paste.
#[derive(Clone)]
pub(crate) enum Content {
    Text(String),
    Image(Arc<ImageData>),
}

/// The value of a signal in the newest snapshot; `None` when it does not exist right now.
pub(crate) enum Sample {
    Point(Option<P2>),
    Num(Option<f32>),
    Bool(bool),
}

/// An error that left a handler, with where it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub message: String,
    pub traceback: String,
}

pub(crate) struct Ctx {
    pub shared: Rc<Shared>,
    pub generation: u32,
    /// `handos preview`: what needs a capability is shown as a toast instead of done.
    pub simulate: bool,
    pub limits: Limits,
    pub clock: Rc<TurnClock>,
    pub stage: Cell<Stage>,
    pub now_us: Cell<u64>,
    pub world: RefCell<Arc<Snapshot>>,
    pub signals: RefCell<SignalState>,
    pub running: Cell<Running>,
    pub packages: RefCell<Vec<PackageState>>,
    pub sched: RefCell<Sched>,
    pub items: RefCell<HashMap<Id, Item>>,
    /// Commands not yet handed to the host. While loading they are the generation's setup.
    pub out: RefCell<Vec<Command>>,
    /// Set by the error handler around every handler.
    pub failure: RefCell<Option<Failure>>,
    /// What the running coroutine is about to wait for; the scheduler takes it when it yields.
    pub pending: RefCell<Option<Wait>>,
    /// The topmost mode, as the host last reported it.
    pub mode: RefCell<String>,
    pub modes: RefCell<HashSet<String>>,
    /// What a preview last said it would do.
    announced: RefCell<String>,
}

impl Ctx {
    pub fn new(
        shared: Rc<Shared>,
        generation: u32,
        simulate: bool,
        limits: Limits,
        clock: Rc<TurnClock>,
        now_us: u64,
    ) -> Self {
        let world = shared.world.latest();
        let mode = if world.mode.is_empty() {
            SLEEP_MODE.to_owned()
        } else {
            world.mode.clone()
        };
        Self {
            shared,
            generation,
            simulate,
            limits,
            clock,
            stage: Cell::new(Stage::Loading),
            now_us: Cell::new(now_us),
            world: RefCell::new(world),
            signals: RefCell::default(),
            running: Cell::default(),
            packages: RefCell::default(),
            sched: RefCell::default(),
            items: RefCell::default(),
            out: RefCell::default(),
            failure: RefCell::default(),
            pending: RefCell::default(),
            mode: RefCell::new(mode),
            modes: RefCell::new([DEFAULT_MODE, SLEEP_MODE].map(str::to_owned).into()),
            announced: RefCell::default(),
        }
    }

    pub fn send(&self, command: Command) {
        self.out.borrow_mut().push(command);
    }

    pub fn next_id(&self) -> Id {
        self.shared.ids.next()
    }

    /// Who owns what is created now: the running process, or the generation.
    pub fn owner(&self) -> Owner {
        self.owner_of(self.running.get().process)
    }

    pub fn owner_of(&self, process: Option<u32>) -> Owner {
        match process {
            Some(process) => Owner::Process {
                generation: self.generation,
                process,
            },
            None => Owner::Generation(self.generation),
        }
    }

    /// Seconds from now, on the runtime's clock.
    pub fn after(&self, seconds: f32) -> u64 {
        // A script may well write `math.huge`; that is a deadline that never comes.
        let us = (f64::from(seconds.max(0.0)) * 1e6).min(1e15) as u64;
        self.now_us.get().saturating_add(us)
    }

    pub fn notice(&self, notice: Notice) {
        self.shared.notices.borrow_mut().push(notice);
    }

    pub fn toast(&self, text: impl Into<String>, level: Level) {
        self.send(Command::Toast {
            text: text.into(),
            level,
        });
    }

    /// Says on the screen and in the log what a preview leaves out.
    pub fn announce(&self, package: usize, what: &str) {
        let text = format!("preview: would {what}");
        self.toast(text.clone(), Level::Info);
        // A hand that scrolls does so with every frame.
        if self.announced.replace(text.clone()) != text {
            self.notice(Notice::Log {
                package: self.package_name(package),
                level: crate::LogLevel::Info,
                text,
            });
        }
    }

    pub fn package_name(&self, package: usize) -> String {
        self.packages
            .borrow()
            .get(package)
            .map(|p| p.source.name.clone())
            .unwrap_or_default()
    }

    /// Where a point is in the snapshot of this turn.
    pub fn locate(&self, point: &Point) -> Option<[f32; 2]> {
        let world = self.world.borrow();
        let now = self.now_us.get();
        let found = self.signals.borrow_mut().point(point, &world, now);
        if found.is_some() {
            return found;
        }
        // An item created in this very turn is not in any snapshot yet.
        let at = self
            .items
            .borrow()
            .get(&crate::values::is_item(point)?)?
            .at
            .clone()?;
        self.signals.borrow_mut().point(&at, &world, now)
    }

    pub fn sample(&self, signal: &Watched) -> Sample {
        let now = self.now_us.get();
        match signal {
            Watched::Point(point) => Sample::Point(self.locate(point)),
            Watched::Num(num) => Sample::Num(self.signals.borrow_mut().num(
                num,
                &self.world.borrow(),
                now,
            )),
            Watched::Bool(value) => {
                Sample::Bool(self.signals.borrow_mut().bool(*value, &self.world.borrow()))
            }
        }
    }

    /// Makes the running coroutine wait when it yields next. A wait it asked for before and never
    /// yielded for (an error came in between) is given up.
    pub fn wait(&self, wait: Wait) {
        if let Some(stale) = self.pending.borrow_mut().replace(wait) {
            self.give_up(&stale);
        }
    }

    /// Lets the running coroutine go on in the next turn. For async functions that had nothing to
    /// wait for, but must still suspend like the others.
    pub fn resolve_now(&self) {
        let Some(task) = self.running.get().task else {
            return;
        };
        let token = {
            let mut sched = self.sched.borrow_mut();
            let token = sched.next();
            sched.ready.push_back(Ready::Resume {
                task,
                token,
                with: MultiValue::from_iter([Value::Boolean(true)]),
            });
            token
        };
        self.wait(Wait {
            token,
            arms: Vec::new(),
        });
    }

    /// An awaitable has its value: whoever waits for it can go on.
    pub fn settle(&self, id: Id, value: Value) {
        let mut sched = self.sched.borrow_mut();
        sched.recordings.remove(&id);
        let Some((state, _)) = sched.awaitables.get_mut(&id) else {
            return;
        };
        if matches!(state, Awaited::Done(_)) {
            return;
        }
        *state = Awaited::Done(value.clone());
        let waiting: Vec<_> = sched
            .tasks
            .iter()
            .filter_map(|(task, state)| {
                let wait = state.wait.as_ref()?;
                let arm = wait
                    .arms
                    .iter()
                    .position(|arm| matches!(arm, Arm::Awaitable(awaited) if *awaited == id))?;
                Some((*task, wait.token, arm + 1))
            })
            .collect();
        for (task, token, arm) in waiting {
            sched.ready.push_back(Ready::Resume {
                task,
                token,
                with: MultiValue::from_iter([Value::Integer(arm as i64), value.clone()]),
            });
        }
    }

    /// Undoes a registration: a handler, a timer, a watch, a grab, a target, `pointer.follow`, a
    /// pushed mode or a flow's trigger.
    pub fn forget(&self, id: Id) {
        let mut sched = self.sched.borrow_mut();
        if sched.timers.remove(&id).is_some() || sched.watches.remove(&id).is_some() {
            return;
        }
        sched.bindings.remove(&id);
        sched.tagged.retain(|(tagged, ..)| *tagged != id);
        sched.grabs.remove(&id);
        sched.targets.remove(&id);
        sched.follows.remove(&id);
        drop(sched);
        self.send(Command::Drop(id));
    }

    /// Notes what an item's new properties say about where it is, what it shows and what it is
    /// called, and tells whoever waits for items with one of its new tags.
    pub fn remember(&self, id: Id, props: &[Prop]) {
        let mut items = self.items.borrow_mut();
        for prop in props {
            if let Prop::Children(children) = prop {
                adopt(&mut items, id, children);
            }
        }
        let Some(item) = items.get_mut(&id) else {
            return;
        };
        let before = item.tags.clone();
        crate::api::remember(item, props);
        if item.tags == before {
            return;
        }
        let mut sched = self.sched.borrow_mut();
        let calls: Vec<Ready> = sched
            .tagged
            .iter()
            .filter(|(_, tag, callback)| {
                callback.package == item.package && item.tags.contains(tag) && !before.contains(tag)
            })
            .map(|(_, _, callback)| Ready::handler(callback.clone(), item.handle.clone()))
            .collect();
        sched.ready.extend(calls);
    }

    /// An item and everything in it, if it is a group.
    pub fn family(&self, id: Id) -> Vec<Id> {
        let items = self.items.borrow();
        let mut family = vec![id];
        let mut next = 0;
        while let Some(id) = family.get(next) {
            if let Some(item) = items.get(id) {
                family.extend_from_slice(&item.children);
            }
            next += 1;
        }
        family
    }

    /// Forgets an item that is gone, with everything in it and what made it grabbable.
    pub fn bury(&self, id: Id) {
        let gone = self.family(id);
        self.leave_group(id);
        let mut items = self.items.borrow_mut();
        for id in &gone {
            items.remove(id);
        }
        let mut sched = self.sched.borrow_mut();
        sched.grabs.retain(|_, (item, ..)| !gone.contains(item));
    }

    pub fn leave_group(&self, id: Id) {
        let mut items = self.items.borrow_mut();
        let parent = items.get_mut(&id).and_then(|item| item.parent.take());
        if let Some(group) = parent.and_then(|parent| items.get_mut(&parent)) {
            group.children.retain(|child| *child != id);
        }
    }

    /// Reads a picture, from the package's own files or, with `fs.read`, from anywhere.
    pub fn picture(&self, package: usize, path: &str) -> Result<Arc<ImageData>, ApiError> {
        let root = {
            let packages = self.packages.borrow();
            let state = packages
                .get(package)
                .ok_or_else(|| ApiError::invalid("the package is gone"))?;
            state.source.root.clone()
        };
        let full: PathBuf = root.join(path);
        // Symbolic links and `..` are resolved first, so they cannot lead out unnoticed.
        let real = full
            .canonicalize()
            .map_err(|error| ApiError::invalid(format!("cannot read `{path}`: {error}")))?;
        let inside = root.canonicalize().is_ok_and(|root| real.starts_with(root));
        if !inside {
            self.allow(package, &format!("fs.read:{}", real.display()))?;
        }
        // Decoding is the host's work and does not count as the script's.
        self.clock
            .exclude(|| self.shared.services.load_image(&real))
    }

    /// The mode something can be bound to: one that exists, or `any`.
    pub fn require_scope(&self, name: &str) -> Result<(), ApiError> {
        if name == ANY_MODE {
            return Ok(());
        }
        self.require_mode(name)
    }

    pub fn require_mode(&self, name: &str) -> Result<(), ApiError> {
        let modes = self.modes.borrow();
        if modes.contains(name) {
            return Ok(());
        }
        let known: Vec<&str> = modes.iter().map(String::as_str).collect();
        let hint = crate::opts::closest(name, &known)
            .map(|best| format!("; did you mean `{best}`?"))
            .unwrap_or_default();
        Err(ApiError::invalid(format!(
            "there is no mode `{name}`{hint} Define it with h.mode.define(\"{name}\")"
        )))
    }

    /// The line of the script that called the host, such as `init.luau:12`.
    pub fn caller(&self, lua: &Lua) -> String {
        crate::report::frames(lua)
            .into_iter()
            .next()
            .map(|(place, _)| place)
            .unwrap_or_default()
    }

    /// Forgets what a wait would have been resumed by.
    pub fn give_up(&self, wait: &Wait) {
        for arm in &wait.arms {
            match arm {
                Arm::Trigger { id, .. } => {
                    self.sched.borrow_mut().waiting.remove(id);
                    self.send(Command::Drop(*id));
                }
                Arm::Reply { id, job } => {
                    // Gone already when the answer is what ended the wait.
                    let outstanding = self.sched.borrow_mut().replies.remove(id).is_some();
                    if outstanding && *job == Job::Service {
                        self.shared.services.cancel(*id);
                    }
                }
                Arm::At(_) | Arm::Awaitable(_) => {}
            }
        }
    }

    /// Fails unless the package may use `capability`. A refusal is logged and shown once.
    pub fn allow(&self, package: usize, capability: &str) -> Result<(), ApiError> {
        if !self.shared.ceilings.borrow().allows(capability) {
            return Err(ApiError::new(
                Code::CapabilityDenied,
                format!("`{capability}` is switched off under `permissions:` in handos.yaml"),
            ));
        }
        let mut packages = self.packages.borrow_mut();
        let Some(state) = packages.get_mut(package) else {
            return Err(ApiError::new(Code::CapabilityDenied, capability));
        };
        if state.source.grants.allows(capability) {
            return Ok(());
        }
        let name = state.source.name.clone();
        let hint = format!("handos grant {name} {capability}");
        if state.denied.insert(capability.to_owned()) {
            tracing::warn!("{name} was denied `{capability}`; allow it with `{hint}`");
            self.send(Command::Toast {
                text: format!("{name} may not use {capability}. To allow it: {hint}"),
                level: Level::Warn,
            });
        }
        Err(ApiError::new(
            Code::CapabilityDenied,
            format!("{name} may not use `{capability}`; allow it with `{hint}`"),
        ))
    }

    pub fn can(&self, package: usize, capability: &str) -> bool {
        self.shared.ceilings.borrow().allows(capability)
            && self
                .packages
                .borrow()
                .get(package)
                .is_some_and(|p| p.source.grants.allows(capability))
    }

    /// Fails while the top level of a script runs: it may only declare things.
    pub fn require_running(&self, call: &str) -> Result<(), ApiError> {
        if self.stage.get() == Stage::Running {
            return Ok(());
        }
        Err(ApiError::new(
            Code::LoadPhase,
            format!(
                "{call} cannot be used while the script loads; call it from a handler, a flow \
                 or h.on_ready"
            ),
        ))
    }
}

/// Makes `children` the children of a group, by the rules of the scene: an item is in one group at a
/// time, and a group is never in itself.
fn adopt(items: &mut HashMap<Id, Item>, group: Id, children: &[Id]) {
    let Some(before) = items
        .get_mut(&group)
        .map(|g| std::mem::take(&mut g.children))
    else {
        return;
    };
    for child in before {
        if let Some(child) = items.get_mut(&child) {
            child.parent = None;
        }
    }
    let mut above = Vec::new();
    let mut next = Some(group);
    while let Some(id) = next {
        above.push(id);
        next = items.get(&id).and_then(|item| item.parent);
    }
    for child in children {
        let Some(item) = items.get_mut(child).filter(|_| !above.contains(child)) else {
            continue;
        };
        let old = item.parent.replace(group);
        if let Some(old) = old.and_then(|old| items.get_mut(&old)) {
            old.children.retain(|other| other != child);
        }
        if let Some(group) = items.get_mut(&group) {
            group.children.push(*child);
        }
    }
}

/// What the chunk that builds the API is called in tracebacks.
pub(crate) const PRELUDE: &str = "handos";

/// Luau values Rust needs again and again, kept in the registry of the VM.
pub(crate) mod refs {
    use super::*;

    const BASE: &str = "handos.base";
    const POSITION: &str = "handos.position";

    /// The read-only globals every environment falls back to.
    pub fn set_base(lua: &Lua, base: Table) -> mlua::Result<()> {
        lua.set_named_registry_value(BASE, base)
    }

    pub fn base(lua: &Lua) -> mlua::Result<Table> {
        lua.named_registry_value(BASE)
    }

    /// The metatable of sampled positions.
    pub fn set_position(lua: &Lua, meta: Table) -> mlua::Result<()> {
        lua.set_named_registry_value(POSITION, meta)
    }

    pub fn position(lua: &Lua) -> mlua::Result<Table> {
        lua.named_registry_value(POSITION)
    }
}

/// Describes an error value the way a person would want to read it.
pub(crate) fn message_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.to_string_lossy(),
        Value::Error(error) => match &**error {
            mlua::Error::RuntimeError(text) => text.clone(),
            error => error.to_string(),
        },
        Value::Table(table) => {
            let field = |name: &str| {
                let value: Value = table.raw_get(name).unwrap_or(Value::Nil);
                value.as_string().map(|text| text.to_string_lossy())
            };
            let what = match (field("code"), field("message")) {
                (Some(code), Some(message)) => format!("{code}: {message}"),
                (_, Some(message)) => message,
                _ => "a table was raised as an error".to_owned(),
            };
            match field("where") {
                Some(place) if !place.is_empty() => format!("{place}: {what}"),
                _ => what,
            }
        }
        other => format!("{} was raised as an error", crate::values::describe(other)),
    }
}
