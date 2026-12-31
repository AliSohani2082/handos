//! What a generation has to run: coroutines and what they wait for, registered handlers, timers,
//! flows and their processes. Plain bookkeeping; `generation.rs` does the running.

use std::collections::{BTreeMap, HashMap, VecDeque};

use handos_model::{
    Bool, Id, Num, Point, Role, Trigger,
    event::{Phase, TriggerEvent},
    signal::Cell,
};
use mlua::{Function, MultiValue, Table, Thread, Value};

/// A Luau function the host will call, and on whose behalf.
#[derive(Clone)]
pub(crate) struct Callback {
    pub f: Function,
    /// The process that registered it, if any: what it creates belongs to that process.
    pub process: Option<u32>,
    pub package: usize,
    /// The registration it came from, so that three errors in a row can switch it off.
    pub binding: Option<Id>,
}

pub(crate) enum Purpose {
    Handler,
    /// The function of a process.
    Main,
    /// `p:spawn`; the id completes when it returns.
    Child(Id),
    Cleanup,
    Eval(u64),
}

/// One coroutine.
pub(crate) struct Task {
    pub thread: Thread,
    pub process: Option<u32>,
    pub package: usize,
    pub binding: Option<Id>,
    pub purpose: Purpose,
    pub wait: Option<Wait>,
}

/// What a suspended coroutine is waiting for. The first arm to come true resumes it with its
/// position (from 1) and value; a deadline resumes it with 0.
pub(crate) struct Wait {
    /// Tells this wait from earlier ones of the same coroutine, for timers that fire late.
    pub token: u64,
    pub arms: Vec<Arm>,
}

pub(crate) enum Arm {
    /// `None` accepts the beginning of the trigger, or its firing.
    Trigger {
        id: Id,
        phase: Option<Phase>,
    },
    At(u64),
    Awaitable(Id),
    /// An async host call. It is answered with `true, value` or `false, code, message`.
    Reply {
        id: Id,
        job: Job,
    },
}

/// Who has to be told when an async call is given up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    /// `Services::cancel`.
    Service,
    /// The host forgets it when the owner is released.
    Desktop,
}

pub(crate) struct Binding {
    /// Began, changed, ended, cancelled, in this order; a one-shot trigger uses the first.
    pub on: [Option<Function>; 4],
    pub process: Option<u32>,
    pub package: usize,
    pub mode: String,
    /// Where the script made it, such as `init.luau:12`.
    pub place: String,
    pub trigger: Trigger,
    /// Gestures that were told to have begun and not yet how they ended, per [`slot`].
    pub active: [bool; 3],
    /// A `changed` handler that is still waiting for something; the next one is skipped.
    pub changing: Option<u64>,
    pub events: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Concurrency {
    /// The trigger is ignored while a process runs.
    #[default]
    Single,
    /// The running process is cancelled first.
    Restart,
    Parallel,
}

pub(crate) struct Flow {
    pub name: String,
    pub f: Function,
    pub package: usize,
    pub concurrency: Concurrency,
    pub timeout: Option<f32>,
    pub keep_asleep: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Failed,
    Cancelled,
    TimedOut,
}

impl Outcome {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
        }
    }
}

pub(crate) struct Process {
    pub flow: Id,
    pub name: String,
    pub package: usize,
    pub cleanups: Vec<Function>,
    pub state: Option<String>,
    pub started_us: u64,
    /// Its end has been decided; nothing of it runs any more except cleanups.
    pub ending: bool,
}

pub(crate) struct Timer {
    pub callback: Callback,
    /// Seconds between calls; `None` runs once.
    pub every: Option<f32>,
    /// A call that is still waiting for something; the next one is skipped.
    pub running: Option<u64>,
}

/// What a due time means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Due {
    /// A wait of this task with this token: the deadline (0) or the arm at that position.
    Wait {
        task: u64,
        token: u64,
        arm: usize,
    },
    Timer(Id),
    Watch(Id),
    /// A flow's `timeout`.
    Process(u32),
    /// A host that never answers must not hang a coroutine for ever.
    Reply(Id),
}

pub(crate) enum Watched {
    Point(Point),
    Num(Num),
    Bool(Bool),
}

pub(crate) struct Watch {
    pub signal: Watched,
    pub callback: Callback,
    pub interval_us: u64,
    pub next_us: u64,
    /// The value last reported; `Some(None)` is "it does not exist".
    pub last: Option<Option<[f32; 2]>>,
    /// A call that is still waiting for something; the next one is skipped.
    pub running: Option<u64>,
    /// A [`Due::Watch`] is on its way.
    pub scheduled: bool,
}

/// `h.gesture.custom`: a function called once per tracking frame for a score.
pub(crate) struct Recogniser {
    pub name: String,
    pub f: Function,
    pub package: usize,
    pub score: Cell,
    /// Frames in a row over the budget.
    pub slow: u32,
    pub disabled: bool,
}

pub(crate) struct ModeHooks {
    pub enter: Option<Callback>,
    pub exit: Option<Callback>,
}

#[derive(Clone, Default)]
pub(crate) struct GrabCallbacks {
    pub hover: Option<Callback>,
    pub grab: Option<Callback>,
    pub detach: Option<Callback>,
    pub drop: Option<Callback>,
    pub cancel: Option<Callback>,
}

impl GrabCallbacks {
    pub fn all(&mut self) -> impl Iterator<Item = &mut Callback> {
        let all = [
            &mut self.hover,
            &mut self.grab,
            &mut self.detach,
            &mut self.drop,
            &mut self.cancel,
        ];
        all.into_iter().flatten()
    }
}

