//! `h.flow` and the methods of a process.

use handos_model::{
    ApiError, Command, Id,
    event::Phase,
    trigger::{Listen, Resource, Scope},
};
use mlua::{MultiValue, Table, Value};

use super::{Args, Call, Outcome, Raw, gesture};
use crate::{
    ctx::Ctx,
    sched::{
        Arm, Awaited, Binding, Callback, Concurrency, Due, Flow, Outcome as End, Process, Purpose,
        Ready, Wait,
    },
    values::{self, Awaitable},
};

/// Runaway `parallel` flows stop here.
const MAX_PARALLEL: usize = 16;
const MAX_TASKS: usize = 1_000;

pub(super) fn register(raw: &Raw) -> mlua::Result<()> {
    raw.add("flow", "h.flow", flow)?;
    raw.add("flow_start", "flow:start", |c, a| {
        c.running()?;
        let process = start(c.ctx, c.lua, a.id(0)?, a.value(1))?;
        Ok(match process {
            Some(process) => Value::Table(process),
            None => Value::Nil,
        })
    })?;

    // One function under three names, so that messages say which was called.
    for (name, call) in [
        ("wait", "p:wait"),
        ("wait_any", "p:wait_any"),
        ("sleep", "p:sleep"),
    ] {
        raw.add(name, call, |c, a| {
            inside(c, a)?;
            let phases = "\"began\", \"changed\", \"ended\" or \"cancelled\"";
            let phase = a.maybe(3, "phase", phases, |v| {
                Phase::parse(&v.as_string()?.to_str().ok()?)
            })?;
            wait(c, a, phase)
        })?;
    }
    raw.add("join", "task:join", |c, a| {
        let task = c.task()?;
        let id = awaitable(&a.value(0)).ok_or_else(|| a.wrong("task", "a task", &a.value(0)))?;
        suspend(c, task, vec![Arm::Awaitable(id)], None);
        Ok(())
    })?;
    raw.add("spawn", "p:spawn", |c, a| {
        let process = running(c, a)?;
        let f = a.function(1, "fn")?;
        let id = c.ctx.next_id();
        let mut sched = c.ctx.sched.borrow_mut();
        if sched.tasks.len() >= MAX_TASKS {
            return Err(ApiError::invalid("too many tasks are waiting at once").into());
        }
        sched
            .awaitables
            .insert(id, (Awaited::Pending, Some(process)));
        sched.ready.push_back(Ready::Call {
            callback: Callback {
                f,
                process: Some(process),
                package: c.package,
                binding: None,
            },
            purpose: Purpose::Child(id),
            with: MultiValue::new(),
        });
        Ok(Awaitable(id))
    })?;
    raw.add("claim", "p:claim", |c, a| {
        let process = running(c, a)?;
        let names = gesture::resources(a, 1)?;
        let resources: Option<Vec<Resource>> = names.iter().map(|name| name.bind(None)).collect();
        let resources = resources.ok_or_else(|| {
            ApiError::invalid("p:claim takes a definite hand: hand:left or hand:right, not any")
        })?;
        c.ctx.send(Command::Claim {
            owner: c.ctx.owner_of(Some(process)),
            resources,
        });
        Ok(())
    })?;
    raw.add("process_mode", "p:push_mode", |c, a| {
        let process = running(c, a)?;
        let name = a.string(1, "name")?;
        c.ctx.require_mode(&name)?;
        let id = c.ctx.next_id();
        c.ctx.send(Command::PushMode {
            id,
            owner: c.ctx.owner_of(Some(process)),
            name,
        });
        Ok(id.0 as f64)
    })?;
    raw.add("state", "p:state", |c, a| {
        let process = running(c, a)?;
        let label = a.string(1, "label")?;
        if let Some(process) = c.ctx.sched.borrow_mut().processes.get_mut(&process) {
            process.state = Some(label);
        }
        Ok(())
    })?;
    raw.add("detach", "p:detach", |c, a| {
        let process = running(c, a)?;
        let (id, _) = a.item(1)?;
        let (owner, mine) = (c.ctx.owner_of(None), c.ctx.owner_of(Some(process)));
        if c.ctx
            .items
            .borrow()
            .get(&id)
            .is_none_or(|i| i.owner != mine)
        {
            return Ok(());
        }
        let family = c.ctx.family(id);
        for id in &family {
            if let Some(item) = c.ctx.items.borrow_mut().get_mut(id) {
                item.owner = owner;
            }
        }
        // What makes it grabbable goes with it, or a plucked word could never be moved again.
        for (item, callbacks, of) in c.ctx.sched.borrow_mut().grabs.values_mut() {
            if family.contains(item) {
                *of = None;
                for callback in callbacks.all() {
                    callback.process = None;
                }
            }
        }
        c.ctx.send(Command::Own { id, owner });
        Ok(())
    })?;
    raw.add("on_cleanup", "p:on_cleanup", |c, a| {
        let process = running(c, a)?;
        let f = a.function(1, "fn")?;
        if let Some(process) = c.ctx.sched.borrow_mut().processes.get_mut(&process) {
            process.cleanups.push(f);
        }
        Ok(())
    })?;
    raw.add("cancel", "p:cancel", |c, a| {
        c.running()?;
        let id = process_id(a)?;
        Ok(cancel(c, id))
    })?;
    raw.add("process_alive", "p:alive", |c, a| {
        Ok(c.ctx.sched.borrow().process_running(process_id(a)?))
    })
}

