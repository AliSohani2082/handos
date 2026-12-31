//! The host functions behind the `handos` table. `runtime/prelude.luau` wraps them into the public
//! API; scripts never see them directly. Each returns `true, …` or `false, code, message`, because
//! an error raised by Rust would reach Luau without its code.

mod args;
mod canvas;
mod convert;
mod desktop;
mod flow;
mod gesture;
mod services;
mod signal;
mod system;

use std::rc::Rc;

use handos_model::{ApiError, Id};
use mlua::{IntoLua, IntoLuaMulti, Lua, MultiValue, Table, Value};

pub(crate) use args::Args;
pub(crate) use canvas::remember;
pub(crate) use convert::{event_table, hand_table, position, reply_values};
pub(crate) use flow::start as start_process;

use crate::{
    ctx::Ctx,
    sched::{Arm, Due, Job, Purpose, Wait},
};

/// Why a host function failed: something the script did, or the VM itself.
pub(crate) enum Fault {
    Api(ApiError),
    Lua(mlua::Error),
}

impl From<ApiError> for Fault {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<mlua::Error> for Fault {
    fn from(error: mlua::Error) -> Self {
        Self::Lua(error)
    }
}

pub(crate) type Outcome<T> = Result<T, Fault>;

/// A host function call: the generation it is in and the package whose `handos` table it came
/// through, which decides what it may do.
pub(crate) struct Call<'a> {
    pub lua: &'a Lua,
    pub ctx: &'a Rc<Ctx>,
    pub package: usize,
    /// The public name of the function, for messages.
    pub name: &'static str,
}

/// Whether a function that needs a capability acts or only shows what it would do.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    Really,
    /// `handos preview`.
    Pretend,
}

impl Call<'_> {
    /// Fails while the top level of a script runs.
    pub fn running(&self) -> Result<(), ApiError> {
        self.ctx.require_running(self.name)
    }

    /// Checks the capability of an *action*. In a preview it is announced instead of done.
    pub fn act(&self, capability: &str, what: impl FnOnce() -> String) -> Outcome<Act> {
        self.running()?;
        self.declare(capability, what)
    }

    /// The same for a declaration, which is also allowed while the script loads.
    pub fn declare(&self, capability: &str, what: impl FnOnce() -> String) -> Outcome<Act> {
        self.ctx.allow(self.package, capability)?;
        if !self.ctx.simulate {
            return Ok(Act::Really);
        }
        self.ctx.announce(self.package, &what());
        Ok(Act::Pretend)
    }

    /// Checks the capability of a *question*: a preview has no answer to give.
    pub fn ask(&self, capability: &str) -> Outcome<()> {
        self.running()?;
        self.ctx.allow(self.package, capability)?;
        if self.ctx.simulate {
            return Err(ApiError::unsupported(format!(
                "{} does not work in a preview; use `handos apply`",
                self.name
            ))
            .into());
        }
        Ok(())
    }

    /// The coroutine that would wait. Async functions suspend the one the scheduler resumed, so
    /// they cannot be called from one the script made itself.
    pub fn task(&self) -> Outcome<u64> {
        self.running()?;
        let current = self.lua.current_thread();
        let sched = self.ctx.sched.borrow();
        self.ctx
            .running
            .get()
            .task
            .filter(|id| {
                sched.tasks.get(id).is_some_and(|task| {
                    task.thread == current && !matches!(task.purpose, Purpose::Cleanup)
                })
            })
            .ok_or_else(|| {
                ApiError::unsupported(format!(
                    "{} has to wait, which it cannot do here: call it from a handler or a flow, \
                     not from a cleanup, a coroutine of your own, or a function that must answer \
                     at once",
                    self.name
                ))
                .into()
            })
    }

    /// Makes the running coroutine wait for the answer to `id` when it yields next.
    pub fn await_reply(&self, id: Id, job: Job, seconds: f32) {
        let Some(task) = self.ctx.running.get().task else {
            return;
        };
        let wait = {
            let mut sched = self.ctx.sched.borrow_mut();
            sched.replies.insert(id, task);
            sched.schedule(self.ctx.after(seconds), Due::Reply(id));
            Wait {
                token: sched.next(),
                arms: vec![Arm::Reply { id, job }],
            }
        };
        self.ctx.wait(wait);
    }
}

/// Collects host functions into the `raw` table handed to the prelude.
pub(crate) struct Raw<'a> {
    pub lua: &'a Lua,
    pub table: Table,
    ctx: Rc<Ctx>,
    package: usize,
}

impl Raw<'_> {
    /// `name` is the key in `raw`, `call` what messages call the function.
    pub fn add<R: IntoLuaMulti>(
        &self,
        name: &str,
        call: &'static str,
        f: impl Fn(&Call, &Args) -> Outcome<R> + 'static,
    ) -> mlua::Result<()> {
        let (ctx, package) = (self.ctx.clone(), self.package);
        let function = self.lua.create_function(move |lua, values: MultiValue| {
            let args = Args {
                call,
                values: values.into_iter().collect(),
            };
            let call = Call {
                lua,
                ctx: &ctx,
                package,
                name: call,
            };
            match f(&call, &args) {
                Ok(values) => {
                    let mut out = values.into_lua_multi(lua)?;
                    out.push_front(Value::Boolean(true));
                    Ok(out)
                }
                Err(Fault::Api(error)) => {
                    (false, error.code.as_str(), error.message).into_lua_multi(lua)
                }
                Err(Fault::Lua(error)) => Err(error),
            }
        })?;
        self.table.raw_set(name, function)
    }

    pub fn set(&self, name: &str, value: impl IntoLua) -> mlua::Result<()> {
        self.table.raw_set(name, value)
    }
}

/// Every host function, bound to one package.
pub(crate) fn raw_table(lua: &Lua, ctx: &Rc<Ctx>, package: usize) -> mlua::Result<Table> {
    let raw = Raw {
        lua,
        table: lua.create_table()?,
        ctx: ctx.clone(),
        package,
    };
    signal::register(&raw)?;
    gesture::register(&raw)?;
    canvas::register(&raw)?;
    desktop::register(&raw)?;
    flow::register(&raw)?;
    services::register(&raw)?;
    system::register(&raw)?;
    raw.table.set_readonly(true);
    Ok(raw.table)
}