#[derive(Clone, Default)]
pub(crate) struct TargetCallbacks {
    pub accepts: Option<Callback>,
    pub enter: Option<Callback>,
    pub leave: Option<Callback>,
    pub drop: Option<Callback>,
}

/// Work that became possible while something else was running.
pub(crate) enum Ready {
    /// Resume a coroutine, if it still waits for what it waited for then.
    Resume {
        task: u64,
        token: u64,
        with: MultiValue,
    },
    /// Start a new coroutine.
    Call {
        callback: Callback,
        purpose: Purpose,
        with: MultiValue,
    },
    Finish(u32, Outcome),
}

impl Ready {
    /// A handler to run with one argument.
    pub fn handler(callback: Callback, with: Table) -> Self {
        Self::Call {
            callback,
            purpose: Purpose::Handler,
            with: MultiValue::from_iter([Value::Table(with)]),
        }
    }
}

/// Something `p:wait` can wait for besides triggers and time.
pub(crate) enum Awaited {
    Pending,
    Done(Value),
}

#[derive(Default)]
pub(crate) struct Sched {
    pub tasks: HashMap<u64, Task>,
    pub ready: VecDeque<Ready>,
    pub bindings: HashMap<Id, Binding>,
    pub flows: HashMap<Id, Flow>,
    pub processes: BTreeMap<u32, Process>,
    pub timers: HashMap<Id, Timer>,
    pub due: BTreeMap<(u64, u64), Due>,
    /// Trigger registrations made by a wait.
    pub waiting: HashMap<Id, u64>,
    /// Async calls in flight, by the task that made them.
    pub replies: HashMap<Id, u64>,
    /// Recordings and child tasks, and the process each belongs to.
    pub awaitables: HashMap<Id, (Awaited, Option<u32>)>,
    pub watches: BTreeMap<Id, Watch>,
    pub recognisers: Vec<Recogniser>,
    pub modes: HashMap<String, ModeHooks>,
    /// The item, the callbacks and the process of each grab.
    pub grabs: HashMap<Id, (Id, GrabCallbacks, Option<u32>)>,
    /// The callbacks and the process of each target, and what the script made it from.
    pub targets: HashMap<Id, (TargetCallbacks, Option<u32>, Value)>,
    /// `pointer.follow`: the mode it is live in and the process it belongs to.
    pub follows: HashMap<Id, (String, Option<u32>)>,
    pub on_ready: Vec<Callback>,
    /// `h.canvas.each`: who wants to know about items with a tag.
    pub tagged: Vec<(Id, String, Callback)>,
    /// Live recordings and the process each belongs to.
    pub recordings: HashMap<Id, Option<u32>>,
    /// When each registration last failed.
    pub errors: HashMap<Id, VecDeque<u64>>,
    sequence: u64,
}

impl Sched {
    pub fn next(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    pub fn schedule(&mut self, at_us: u64, due: Due) {
        let sequence = self.next();
        self.due.insert((at_us, sequence), due);
    }

    /// Looks at a watch at `at_us`, whether or not the hands moved by then.
    pub fn schedule_watch(&mut self, id: Id, at_us: u64) {
        if let Some(watch) = self.watches.get_mut(&id)
            && !std::mem::replace(&mut watch.scheduled, true)
        {
            self.schedule(at_us, Due::Watch(id));
        }
    }

    /// The next thing that is due at `now_us`.
    pub fn pop_due(&mut self, now_us: u64) -> Option<Due> {
        let entry = self.due.first_entry()?;
        (entry.key().0 <= now_us).then(|| entry.remove())
    }

    pub fn next_due(&self) -> Option<u64> {
        self.due.first_key_value().map(|((at, _), _)| *at)
    }

    /// Decides how a process ends. False if that had already been decided.
    pub fn end(&mut self, process: u32, outcome: Outcome) -> bool {
        match self.processes.get_mut(&process) {
            Some(state) if !state.ending => {
                state.ending = true;
                self.ready.push_back(Ready::Finish(process, outcome));
                true
            }
            _ => false,
        }
    }

    pub fn process_running(&self, process: u32) -> bool {
        self.processes.get(&process).is_some_and(|p| !p.ending)
    }

    /// Records an error of a registration and says whether it was the third in ten seconds.
    pub fn failed_too_often(&mut self, binding: Id, now_us: u64) -> bool {
        const WINDOW_US: u64 = 10_000_000;
        const LIMIT: usize = 3;
        let errors = self.errors.entry(binding).or_default();
        errors.retain(|at| now_us.saturating_sub(*at) < WINDOW_US);
        errors.push_back(now_us);
        errors.len() >= LIMIT
    }
}

/// `changed` events wait here, only the newest per registration and hand.
#[derive(Default)]
pub(crate) struct Latest(Vec<TriggerEvent>);

impl Latest {
    pub fn put(&mut self, event: TriggerEvent) {
        match self.0.iter_mut().find(|e| same(e, event.id, event.hand)) {
            Some(slot) => *slot = event,
            None => self.0.push(event),
        }
    }

    /// The gesture ended: what it looked like before no longer matters.
    pub fn forget(&mut self, id: Id, hand: Option<Role>) {
        self.0.retain(|e| !same(e, id, hand));
    }

    pub fn pop(&mut self) -> Option<TriggerEvent> {
        (!self.0.is_empty()).then(|| self.0.remove(0))
    }
}

fn same(event: &TriggerEvent, id: Id, hand: Option<Role>) -> bool {
    event.id == id && event.hand == hand
}

/// The slot of [`Binding::active`] for a hand.
pub(crate) fn slot(hand: Option<Role>) -> usize {
    match hand {
        Some(Role::Left) => 0,
        Some(Role::Right) => 1,
        None => 2,
    }
}
