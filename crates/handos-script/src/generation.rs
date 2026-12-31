//! One loaded generation: a VM, the scripts in it and everything they have running, driven one turn
//! at a time. A turn is an uninterrupted stretch of Luau, from a resume to the next wait or return.

use std::{
    collections::{HashSet, VecDeque},
    rc::Rc,
};

use handos_model::{
    ApiError, Command, HostEvent, Id,
    command::{Level, SLEEP_MODE},
    event::{GrabEvent, GrabPhase, Phase, Reply, TargetEvent, TargetPhase, TriggerEvent},
};
use mlua::{
    Function, IntoLuaMulti, Lua, MultiValue, Table, Value, chunk::ChunkMode, thread::ThreadStatus,
};

use crate::{
    LoadError, Notice,
    api::{self, Fault},
    bundle::{Bundle, Package},
    ctx::{Ctx, Failure, PRELUDE, PackageState, Running, Sample, Shared, Stage, Stats, refs},
    report::{self, Report},
    sched::{Arm, Awaited, Callback, Due, Latest, Outcome, Purpose, Ready, Task, Wait, slot},
    std_lib,
    vm::{self, Limits, TurnClock},
};

/// Loading one package may take this long; the prelude and top-level code run once.
const LOAD_MS: f32 = 500.0;
/// All cleanups of a generation that is being replaced.
const SWAP_CLEANUP_MS: f32 = 200.0;
const RELEASE_FADE_S: f32 = 0.15;
/// A custom recogniser may use this much of every tracking frame…
const RECOGNISER_MS: f32 = 0.2;
/// …and is switched off after this many slower frames in a row.
const RECOGNISER_FRAMES: u32 = 30;

pub(crate) struct Generation {
    // The VM goes last: what `ctx` holds are references into it.
    pub ctx: Rc<Ctx>,
    run: Function,
    urgent: VecDeque<HostEvent>,
    latest: Latest,
    /// A snapshot was published since the watches and recognisers last ran.
    frame: bool,
    wants_frames: bool,
    recording: bool,
    /// The VM hit its memory limit and could not free enough.
    pub exhausted: bool,
    lua: Lua,
}

fn internal(error: mlua::Error) -> LoadError {
    LoadError {
        package: String::new(),
        message: vm::syntax_message(&error),
        traceback: String::new(),
    }
}

impl Generation {
    pub fn load(
        bundle: &Bundle,
        shared: &Rc<Shared>,
        number: u32,
        simulate: bool,
        limits: Limits,
        now_us: u64,
    ) -> Result<Self, LoadError> {
        let clock = Rc::new(TurnClock::default());
        let (lua, base) = vm::create(&limits, &clock).map_err(internal)?;
        refs::set_base(&lua, base).map_err(internal)?;
        let ctx = Rc::new(Ctx::new(
            shared.clone(),
            number,
            simulate,
            limits,
            clock,
            now_us,
        ));
        let run = boundary(&lua, &ctx).map_err(internal)?;
        let mut generation = Self {
            ctx,
            run,
            urgent: VecDeque::new(),
            latest: Latest::default(),
            frame: false,
            wants_frames: false,
            recording: false,
            exhausted: false,
            lua,
        };
        for package in &bundle.packages {
            generation.load_package(package)?;
        }
        generation.check_modes()?;
        Ok(generation)
    }

    fn load_package(&mut self, package: &Package) -> Result<(), LoadError> {
        let named = |error: LoadError| LoadError {
            package: package.name.clone(),
            ..error
        };
        let index = self.ctx.packages.borrow().len();
        self.ctx.running.set(Running {
            package: index,
            ..Running::default()
        });
        self.ctx.clock.begin(LOAD_MS);
        let result = self.load_scripts(package, index);
        self.ctx.clock.end();
        self.ctx.running.set(Running::default());
        result.map_err(named)
    }

    fn load_scripts(&self, package: &Package, index: usize) -> Result<(), LoadError> {
        let env = self.environment(package, index).map_err(internal)?;
        // Compile every file, so that a mistake in a module nobody required yet is found now.
        let mut entry = None;
        for (file, source) in &package.files {
            let chunk = self
                .lua
                .load(source.as_str())
                .set_name(format!("={}", package.chunk_name(file)))
                .set_mode(ChunkMode::Text)
                .set_environment(env.clone())
                .into_function()
                .map_err(internal)?;
            if *file == package.entry {
                entry = Some(chunk);
            }
        }
        let Some(entry) = entry else {
            return Err(LoadError {
                message: format!("the package has no `{}`", package.entry),
                ..LoadError::default()
            });
        };
        match self.protected(&entry, MultiValue::new()) {
            Ok(_) => Ok(()),
            Err(failure) => Err(LoadError {
                package: String::new(),
                message: failure.message,
                traceback: failure.traceback,
            }),
        }
    }

    /// The globals of a package: the shared ones, `handos`, `require` and `print`.
    fn environment(&self, package: &Package, index: usize) -> mlua::Result<Table> {
        let env = vm::environment(&self.lua, &refs::base(&self.lua)?)?;
        self.ctx.packages.borrow_mut().push(PackageState {
            source: Rc::new(package.clone()),
            env: env.clone(),
            parts: None,
            stats: Stats::default(),
            denied: HashSet::new(),
        });
        let raw = api::raw_table(&self.lua, &self.ctx, index)?;
        let code = std_lib::bytecode("prelude")
            .ok_or_else(|| mlua::Error::runtime("the prelude does not compile"))?;
        let prelude = self
            .lua
            .load(code)
            .set_name(format!("={PRELUDE}"))
            .set_mode(ChunkMode::Binary)
            .set_environment(vm::environment(&self.lua, &refs::base(&self.lua)?)?)
            .into_function()?;
        let (handos, require, print): (Table, Function, Function) = prelude.call(raw)?;
        env.raw_set("handos", handos)?;
        env.raw_set("require", require)?;
        env.raw_set("print", print)?;
        Ok(env)
    }