fn process_id(a: &Args) -> Result<u32, ApiError> {
    a.read(0, "p", "a process", |value| {
        let table = value.as_table()?;
        values::finite(&table.raw_get("process").ok()?).map(|id| id as u32)
    })
}

/// The process of a method call, which must not have ended.
fn running(c: &Call, a: &Args) -> Result<u32, ApiError> {
    let process = process_id(a)?;
    if c.ctx.sched.borrow().process_running(process) {
        return Ok(process);
    }
    Err(ApiError::invalid(format!(
        "{}: this process has already ended",
        c.name
    )))
}

/// The same for methods that suspend: only the process itself can wait.
fn inside(c: &Call, a: &Args) -> Outcome<u32> {
    let process = running(c, a)?;
    if c.ctx.running.get().process != Some(process) {
        return Err(ApiError::invalid(format!(
            "{} only works inside its own flow function",
            c.name
        ))
        .into());
    }
    c.task()?;
    Ok(process)
}

fn flow(c: &Call, a: &Args) -> Outcome<f64> {
    let name = a.string(0, "name")?;
    let o = a.opts(1)?;
    let f = a.function(2, "fn")?;
    let trigger = o.trigger("trigger")?;
    let mode = gesture::mode_option(c, &o)?;
    let concurrency = [
        ("single", Concurrency::Single),
        ("restart", Concurrency::Restart),
        ("parallel", Concurrency::Parallel),
    ];
    let running = c.ctx.running.get();
    let flow = Flow {
        name,
        f,
        package: running.package,
        concurrency: o.choice("concurrency", &concurrency)?.unwrap_or_default(),
        timeout: o.positive("timeout")?,
        keep_asleep: o
            .choice("on_sleep", &[("cancel", false), ("keep", true)])?
            .unwrap_or(false),
    };
    o.finish()?;
    let id = c.ctx.next_id();
    if let Some(trigger) = trigger {
        let binding = Binding {
            on: [None, None, None, None],
            process: running.process,
            package: running.package,
            mode: mode.clone(),
            place: c.ctx.caller(c.lua),
            trigger: trigger.clone(),
            active: [false; 3],
            changing: None,
            events: 0,
        };
        c.ctx.sched.borrow_mut().bindings.insert(id, binding);
        c.ctx.send(Command::Listen(Listen {
            id,
            owner: c.ctx.owner(),
            trigger,
            scope: Scope::Mode(mode),
        }));
    }
    c.ctx.sched.borrow_mut().flows.insert(id, flow);
    Ok(id.0 as f64)
}

