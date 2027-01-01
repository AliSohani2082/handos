//! The generations: loading a new one, swapping it in, previewing, evaluating, and starting over
//! when a script used up all its memory.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, mpsc},
};

use handos_model::{Command, HostEvent, Ids, command::Level, service::Services};

use crate::{
    Bundle, Ceilings, Limits, LoadError, Notice, Report, World,
    ctx::{Completion, Shared},
    generation::Generation,
};

/// Running out of memory twice within this time is no accident.
const EXHAUSTED_AGAIN_US: u64 = 60_000_000;

pub struct Options {
    pub services: Arc<dyn Services>,
    /// Shared with the host, so that no id is ever given twice.
    pub ids: Ids,
    pub world: World,
    pub limits: Limits,
    pub ceilings: Ceilings,
    /// Optional abilities of the platform backend, for `h.backend.supports`.
    pub features: Vec<String>,
    /// The settings scripts read as `h.config`: an object.
    pub config: serde_json::Value,
    /// `control.eval` in `handos.yaml`.
    pub allow_eval: bool,
}

/// What [`Runtime::check`] found out about a bundle that loads.
#[derive(Clone, Debug, PartialEq)]
pub struct Checked {
    pub report: Report,
    /// What it printed while loading.
    pub notices: Vec<Notice>,
}

pub struct Runtime {
    shared: Rc<Shared>,
    done: mpsc::Receiver<Completion>,
    limits: Limits,
    allow_eval: bool,
    /// The number of the newest generation.
    number: u32,
    current: Option<Generation>,
    /// What runs now, to load it again.
    loaded: Option<Bundle>,
    /// What [`Runtime::stop_preview`] returns to.
    applied: Option<Bundle>,
    preview: bool,
    exhausted_us: Option<u64>,
    out: Vec<Command>,
}

impl Runtime {
    /// `wake` is called from I/O threads when [`Runtime::step`] has something new to do.
    pub fn new(options: Options, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (sender, done) = mpsc::channel();
        Self {
            shared: Rc::new(Shared {
                ids: options.ids,
                services: options.services,
                world: options.world,
                ceilings: RefCell::new(options.ceilings),
                features: RefCell::new(options.features),
                config: RefCell::new(options.config),
                done: sender,
                wake,
                notices: RefCell::default(),
            }),
            done,
            limits: options.limits,
            allow_eval: options.allow_eval,
            number: 0,
            current: None,
            loaded: None,
            applied: None,
            preview: false,
            exhausted_us: None,
            out: Vec::new(),
        }
    }

    /// Loads a bundle in a VM of its own, looks at it and throws it away.
    pub fn check(&self, bundle: &Bundle, now_us: u64) -> Result<Checked, LoadError> {
        let before = self.shared.notices.take();
        let loaded = Generation::load(bundle, &self.shared, 0, true, self.limits, now_us);
        let notices = self.shared.notices.replace(before);
        loaded.map(|generation| Checked {
            report: generation.inspect(),
            notices,
        })
    }

    /// Replaces the running scripts, or fails and leaves them alone. The number of the new
    /// generation.
    pub fn apply(&mut self, bundle: Bundle, now_us: u64) -> Result<u32, LoadError> {
        let number = self.swap(&bundle, false, now_us)?;
        self.applied = Some(bundle);
        self.exhausted_us = None;
        Ok(number)
    }

    /// Runs a bundle with its desktop actions only announced, until [`Runtime::stop_preview`].
    pub fn preview(&mut self, bundle: &Bundle, now_us: u64) -> Result<u32, LoadError> {
        self.swap(bundle, true, now_us)
    }

    /// Goes back to the applied bundle. False when nothing was being previewed. The preview ends
    /// even if that bundle no longer loads; then nothing runs.
    pub fn stop_preview(&mut self, now_us: u64) -> Result<bool, LoadError> {
        if !self.preview {
            return Ok(false);
        }
        let back = match self.applied.clone() {
            Some(bundle) => self.swap(&bundle, false, now_us).map(|_| true),
            None => Ok(true),
        };
        if self.preview {
            self.unload(now_us);
        }
        back
    }

    fn swap(&mut self, bundle: &Bundle, preview: bool, now_us: u64) -> Result<u32, LoadError> {
        let number = self.number + 1;
        let mut new = Generation::load(bundle, &self.shared, number, preview, self.limits, now_us)?;
        self.number = number;
        let setup = new.ctx.out.take();
        // The old VM is dropped after its last commands were taken.
        self.retire(now_us);
        self.out.push(Command::Swap {
            generation: number,
            setup,
        });
        new.activate();
        self.current = Some(new);
        self.loaded = Some(bundle.clone());
        self.preview = preview;
        Ok(number)
    }