    /// A mode may be defined after the bindings that live in it, even by a later package.
    fn check_modes(&self) -> Result<(), LoadError> {
        let sched = self.ctx.sched.borrow();
        let bindings = sched
            .bindings
            .values()
            .map(|b| (&b.mode, b.place.as_str(), b.package));
        let follows = sched.follows.values().map(|(mode, _)| (mode, "", 0));
        for (mode, place, package) in bindings.chain(follows) {
            if let Err(error) = self.ctx.require_scope(mode) {
                let place = if place.is_empty() {
                    String::new()
                } else {
                    format!("{place}: ")
                };
                return Err(LoadError {
                    package: self.ctx.package_name(package),
                    message: format!("{place}{}", error.message),
                    traceback: String::new(),
                });
            }
        }
        Ok(())
    }

    /// The generation became the current one: `h.on_ready` runs and handlers may act.
    pub fn activate(&mut self) {
        self.ctx.stage.set(Stage::Running);
        let mut sched = self.ctx.sched.borrow_mut();
        for callback in std::mem::take(&mut sched.on_ready) {
            sched.ready.push_back(Ready::Call {
                callback,
                purpose: Purpose::Handler,
                with: MultiValue::new(),
            });
        }
        drop(sched);
        self.tell_host();
    }

    pub fn handle(&mut self, event: HostEvent) {
        match event {
            HostEvent::Trigger(event) => match event.phase {
                Phase::Changed => self.latest.put(event),
                phase => {
                    if matches!(phase, Phase::Ended | Phase::Cancelled) {
                        self.latest.forget(event.id, event.hand);
                    }
                    self.urgent.push_back(HostEvent::Trigger(event));
                }
            },
            HostEvent::Frame => self.frame = true,
            event => self.urgent.push_back(event),
        }
    }

    /// Does the most urgent piece of work there is. False when there is none.
    pub fn step(&mut self, now_us: u64) -> bool {
        self.ctx.now_us.set(now_us);
        *self.ctx.world.borrow_mut() = self.ctx.shared.world.latest();
        let worked = self.work(now_us);
        if worked {
            self.tell_host();
        }
        worked
    }

    fn work(&mut self, now_us: u64) -> bool {
        if let Some(event) = self.urgent.pop_front() {
            self.on_event(event);
            return true;
        }
        let ready = self.ctx.sched.borrow_mut().ready.pop_front();
        if let Some(ready) = ready {
            self.on_ready(ready);
            return true;
        }
        let due = self.ctx.sched.borrow_mut().pop_due(now_us);
        if let Some(due) = due {
            self.on_due(due);
            return true;
        }
        if let Some(event) = self.latest.pop() {
            self.on_changed(&event);
            return true;
        }
        if std::mem::take(&mut self.frame) {
            self.on_frame();
            return true;
        }
        false
    }

    /// When the next timer is due, if there is nothing to do before.
    pub fn next_deadline(&self) -> Option<u64> {
        self.ctx.sched.borrow().next_due()
    }

    /// Whether the host has to send frames and show the microphone changes with what runs.
    fn tell_host(&mut self) {
        let sched = self.ctx.sched.borrow();
        let wants = !sched.watches.is_empty() || sched.recognisers.iter().any(|r| !r.disabled);
        let recording = !sched.recordings.is_empty();
        drop(sched);
        if wants != self.wants_frames {
            self.wants_frames = wants;
            self.ctx.send(Command::WantFrames(wants));
        }
        if recording != self.recording {
            self.recording = recording;
            self.ctx.send(Command::Recording(recording));
        }
    }

    // ---- events ----

    fn on_event(&mut self, event: HostEvent) {
        match event {
            HostEvent::Trigger(event) => self.on_trigger(&event),
            HostEvent::Grab(event) => self.on_grab(&event),
            HostEvent::Target(event) => self.on_target(&event),
            HostEvent::Mode { name, previous } => self.on_mode(&name, &previous),
            HostEvent::Removed(id) => self.ctx.bury(id),
            HostEvent::Loose(id) => self.ctx.leave_group(id),
            HostEvent::Reply { id, result } => self.on_reply(id, result),
            HostEvent::Frame => self.frame = true,
        }
    }

    fn on_trigger(&mut self, event: &TriggerEvent) {
        if self.wake_waiting(event) {
            return;
        }
        let starts = matches!(event.phase, Phase::Began | Phase::Fired);
        if self.ctx.sched.borrow().flows.contains_key(&event.id) {
            if starts {
                self.start_flow(event);
            }
            return;
        }
        let (callback, args) = {
            let mut sched = self.ctx.sched.borrow_mut();
            let Some(binding) = sched.bindings.get_mut(&event.id) else {
                return;
            };
            binding.events += 1;
            let active = &mut binding.active[slot(event.hand)];
            let handler = match event.phase {
                Phase::Began => {
                    *active = true;
                    0
                }
                Phase::Fired => 0,
                Phase::Changed => 1,
                Phase::Ended if std::mem::take(active) => 2,
                Phase::Cancelled if std::mem::take(active) => 3,
                // The end of something the script was never told about.
                Phase::Ended | Phase::Cancelled => return,
            };
            let Some(f) = binding.on[handler].clone() else {
                return;
            };
            let callback = Callback {
                f,
                process: binding.process,
                package: binding.package,
                binding: Some(event.id),
            };
            (callback, event)
        };
        self.call_with_event(callback, args);
    }