/// Creates a process of `flow` that begins after the current turn. `None` when the flow's
/// `concurrency` does not let another one start.
pub(crate) fn start(
    ctx: &Ctx,
    lua: &mlua::Lua,
    flow_id: Id,
    event: Value,
) -> Outcome<Option<Table>> {
    let mut sched = ctx.sched.borrow_mut();
    let Some(flow) = sched.flows.get(&flow_id) else {
        return Err(ApiError::invalid("this flow does not exist any more").into());
    };
    let (name, f, package) = (flow.name.clone(), flow.f.clone(), flow.package);
    let (concurrency, timeout) = (flow.concurrency, flow.timeout);
    let alive: Vec<u32> = sched
        .processes
        .iter()
        .filter(|(_, process)| process.flow == flow_id && !process.ending)
        .map(|(id, _)| *id)
        .collect();
    match concurrency {
        Concurrency::Single if !alive.is_empty() => return Ok(None),
        Concurrency::Parallel if alive.len() >= MAX_PARALLEL => return Ok(None),
        Concurrency::Restart => {
            for process in alive {
                sched.end(process, End::Cancelled);
            }
        }
        _ => {}
    }
    let id = sched.next() as u32;
    let handle = lua.create_table_with_capacity(0, 2)?;
    handle.raw_set("process", id)?;
    handle.raw_set("name", name.as_str())?;
    let packages = ctx.packages.borrow();
    let parts = packages.get(package).and_then(|p| p.parts.as_ref());
    handle.set_metatable(parts.map(|parts| parts.process.clone()))?;
    sched.processes.insert(
        id,
        Process {
            flow: flow_id,
            name: name.clone(),
            package,
            cleanups: Vec::new(),
            state: None,
            started_us: ctx.now_us.get(),
            ending: false,
        },
    );
    if let Some(timeout) = timeout {
        let at = ctx.after(timeout);
        sched.schedule(at, Due::Process(id));
    }
    sched.ready.push_back(Ready::Call {
        callback: Callback {
            f,
            process: Some(id),
            package,
            binding: None,
        },
        purpose: Purpose::Main,
        with: MultiValue::from_iter([Value::Table(handle.clone()), event]),
    });
    drop(sched);
    ctx.notice(crate::Notice::ProcessStarted { id, name });
    Ok(Some(handle))
}

/// `values` is a list of triggers, numbers and awaitables in argument 1, the timeout is argument 2.
fn wait(c: &Call, a: &Args, phase: Option<Phase>) -> Outcome<()> {
    let task = c.task()?;
    let list = a.read(1, "x", "something to wait for", |value| {
        value.as_table().cloned()
    })?;
    let deadline = a
        .maybe(2, "timeout", "a number of seconds", values::seconds)?
        .map(|seconds| c.ctx.after(seconds));
    let list: Vec<Value> = list.sequence_values().collect::<Result<_, _>>()?;
    // Check all of them before the first one is registered.
    if let Some(wrong) = list.iter().find(|value| {
        values::trigger(value).is_none()
            && values::seconds(value).is_none()
            && awaitable(value).is_none()
    }) {
        return Err(ApiError::invalid(format!(
            "{} waits for a trigger, a number of seconds or something like rec.done, got {}",
            c.name,
            values::describe(wrong)
        ))
        .into());
    }
    if list.is_empty() && deadline.is_none() {
        return Err(ApiError::invalid("there is nothing to wait for").into());
    }
    let mut arms = Vec::with_capacity(list.len());
    for value in list {
        if let Some(trigger) = values::trigger(&value) {
            let id = c.ctx.next_id();
            c.ctx.sched.borrow_mut().waiting.insert(id, task);
            c.ctx.send(Command::Listen(Listen {
                id,
                owner: c.ctx.owner(),
                trigger,
                scope: Scope::Wait,
            }));
            arms.push(Arm::Trigger { id, phase });
        } else if let Some(seconds) = values::seconds(&value) {
            arms.push(Arm::At(c.ctx.after(seconds)));
        } else if let Some(id) = awaitable(&value) {
            arms.push(Arm::Awaitable(id));
        }
    }
    suspend(c, task, arms, deadline);
    Ok(())
}

fn suspend(c: &Call, task: u64, arms: Vec<Arm>, deadline: Option<u64>) {
    let wait = {
        let mut sched = c.ctx.sched.borrow_mut();
        let token = sched.next();
        for (index, arm) in arms.iter().enumerate() {
            if let Arm::At(at) = arm {
                let due = Due::Wait {
                    task,
                    token,
                    arm: index + 1,
                };
                sched.schedule(*at, due);
            }
        }
        if let Some(at) = deadline {
            sched.schedule(
                at,
                Due::Wait {
                    task,
                    token,
                    arm: 0,
                },
            );
        }
        Wait { token, arms }
    };
    c.ctx.wait(wait);
}

fn awaitable(value: &Value) -> Option<Id> {
    match value {
        Value::UserData(data) => data.borrow::<Awaitable>().ok().map(|a| a.0),
        _ => None,
    }
}

/// Decides the end of a process. If the caller runs inside it, it must not go on: it then waits for
/// something that never comes, and `true` tells the prelude to yield.
fn cancel(c: &Call, process: u32) -> bool {
    let running = c.ctx.running.get();
    {
        let mut sched = c.ctx.sched.borrow_mut();
        if !sched.end(process, End::Cancelled) {
            return false;
        }
    }
    let own = running.process == Some(process) && c.task().is_ok();
    if own {
        let token = c.ctx.sched.borrow_mut().next();
        c.ctx.wait(Wait {
            token,
            arms: Vec::new(),
        });
    }
    own
}