    fn retire(&mut self, now_us: u64) {
        if let Some(mut old) = self.current.take() {
            old.retire(now_us);
            self.out.append(&mut old.ctx.out.borrow_mut());
        }
    }

    /// Stops all scripts.
    pub fn unload(&mut self, now_us: u64) {
        self.retire(now_us);
        self.number += 1;
        self.loaded = None;
        self.preview = false;
        self.out.push(Command::Swap {
            generation: self.number,
            setup: Vec::new(),
        });
    }

    pub fn handle(&mut self, event: HostEvent) {
        if let Some(generation) = &mut self.current {
            generation.handle(event);
        }
    }

    /// Runs one turn. False when there is nothing to do before [`Runtime::next_deadline`].
    pub fn step(&mut self, now_us: u64) -> bool {
        let Some(generation) = &mut self.current else {
            // Answers to a generation that is gone.
            while self.done.try_recv().is_ok() {}
            return false;
        };
        while let Ok((id, result)) = self.done.try_recv() {
            generation.handle(HostEvent::Reply { id, result });
        }
        let worked = generation.step(now_us);
        if generation.exhausted {
            self.start_over(now_us);
            return true;
        }
        worked
    }

    /// The VM is full. Whatever filled it is gone with a fresh one.
    fn start_over(&mut self, now_us: u64) {
        let again = self
            .exhausted_us
            .replace(now_us)
            .is_some_and(|last| now_us.saturating_sub(last) < EXHAUSTED_AGAIN_US);
        let limit = self.limits.memory >> 20;
        let reloaded = match self.loaded.clone() {
            Some(bundle) if !again => self.swap(&bundle, self.preview, now_us).map(|_| ()),
            _ => Err(LoadError::default()),
        };
        let text = match reloaded {
            Ok(()) => format!("the scripts used all of their {limit} MiB and were started again"),
            Err(_) => {
                self.unload(now_us);
                format!(
                    "the scripts used all of their {limit} MiB again and are stopped; run \
                     `handos apply` when they are fixed"
                )
            }
        };
        self.shared.notices.borrow_mut().push(Notice::Error {
            package: String::new(),
            message: text.clone(),
            traceback: String::new(),
        });
        self.out.push(Command::Toast {
            text,
            level: Level::Error,
        });
    }

    /// When the next timer is due.
    pub fn next_deadline(&self) -> Option<u64> {
        self.current.as_ref()?.next_deadline()
    }

    /// What scripts asked for since the last call, in order.
    pub fn take_commands(&mut self) -> Vec<Command> {
        let mut commands = std::mem::take(&mut self.out);
        if let Some(generation) = &self.current {
            commands.append(&mut generation.ctx.out.borrow_mut());
        }
        commands
    }

    pub fn take_notices(&mut self) -> Vec<Notice> {
        self.shared.notices.take()
    }

    /// Runs `code` in the user's own environment. The answer comes as [`Notice::Evaluated`] with
    /// this `id`, once the code has finished.
    pub fn eval(&mut self, code: &str, id: u64, now_us: u64) {
        let refused = match &mut self.current {
            _ if !self.allow_eval => "`control.eval` is off in handos.yaml",
            None => "no script is running",
            Some(generation) => {
                generation.ctx.now_us.set(now_us);
                *generation.ctx.world.borrow_mut() = self.shared.world.latest();
                generation.eval(code, id);
                return;
            }
        };
        self.shared.notices.borrow_mut().push(Notice::Evaluated {
            id,
            result: Err(refused.into()),
        });
    }

    pub fn inspect(&self) -> Option<Report> {
        self.current.as_ref().map(Generation::inspect)
    }

    /// Cancels every process, as going to sleep does.
    pub fn cancel_all(&mut self) {
        if let Some(generation) = &mut self.current {
            generation.cancel_all();
        }
    }

    pub fn set_features(&mut self, features: Vec<String>) {
        *self.shared.features.borrow_mut() = features;
    }

    /// `h.config` of the generations loaded from now on.
    pub fn set_config(&mut self, config: serde_json::Value) {
        *self.shared.config.borrow_mut() = config;
    }

    /// New limits hold from the next turn, except the memory limit, which needs a new VM.
    pub fn reconfigure(&mut self, limits: Limits, ceilings: Ceilings, allow_eval: bool) {
        self.limits = limits;
        self.allow_eval = allow_eval;
        self.permit(ceilings);
    }

    /// What `permissions:` allows from now on.
    pub fn permit(&self, ceilings: Ceilings) {
        *self.shared.ceilings.borrow_mut() = ceilings;
    }

    pub fn generation(&self) -> Option<u32> {
        self.current.as_ref().map(|g| g.ctx.generation)
    }

    pub fn previewing(&self) -> bool {
        self.preview
    }
}