    fn call_with_event(&mut self, callback: Callback, event: &TriggerEvent) -> Option<u64> {
        match api::event_table(&self.lua, &self.ctx, callback.package, event) {
            Ok(table) => self.start(&callback, Purpose::Handler, table),
            Err(error) => {
                self.lua_failed(&error, &callback);
                None
            }
        }
    }

    /// Resumes the coroutine that waits for this trigger, if the phase is the one it wants.
    fn wake_waiting(&mut self, event: &TriggerEvent) -> bool {
        let found = {
            let sched = self.ctx.sched.borrow();
            let Some(task) = sched.waiting.get(&event.id).copied() else {
                return false;
            };
            sched
                .tasks
                .get(&task)
                .and_then(|state| state.wait.as_ref())
                .and_then(|wait| {
                    let position = wait.arms.iter().position(|arm| {
                        matches!(arm, Arm::Trigger { id, phase }
                            if *id == event.id && satisfies(*phase, event.phase))
                    })?;
                    Some((task, wait.token, position + 1))
                })
        };
        let Some((task, token, index)) = found else {
            return true;
        };
        let package = self.ctx.sched.borrow().tasks.get(&task).map(|t| t.package);
        let value = api::event_table(&self.lua, &self.ctx, package.unwrap_or(0), event);
        let with = value.and_then(|event| (index, event).into_lua_multi(&self.lua));
        self.go_on(task, token, with);
        true
    }

    fn start_flow(&mut self, event: &TriggerEvent) {
        let package = {
            let mut sched = self.ctx.sched.borrow_mut();
            if let Some(binding) = sched.bindings.get_mut(&event.id) {
                binding.events += 1;
            }
            sched.flows.get(&event.id).map_or(0, |flow| flow.package)
        };
        let started = api::event_table(&self.lua, &self.ctx, package, event)
            .map_err(Fault::from)
            .and_then(|event_table| {
                api::start_process(&self.ctx, &self.lua, event.id, Value::Table(event_table))
            });
        if let Err(Fault::Lua(error)) = started {
            tracing::warn!("a flow could not be started: {error}");
            self.check_memory();
        }
    }

    fn on_changed(&mut self, event: &TriggerEvent) {
        if self.ctx.sched.borrow().waiting.contains_key(&event.id) {
            self.wake_waiting(event);
            return;
        }
        let callback = {
            let sched = self.ctx.sched.borrow();
            let Some(binding) = sched.bindings.get(&event.id) else {
                return;
            };
            // The last call still waits for something: skip this one instead of piling up.
            let busy = binding
                .changing
                .is_some_and(|task| sched.tasks.contains_key(&task));
            let handler = binding.on[1].clone();
            match handler {
                Some(f) if !busy && binding.active[slot(event.hand)] => Callback {
                    f,
                    process: binding.process,
                    package: binding.package,
                    binding: Some(event.id),
                },
                _ => return,
            }
        };
        let task = self.call_with_event(callback, event);
        if let Some(binding) = self.ctx.sched.borrow_mut().bindings.get_mut(&event.id) {
            binding.changing = task;
        }
    }

    fn on_grab(&mut self, event: &GrabEvent) {
        let callback = {
            let sched = self.ctx.sched.borrow();
            let Some((_, callbacks, _)) = sched.grabs.get(&event.id) else {
                return;
            };
            match event.phase {
                GrabPhase::Hover(_) => &callbacks.hover,
                GrabPhase::Grabbed => &callbacks.grab,
                GrabPhase::Detached => &callbacks.detach,
                GrabPhase::Dropped => &callbacks.drop,
                GrabPhase::Cancelled => &callbacks.cancel,
            }
            .clone()
        };
        let (Some(callback), Some(item)) = (callback, self.item(event.item)) else {
            return;
        };
        let hand = api::hand_table(&self.ctx, callback.package, Some(event.hand));
        let args = match event.phase {
            GrabPhase::Hover(on) => (item, on, hand).into_lua_multi(&self.lua),
            GrabPhase::Dropped => api::position(&self.lua, event.at).and_then(|at| {
                let target = event
                    .target
                    .and_then(|id| Some(self.ctx.sched.borrow().targets.get(&id)?.2.clone()));
                (item, at, target).into_lua_multi(&self.lua)
            }),
            _ => (item, hand).into_lua_multi(&self.lua),
        };
        self.call(&callback, args);
    }

    fn on_target(&mut self, event: &TargetEvent) {
        let callback = {
            let sched = self.ctx.sched.borrow();
            let Some((callbacks, ..)) = sched.targets.get(&event.id) else {
                return;
            };
            match event.phase {
                TargetPhase::Ask => &callbacks.accepts,
                TargetPhase::Enter => &callbacks.enter,
                TargetPhase::Leave => &callbacks.leave,
                TargetPhase::Drop => &callbacks.drop,
            }
            .clone()
        };
        let (Some(callback), Some(item)) = (callback, self.item(event.item)) else {
            return;
        };
        if event.phase == TargetPhase::Ask {
            let answer = self.ask(&callback, Value::Table(item));
            self.ctx.send(Command::Accept {
                target: event.id,
                item: event.item,
                ok: answer
                    .is_some_and(|value| !matches!(value, Value::Nil | Value::Boolean(false))),
            });
            return;
        }
        let args = if event.phase == TargetPhase::Drop {
            api::position(&self.lua, event.at).and_then(|at| (item, at).into_lua_multi(&self.lua))
        } else {
            item.into_lua_multi(&self.lua)
        };
        self.call(&callback, args);
    }

    fn item(&self, id: Id) -> Option<Table> {
        self.ctx
            .items
            .borrow()
            .get(&id)
            .map(|item| item.handle.clone())
    }

    fn on_mode(&mut self, name: &str, previous: &str) {
        name.clone_into(&mut self.ctx.mode.borrow_mut());
        let hooks = {
            let sched = self.ctx.sched.borrow();
            [
                sched
                    .modes
                    .get(previous)
                    .and_then(|hooks| hooks.exit.clone()),
                sched.modes.get(name).and_then(|hooks| hooks.enter.clone()),
            ]
        };
        for callback in hooks.into_iter().flatten() {
            self.call(&callback, Ok(MultiValue::new()));
        }
        if name == SLEEP_MODE {
            let mut sched = self.ctx.sched.borrow_mut();
            let ending: Vec<u32> = sched
                .processes
                .iter()
                .filter(|(_, process)| {
                    !sched
                        .flows
                        .get(&process.flow)
                        .is_some_and(|flow| flow.keep_asleep)
                })
                .map(|(id, _)| *id)
                .collect();
            for process in ending {
                sched.end(process, Outcome::Cancelled);
            }
        }
    }

    /// The answer to an async call, or the end of a recording.
    pub fn on_reply(&mut self, id: Id, result: Result<Reply, ApiError>) {
        let waiting = {
            let mut sched = self.ctx.sched.borrow_mut();
            sched.replies.remove(&id).and_then(|task| {
                let wait = sched.tasks.get(&task)?.wait.as_ref()?;
                Some((task, wait.token))
            })
        };
        match waiting {
            Some((task, token)) => {
                let with = api::reply_values(&self.lua, result);
                self.go_on(task, token, with);
            }
            None => self.ctx.settle(id, Value::Boolean(result.is_ok())),
        }
    }

    // ---- work that is ready or due ----

    fn on_ready(&mut self, ready: Ready) {
        match ready {
            Ready::Resume { task, token, with } => self.go_on(task, token, Ok(with)),
            Ready::Call {
                callback,
                purpose,
                with,
            } => {
                self.start(&callback, purpose, with);
            }
            Ready::Finish(process, outcome) => self.finish(process, outcome, None),
        }
    }

    fn on_due(&mut self, due: Due) {
        match due {
            Due::Wait { task, token, arm } => {
                // Nothing for a deadline, `true` for a pause that is over.
                let with = if arm == 0 {
                    MultiValue::from_iter([Value::Integer(0)])
                } else {
                    MultiValue::from_iter([Value::Integer(arm as i64), Value::Boolean(true)])
                };
                self.go_on(task, token, Ok(with));
            }
            Due::Timer(id) => self.on_timer(id),
            Due::Watch(id) => {
                if let Some(watch) = self.ctx.sched.borrow_mut().watches.get_mut(&id) {
                    watch.scheduled = false;
                }
                self.look(id);
            }
            Due::Process(process) => {
                self.ctx.sched.borrow_mut().end(process, Outcome::TimedOut);
            }
            Due::Reply(id) => {
                if self.ctx.sched.borrow().replies.contains_key(&id) {
                    self.ctx.shared.services.cancel(id);
                    let late = ApiError::new(
                        handos_model::Code::Timeout,
                        "the host did not answer in time",
                    );
                    self.on_reply(id, Err(late));
                }
            }
        }
    }

    fn on_timer(&mut self, id: Id) {
        let now = self.ctx.now_us.get();
        let callback = {
            let mut sched = self.ctx.sched.borrow_mut();
            let busy = |sched: &crate::sched::Sched, task: Option<u64>| {
                task.is_some_and(|task| sched.tasks.contains_key(&task))
            };
            let Some(timer) = sched.timers.get(&id) else {
                return;
            };
            let (callback, every) = (timer.callback.clone(), timer.every);
            let busy = busy(&sched, timer.running);
            match every {
                Some(seconds) => {
                    sched.schedule(now + (seconds * 1e6) as u64, Due::Timer(id));
                    if busy {
                        return;
                    }
                }
                None => {
                    sched.timers.remove(&id);
                }
            }
            callback
        };
        let task = self.start(&callback, Purpose::Handler, MultiValue::new());
        if let Some(timer) = self.ctx.sched.borrow_mut().timers.get_mut(&id) {
            timer.running = task;
        }
    }

    fn on_frame(&mut self) {
        let now = self.ctx.now_us.get();
        let recognisers = self.ctx.sched.borrow().recognisers.len();
        for index in 0..recognisers {
            self.recognise(index);
        }
        let due: Vec<(Id, u64)> = {
            let sched = self.ctx.sched.borrow();
            sched
                .watches
                .iter()
                .map(|(id, w)| (*id, w.next_us))
                .collect()
        };
        for (id, next) in due {
            if next <= now {
                self.look(id);
            } else {
                // Frames may stop coming before its time: look once more then.
                self.ctx.sched.borrow_mut().schedule_watch(id, next);
            }
        }
    }

    /// Calls a watch if the value is not the one it was told last.
    fn look(&mut self, id: Id) {
        let now = self.ctx.now_us.get();
        self.ctx.signals.borrow_mut().begin_frame(now);
        let (callback, sample) = {
            let mut sched = self.ctx.sched.borrow_mut();
            let Some(watch) = sched.watches.get_mut(&id) else {
                return;
            };
            watch.next_us = now + watch.interval_us;
            let sample = self.ctx.sample(&watch.signal);
            let value = match &sample {
                Sample::Point(at) => *at,
                Sample::Num(n) => n.map(|n| [n, 0.0]),
                Sample::Bool(b) => Some([f32::from(u8::from(*b)), 0.0]),
            };
            let changed = watch.last != Some(value);
            // A spring or a timer goes on by itself, whether or not the hands move.
            let next = watch.next_us;
            let running = watch.running;
            let callback = watch.callback.clone();
            if self.ctx.signals.borrow().moving() {
                sched.schedule_watch(id, next);
            }
            let busy = running.is_some_and(|task| sched.tasks.contains_key(&task));
            if !changed || busy {
                return;
            }
            if let Some(watch) = sched.watches.get_mut(&id) {
                watch.last = Some(value);
            }
            (callback, sample)
        };
        let value = match sample {
            Sample::Point(Some(at)) => api::position(&self.lua, at).map(Value::Table),
            Sample::Num(Some(n)) => Ok(Value::Number(f64::from(n))),
            Sample::Bool(b) => Ok(Value::Boolean(b)),
            Sample::Point(None) | Sample::Num(None) => Ok(Value::Nil),
        };
        let task = match value {
            Ok(value) => self.start(&callback, Purpose::Handler, value),
            Err(error) => {
                self.lua_failed(&error, &callback);
                None
            }
        };
        if let Some(watch) = self.ctx.sched.borrow_mut().watches.get_mut(&id) {
            watch.running = task;
        }
    }

    /// Asks a custom recogniser for its score and keeps an eye on what it costs.
    fn recognise(&mut self, index: usize) {
        let callback = {
            let sched = self.ctx.sched.borrow();
            match sched.recognisers.get(index) {
                Some(recogniser) if !recogniser.disabled => Callback {
                    f: recogniser.f.clone(),
                    process: None,
                    package: recogniser.package,
                    binding: None,
                },
                _ => return,
            }
        };
        let answer = self.answer(&callback, MultiValue::new());
        let mut sched = self.ctx.sched.borrow_mut();
        let Some(recogniser) = sched.recognisers.get_mut(index) else {
            return;
        };
        let reason = match answer {
            Ok((value, ms)) => {
                recogniser.score.set(match value {
                    Value::Boolean(on) => f32::from(u8::from(on)),
                    value => crate::values::finite(&value).unwrap_or(0.0).clamp(0.0, 1.0),
                });
                recogniser.slow = if ms > RECOGNISER_MS {
                    recogniser.slow + 1
                } else {
                    0
                };
                (recogniser.slow >= RECOGNISER_FRAMES)
                    .then(|| format!("it takes more than {RECOGNISER_MS} ms of every frame"))
            }
            Err(failure) => Some(failure.message),
        };
        if let Some(reason) = reason {
            recogniser.disabled = true;
            recogniser.score.set(0.0);
            let text = format!("gesture `{}` is switched off: {reason}", recogniser.name);
            let package = recogniser.package;
            drop(sched);
            self.ctx.notice(Notice::Error {
                package: self.ctx.package_name(package),
                message: text.clone(),
                traceback: String::new(),
            });
            self.ctx.toast(text, Level::Error);
        }
    }

    // ---- turns ----

    fn call(&mut self, callback: &Callback, args: mlua::Result<MultiValue>) {
        match args {
            Ok(args) => {
                self.start(callback, Purpose::Handler, args);
            }
            Err(error) => self.lua_failed(&error, callback),
        }
    }

    /// Whether what `callback` belongs to is still there. A process that is about to end may have
    /// been cancelled in this very turn; only its cleanups run then.
    fn alive(&self, callback: &Callback) -> bool {
        callback
            .process
            .is_none_or(|process| self.ctx.sched.borrow().process_running(process))
    }

    /// Runs a function in a coroutine of its own until it waits or returns. The id of the task, if it
    /// is still waiting afterwards.
    fn start(
        &mut self,
        callback: &Callback,
        purpose: Purpose,
        args: impl IntoLuaMulti,
    ) -> Option<u64> {
        if !matches!(purpose, Purpose::Cleanup) && !self.alive(callback) {
            return None;
        }
        let made = args.into_lua_multi(&self.lua).and_then(|mut args| {
            args.push_front(Value::Function(callback.f.clone()));
            Ok((self.lua.create_thread(self.run.clone())?, args))
        });
        let (thread, args) = match made {
            Ok(made) => made,
            Err(error) => {
                self.lua_failed(&error, callback);
                return None;
            }
        };
        let id = {
            let mut sched = self.ctx.sched.borrow_mut();
            let id = sched.next();
            sched.tasks.insert(
                id,
                Task {
                    thread,
                    process: callback.process,
                    package: callback.package,
                    binding: callback.binding,
                    purpose,
                    wait: None,
                },
            );
            id
        };
        self.resume(id, args);
        self.ctx
            .sched
            .borrow()
            .tasks
            .contains_key(&id)
            .then_some(id)
    }

    /// Resumes a coroutine that waits, unless it has been woken by something else already.
    fn go_on(&mut self, task: u64, token: u64, with: mlua::Result<MultiValue>) {
        let wait = {
            let mut sched = self.ctx.sched.borrow_mut();
            let Some(state) = sched.tasks.get(&task) else {
                return;
            };
            if state.wait.as_ref().is_none_or(|wait| wait.token != token) {
                return;
            }
            let process = state.process;
            if process.is_some_and(|process| !sched.process_running(process)) {
                return; // Its end has been decided, and `finish` takes care of the wait.
            }
            sched
                .tasks
                .get_mut(&task)
                .and_then(|state| state.wait.take())
        };
        if let Some(wait) = wait {
            self.ctx.give_up(&wait);
        }
        match with {
            Ok(with) => self.resume(task, with),
            Err(error) => {
                let failure = Failure {
                    message: error.to_string(),
                    traceback: String::new(),
                };
                self.task_failed(task, failure);
            }
        }
    }

    fn resume(&mut self, id: u64, with: MultiValue) {
        let (thread, running) = {
            let sched = self.ctx.sched.borrow();
            let Some(task) = sched.tasks.get(&id) else {
                return;
            };
            let running = Running {
                task: Some(id),
                process: task.process,
                package: task.package,
                binding: task.binding,
            };
            (task.thread.clone(), running)
        };
        self.ctx.running.set(running);
        self.ctx.clock.begin(self.ctx.limits.hard_ms);
        let result = thread.resume::<MultiValue>(with);
        self.turn_over(running.package);
        let pending = self.ctx.pending.borrow_mut().take();
        let failure = self.ctx.failure.borrow_mut().take();
        let waits = result.is_ok() && thread.status() == ThreadStatus::Resumable;
        match (result, pending) {
            (Ok(_), Some(wait)) if waits => self.suspend(id, wait),
            (Ok(_), None) if waits => self.task_failed(
                id,
                Failure {
                    message: "coroutine.yield() was called outside a coroutine; a flow pauses \
                              with p:sleep(seconds) or p:wait(…)"
                        .into(),
                    traceback: String::new(),
                },
            ),
            (result, stale) => {
                if let Some(wait) = stale {
                    self.ctx.give_up(&wait);
                }
                match result {
                    Ok(mut values) => {
                        if values.pop_front() == Some(Value::Boolean(true)) {
                            self.task_done(id, values);
                        } else {
                            let failure = failure.unwrap_or_else(|| lost(values.front()));
                            self.task_failed(id, failure);
                        }
                    }
                    Err(error) => {
                        let failure = failure.unwrap_or_else(|| Failure {
                            message: error.to_string(),
                            traceback: String::new(),
                        });
                        self.task_failed(id, failure);
                    }
                }
            }
        }
    }

    fn turn_over(&self, package: usize) -> f32 {
        let ms = self.ctx.clock.end();
        self.ctx.running.set(Running::default());
        if let Some(package) = self.ctx.packages.borrow_mut().get_mut(package) {
            package.stats.add(ms, self.ctx.limits.soft_ms);
        }
        ms
    }

    /// The coroutine waits. Something it waits for may already be over.
    fn suspend(&mut self, id: u64, wait: Wait) {
        let mut sched = self.ctx.sched.borrow_mut();
        let over = wait.arms.iter().enumerate().find_map(|(index, arm)| {
            let Arm::Awaitable(awaited) = arm else {
                return None;
            };
            match sched.awaitables.get(awaited) {
                Some((Awaited::Pending, _)) => None,
                Some((Awaited::Done(value), _)) => Some((index + 1, value.clone())),
                None => Some((index + 1, Value::Nil)),
            }
        });
        let token = wait.token;
        if let Some(task) = sched.tasks.get_mut(&id) {
            task.wait = Some(wait);
        }
        if let Some((arm, value)) = over {
            sched.ready.push_back(Ready::Resume {
                task: id,
                token,
                with: MultiValue::from_iter([Value::Integer(arm as i64), value]),
            });
        }
    }

    fn task_done(&mut self, id: u64, values: MultiValue) {
        let Some(task) = self.ctx.sched.borrow_mut().tasks.remove(&id) else {
            return;
        };
        match (task.purpose, task.process) {
            (Purpose::Main, Some(process)) => {
                self.ctx.sched.borrow_mut().end(process, Outcome::Completed);
            }
            (Purpose::Child(awaited), _) => {
                self.ctx
                    .settle(awaited, values.into_iter().next().unwrap_or(Value::Nil));
            }
            (Purpose::Eval(number), _) => self.ctx.notice(Notice::Evaluated {
                id: number,
                result: Ok(report::show_all(values)),
            }),
            _ => {}
        }
    }

    fn task_failed(&mut self, id: u64, failure: Failure) {
        let Some(task) = self.ctx.sched.borrow_mut().tasks.remove(&id) else {
            return;
        };
        if let Purpose::Eval(number) = task.purpose {
            self.ctx.notice(Notice::Evaluated {
                id: number,
                result: Err(failure.message),
            });
            return;
        }
        self.failed(&failure, task.package, task.process, task.binding);
        if let (Purpose::Main | Purpose::Child(_), Some(process)) = (&task.purpose, task.process) {
            self.ctx.sched.borrow_mut().end(process, Outcome::Failed);
        }
    }

    /// Logs an error, shows it, lets go of what the handler pressed, and switches off one that keeps
    /// failing.
    fn failed(
        &mut self,
        failure: &Failure,
        package: usize,
        process: Option<u32>,
        binding: Option<Id>,
    ) {
        self.ctx.send(Command::LetGo {
            owner: self.ctx.owner_of(process),
            handler: binding,
        });
        self.ctx.notice(Notice::Error {
            package: self.ctx.package_name(package),
            message: failure.message.clone(),
            traceback: failure.traceback.clone(),
        });
        self.ctx.toast(failure.message.clone(), Level::Error);
        self.check_memory();
        let now = self.ctx.now_us.get();
        let too_often = binding.filter(|id| self.ctx.sched.borrow_mut().failed_too_often(*id, now));
        if let Some(id) = too_often {
            self.switch_off(id);
        }
    }

    fn switch_off(&mut self, id: Id) {
        // It may have begun something it will now never end.
        let cancelled = {
            let sched = self.ctx.sched.borrow();
            sched.bindings.get(&id).and_then(|binding| {
                let active = binding.active.contains(&true);
                Some(Callback {
                    f: binding.on[3].clone().filter(|_| active)?,
                    process: binding.process,
                    package: binding.package,
                    binding: None,
                })
            })
        };
        self.ctx.forget(id);
        self.ctx.toast(
            "this handler failed three times and is switched off until the scripts are applied \
             again",
            Level::Warn,
        );
        if let Some(callback) = cancelled {
            self.start(&callback, Purpose::Handler, MultiValue::new());
        }
    }

    fn lua_failed(&mut self, error: &mlua::Error, callback: &Callback) {
        let failure = Failure {
            message: error.to_string(),
            traceback: String::new(),
        };
        self.failed(
            &failure,
            callback.package,
            callback.process,
            callback.binding,
        );
    }

    /// Something failed, perhaps for lack of memory. When nothing can be freed any more, only a new
    /// VM helps.
    fn check_memory(&mut self) {
        let limit = self.ctx.limits.memory;
        let full = |lua: &Lua| lua.used_memory() > limit - limit / 4;
        if full(&self.lua) {
            let _ = self.lua.gc_collect();
            self.exhausted = full(&self.lua);
            tracing::warn!(
                used_kib = self.lua.used_memory() / 1024,
                "a script ran out of memory"
            );
        }
    }

    /// Calls a function that has to answer at once, and returns its first result and what it cost.
    fn answer(&self, callback: &Callback, args: MultiValue) -> Result<(Value, f32), Failure> {
        self.ctx.running.set(Running {
            task: None,
            process: callback.process,
            package: callback.package,
            binding: callback.binding,
        });
        self.ctx.clock.begin(self.ctx.limits.hard_ms);
        let result = self.protected(&callback.f, args);
        let ms = self.turn_over(callback.package);
        result.map(|values| (values.into_iter().next().unwrap_or(Value::Nil), ms))
    }

    fn ask(&mut self, callback: &Callback, item: Value) -> Option<Value> {
        if !self.alive(callback) {
            return None;
        }
        match self.answer(callback, MultiValue::from_iter([item])) {
            Ok((value, _)) => Some(value),
            Err(failure) => {
                self.failed(
                    &failure,
                    callback.package,
                    callback.process,
                    callback.binding,
                );
                None
            }
        }
    }

    /// Calls `f` on the main coroutine, where it cannot wait.
    fn protected(&self, f: &Function, mut args: MultiValue) -> Result<MultiValue, Failure> {
        args.push_front(Value::Function(f.clone()));
        let result = self.run.call::<MultiValue>(args);
        if let Some(wait) = self.ctx.pending.borrow_mut().take() {
            self.ctx.give_up(&wait);
        }
        let failure = self.ctx.failure.borrow_mut().take();
        match result {
            Ok(mut values) => match values.pop_front() {
                Some(Value::Boolean(true)) => Ok(values),
                _ => Err(failure.unwrap_or_else(|| lost(values.front()))),
            },
            Err(error) => Err(failure.unwrap_or_else(|| Failure {
                message: error.to_string(),
                traceback: String::new(),
            })),
        }
    }

    // ---- processes ----

    /// Ends a process: stop what it runs, clean up, let go of everything it owns.
    /// `budget_ms` limits all cleanups together when a whole generation goes.
    fn finish(&mut self, process: u32, outcome: Outcome, mut budget_ms: Option<&mut f32>) {
        let mut stopped = Vec::new();
        let (cleanups, package) = {
            let mut sched = self.ctx.sched.borrow_mut();
            let Some(state) = sched.processes.get_mut(&process) else {
                return;
            };
            let found = (std::mem::take(&mut state.cleanups), state.package);
            let ids: Vec<u64> = sched
                .tasks
                .iter()
                .filter(|(_, task)| task.process == Some(process))
                .map(|(id, _)| *id)
                .collect();
            for id in ids {
                stopped.extend(sched.tasks.remove(&id).and_then(|task| task.wait));
            }
            found
        };
        for wait in stopped {
            self.ctx.give_up(&wait);
        }
        self.stop_recordings(process);
        for f in cleanups.into_iter().rev() {
            let callback = Callback {
                f,
                process: Some(process),
                package,
                binding: None,
            };
            let Some(left) = budget_ms.as_deref_mut() else {
                self.start(&callback, Purpose::Cleanup, MultiValue::new());
                continue;
            };
            if *left <= 0.0 {
                tracing::warn!("no time left for the remaining cleanups of the old scripts");
                break;
            }
            let before = self.spent(package);
            self.start(&callback, Purpose::Cleanup, MultiValue::new());
            *left -= (self.spent(package) - before) as f32;
        }
        // A cleanup may have switched the microphone on again.
        self.stop_recordings(process);
        if outcome != Outcome::Completed {
            let owner = self.ctx.owner_of(Some(process));
            self.ctx.shared.services.silence(owner);
        }
        self.release(process);
        let ended = self.ctx.sched.borrow_mut().processes.remove(&process);
        if let Some(state) = ended {
            let seconds = self.ctx.now_us.get().saturating_sub(state.started_us) as f32 * 1e-6;
            self.ctx.notice(Notice::ProcessEnded {
                id: process,
                name: state.name,
                outcome,
                seconds,
            });
        }
    }

    fn stop_recordings(&self, process: u32) {
        let mut sched = self.ctx.sched.borrow_mut();
        for (id, _) in sched.recordings.extract_if(|_, of| *of == Some(process)) {
            self.ctx.shared.services.cancel(id);
        }
    }

    fn spent(&self, package: usize) -> f64 {
        let packages = self.ctx.packages.borrow();
        packages.get(package).map_or(0.0, |p| p.stats.total_ms)
    }

    fn release(&mut self, process: u32) {
        let owner = self.ctx.owner_of(Some(process));
        {
            let mut sched = self.ctx.sched.borrow_mut();
            let of = Some(process);
            // Cleanups cannot wait, but one may have been interrupted.
            sched.tasks.retain(|_, task| task.process != of);
            sched.bindings.retain(|_, binding| binding.process != of);
            sched.timers.retain(|_, timer| timer.callback.process != of);
            sched
                .watches
                .retain(|_, watch| watch.callback.process != of);
            sched.grabs.retain(|_, (_, _, owner)| *owner != of);
            sched.targets.retain(|_, (_, owner, _)| *owner != of);
            sched.follows.retain(|_, (_, owner)| *owner != of);
            sched
                .tagged
                .retain(|(_, _, callback)| callback.process != of);
            sched.awaitables.retain(|_, (_, owner)| *owner != of);
        }
        self.ctx
            .items
            .borrow_mut()
            .retain(|_, item| item.owner != owner);
        self.ctx.send(Command::Release {
            owner,
            fade: RELEASE_FADE_S,
        });
    }

    /// The generation is about to be replaced: every process ends, with its cleanups.
    pub fn retire(&mut self, now_us: u64) {
        self.ctx.now_us.set(now_us);
        let mut budget = SWAP_CLEANUP_MS;
        let processes: Vec<u32> = self.ctx.sched.borrow().processes.keys().copied().collect();
        for process in processes {
            self.ctx.sched.borrow_mut().end(process, Outcome::Cancelled);
            self.finish(process, Outcome::Cancelled, Some(&mut budget));
        }
        let mut sched = self.ctx.sched.borrow_mut();
        let replies: Vec<Id> = sched.replies.drain().map(|(id, _)| id).collect();
        let recordings: Vec<Id> = sched.recordings.drain().map(|(id, _)| id).collect();
        drop(sched);
        for id in replies.into_iter().chain(recordings) {
            self.ctx.shared.services.cancel(id);
        }
        self.ctx.shared.services.silence(self.ctx.owner_of(None));
        self.tell_host();
    }

    /// Cancels every process, as going to sleep does.
    pub fn cancel_all(&mut self) {
        let mut sched = self.ctx.sched.borrow_mut();
        let processes: Vec<u32> = sched.processes.keys().copied().collect();
        for process in processes {
            sched.end(process, Outcome::Cancelled);
        }
    }

    // ---- looking in from outside ----

    /// Runs `code` as a handler of the user's own package.
    pub fn eval(&mut self, code: &str, number: u64) {
        let (package, env) = {
            let packages = self.ctx.packages.borrow();
            let Some(last) = packages.len().checked_sub(1) else {
                drop(packages);
                self.ctx.notice(Notice::Evaluated {
                    id: number,
                    result: Err("no script is loaded".into()),
                });
                return;
            };
            (last, packages[last].env.clone())
        };
        let compile = |source: String| {
            self.lua
                .load(source)
                .set_name("=eval")
                .set_mode(ChunkMode::Text)
                .set_environment(env.clone())
                .into_function()
        };
        // An expression shows its value; anything else runs as it is.
        let chunk = compile(format!("return {code}")).or_else(|_| compile(code.to_owned()));
        match chunk {
            Ok(f) => {
                let callback = Callback {
                    f,
                    process: None,
                    package,
                    binding: None,
                };
                self.start(&callback, Purpose::Eval(number), MultiValue::new());
            }
            Err(error) => self.ctx.notice(Notice::Evaluated {
                id: number,
                result: Err(vm::syntax_message(&error)),
            }),
        }
    }

    pub fn inspect(&self) -> Report {
        report::of(&self.ctx, &self.lua)
    }
}

/// Whether an event is what a `p:wait` asked for.
fn satisfies(wanted: Option<Phase>, phase: Phase) -> bool {
    match wanted {
        None => matches!(phase, Phase::Began | Phase::Fired),
        // Waiting for the end of something that is cancelled must not take for ever.
        Some(Phase::Ended) => matches!(phase, Phase::Ended | Phase::Cancelled | Phase::Fired),
        Some(wanted) => wanted == phase || phase == Phase::Fired,
    }
}

/// An error nobody could look at: the error handler itself had no stack or memory left.
fn lost(value: Option<&Value>) -> Failure {
    let message = match value {
        Some(value @ (Value::String(_) | Value::Error(_))) => crate::ctx::message_of(value),
        _ => "the script ran out of stack or memory".into(),
    };
    Failure {
        message,
        traceback: String::new(),
    }
}

/// `run(f, …)`: calls `f` and turns an error into a [`Failure`] with its place and traceback. It is
/// written in Luau because a coroutine cannot wait across a Rust function.
fn boundary(lua: &Lua, ctx: &Rc<Ctx>) -> mlua::Result<Function> {
    let context = ctx.clone();
    let on_error = lua.create_function(move |lua, error: Value| {
        // Its time may be up; describing the error is not its fault.
        context.clock.disarm();
        *context.failure.borrow_mut() = Some(report::failure(lua, &error));
        Ok(())
    })?;
    lua.load("local on_error = ...\nreturn function(f, ...) return xpcall(f, on_error, ...) end")
        .set_name(format!("={PRELUDE}"))
        .set_environment(vm::environment(lua, &refs::base(lua)?)?)
        .call(on_error)
}
