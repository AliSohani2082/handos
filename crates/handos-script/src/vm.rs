//! A Luau state for untrusted scripts: sandboxed, limited in memory, and interrupted when a turn
//! uses too much processor time.

use std::{cell::Cell, rc::Rc};

use mlua::{Lua, LuaOptions, StdLib, Table, Value, VmState, chunk::Compiler};
use rustix::time::{ClockId, clock_gettime};

use crate::report;

/// Limits from `limits:` in `handos.yaml`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Bytes for the whole VM.
    pub memory: usize,
    /// A turn longer than this is counted and shown by `handos inspect`. Milliseconds.
    pub soft_ms: f32,
    /// A turn longer than this is stopped with an error. Milliseconds.
    pub hard_ms: f32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory: 64 << 20,
            soft_ms: 2.0,
            hard_ms: 50.0,
        }
    }
}

/// What a turn gets on top once it seems to be over its limit, in nanoseconds.
const EXTRA_NS: u64 = 5_000_000;

/// Processor time this thread has used, in nanoseconds. Not wall time: on a busy machine a
/// harmless turn may be paused for longer than any budget.
fn cpu_ns() -> u64 {
    let t = clock_gettime(ClockId::ThreadCPUTime);
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

/// Measures the running turn and says when it has to stop.
#[derive(Debug, Default)]
pub(crate) struct TurnClock {
    started: Cell<u64>,
    limit: Cell<u64>,
    checks: Cell<u32>,
    armed: Cell<bool>,
    /// The time at which a turn that seems to be over its limit is stopped, if it still runs then.
    last_call: Cell<Option<u64>>,
    expired: Cell<bool>,
}

impl TurnClock {
    pub fn begin(&self, limit_ms: f32) {
        self.started.set(cpu_ns());
        self.limit.set((limit_ms.max(0.0) * 1e6) as u64);
        self.checks.set(0);
        self.last_call.set(None);
        self.expired.set(false);
        self.armed.set(true);
    }

    /// Milliseconds the turn has taken.
    pub fn end(&self) -> f32 {
        self.armed.set(false);
        cpu_ns().saturating_sub(self.started.get()) as f32 * 1e-6
    }

    /// The error of this turn is being reported: let the reporting code run.
    pub fn disarm(&self) {
        self.armed.set(false);
    }

    /// Runs work of the host's that does not count towards the turn.
    pub fn exclude<T>(&self, work: impl FnOnce() -> T) -> T {
        let before = cpu_ns();
        let result = work();
        let spent = cpu_ns().saturating_sub(before);
        self.started.set(self.started.get() + spent);
        result
    }

    /// Called at every loop iteration and function call, so it reads the clock only now and then.
    /// Once over the limit it stays over it: a `pcall` that swallows the first error meets the next
    /// one right away.
    fn over(&self) -> bool {
        if !self.armed.get() {
            return false;
        }
        if self.expired.get() {
            return true;
        }
        let checks = self.checks.get().wrapping_add(1);
        self.checks.set(checks);
        if checks % 64 == 0 {
            let used = cpu_ns().saturating_sub(self.started.get());
            self.expired.set(self.too_long(used));
        }
        self.expired.get()
    }

    /// Whether to stop a turn that has used this much. Being over the limit once proves nothing:
    /// the clock of a virtual computer goes on while its host lets it wait, now and then for longer
    /// than the limit. A script that really runs away is still at it a little later.
    fn too_long(&self, used: u64) -> bool {
        if used <= self.limit.get() {
            return false;
        }
        match self.last_call.get() {
            Some(end) => used > end,
            None => {
                self.last_call.set(Some(used + EXTRA_NS));
                false
            }
        }
    }
}

/// Globals a script gets, besides `handos`, `require` and `print`. `getfenv` and `setfenv` are
/// missing on purpose (they reach into other scripts), and so is `loadstring`.
const GLOBALS: [&str; 30] = [
    "_VERSION",
    "assert",
    "bit32",
    "buffer",
    "coroutine",
    "debug",
    "error",
    "getmetatable",
    "ipairs",
    "math",
    "next",
    "os",
    "pairs",
    "pcall",
    "rawequal",
    "rawget",
    "rawlen",
    "rawset",
    "select",
    "setmetatable",
    "string",
    "table",
    "tonumber",
    "tostring",
    "type",
    "typeof",
    "unpack",
    "utf8",
    "vector",
    "xpcall",
];

/// A fresh state and the read-only table every package environment falls back to.
pub(crate) fn create(limits: &Limits, clock: &Rc<TurnClock>) -> mlua::Result<(Lua, Table)> {
    let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::default())?;
    lua.set_compiler(compiler());
    let interrupt = clock.clone();
    lua.set_interrupt(move |lua| {
        if !interrupt.over() {
            return Ok(VmState::Continue);
        }
        // Said here because a coroutine that has waited once has no stack left when its error is
        // reported.
        let place = report::interrupted_at(lua)
            .map(|place| format!("{place}: "))
            .unwrap_or_default();
        Err(mlua::Error::runtime(format!(
            "{place}stopped after {} ms: a script may not run that long without waiting",
            interrupt.limit.get() / 1_000_000
        )))
    });
    let all = lua.globals();
    let base = lua.create_table()?;
    for name in GLOBALS {
        let value: Value = all.raw_get(name)?;
        if !value.is_nil() {
            base.raw_set(name, value)?;
        }
    }
    base.set_readonly(true);
    // Luau looks up the names a chunk uses once, when it loads, in these globals and not in the
    // chunk's own environment. A name left here would be reachable whatever `base` says.
    for pair in all.pairs::<Value, Value>().collect::<Vec<_>>() {
        let (name, _) = pair?;
        let kept = name.as_string().is_some_and(|name| {
            GLOBALS
                .iter()
                .any(|kept| name.as_bytes() == kept.as_bytes())
        });
        if !kept {
            all.raw_set(name, Value::Nil)?;
        }
    }
    lua.sandbox(true)?;
    lua.set_memory_limit(limits.memory)?;
    Ok((lua, base))
}

/// The environment one package runs in: its own globals over the shared read-only ones.
pub(crate) fn environment(lua: &Lua, base: &Table) -> mlua::Result<Table> {
    let env = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.raw_set("__index", base)?;
    // Scripts get no handle on the chain itself.
    meta.raw_set("__metatable", false)?;
    env.set_metatable(Some(meta))?;
    env.raw_set("_G", &env)?;
    env.set_safeenv(true);
    Ok(env)
}

/// The message of a compile error, which begins with the file and line.
pub(crate) fn syntax_message(error: &mlua::Error) -> String {
    match error {
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn compiler() -> Compiler {
    Compiler::new().set_optimization_level(1).set_debug_level(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vm() -> (Lua, Table, Rc<TurnClock>) {
        let clock = Rc::new(TurnClock::default());
        let (lua, base) = create(
            &Limits {
                memory: 8 << 20,
                ..Limits::default()
            },
            &clock,
        )
        .unwrap();
        let env = environment(&lua, &base).unwrap();
        (lua, env, clock)
    }

    fn run(source: &str) -> mlua::Result<Value> {
        let (lua, env, clock) = vm();
        clock.begin(20.0);
        let result = lua.load(source).set_environment(env).eval::<Value>();
        clock.end();
        // Values belong to the VM; keep it alive while the test looks at them.
        std::mem::forget(lua);
        result
    }

    #[test]
    fn a_pause_of_the_computer_does_not_stop_a_turn() {
        let clock = TurnClock::default();
        clock.begin(20.0);
        assert!(!clock.too_long(1_000_000));
        // 70 ms at once: nobody can tell whether the script did that.
        assert!(!clock.too_long(71_000_000));
        assert!(!clock.too_long(71_000_000 + EXTRA_NS));
        // It is still running after that, so it was the script.
        assert!(clock.too_long(71_000_001 + EXTRA_NS));
        // The next turn begins afresh.
        clock.begin(20.0);
        assert!(!clock.too_long(71_000_000));
    }

    #[test]
    fn the_dangerous_globals_are_gone() {
        for name in [
            "getfenv",
            "setfenv",
            "loadstring",
            "load",
            "dofile",
            "io",
            "package",
            "require",
            "newproxy",
            "collectgarbage",
            "print",
        ] {
            // Three ways to reach a global: resolved when loading, at run time, by name.
            for source in [
                format!("return {name}"),
                format!("local x = {name}; {name} = nil; return x"),
                format!("return _G.{name}"),
            ] {
                let value = run(&source).unwrap();
                assert!(value.is_nil(), "{name} is reachable: {source}");
            }
        }
    }

    #[test]
    fn libraries_and_their_metatables_cannot_be_changed() {
        for attack in [
            "string.format = nil",
            "math.pi = 3",
            "getmetatable('').__index = {}",
            "rawset(table, 'insert', nil)",
        ] {
            assert!(run(attack).is_err(), "{attack}");
        }
        // Assigning to a name of a library only shadows it for this package.
        assert!(run("math = nil").is_ok());
    }

    #[test]
    fn globals_stay_inside_their_environment() {
        let (lua, env, _clock) = vm();
        let base = env
            .metatable()
            .unwrap()
            .raw_get::<Table>("__index")
            .unwrap();
        let other = environment(&lua, &base).unwrap();
        lua.load("leak = 1; _G.other = 2")
            .set_environment(env)
            .exec()
            .unwrap();
        let seen: (Value, Value) = lua
            .load("return leak, other")
            .set_environment(other)
            .eval()
            .unwrap();
        assert!(seen.0.is_nil() && seen.1.is_nil());
    }

    #[test]
    fn a_turn_over_its_budget_is_stopped_even_inside_pcall() {
        for loops in [
            "while true do end",
            "while true do pcall(function() while true do end end) end",
            "pcall(function() while true do end end) while true do end",
        ] {
            let err = run(loops).unwrap_err().to_string();
            assert!(err.contains("stopped after 20 ms"), "{loops}: {err}");
        }
        let err = run("local function f() return f() end return f()").unwrap_err();
        assert!(err.to_string().contains("stack overflow"), "{err}");
    }

    #[test]
    fn memory_is_limited_and_the_vm_survives() {
        let (lua, env, _clock) = vm();
        for bomb in [
            "local t = {} for i = 1, 1e9 do t[i] = {} end",
            "local s = 'x' while true do s = s .. s end",
        ] {
            assert!(lua.load(bomb).set_environment(env.clone()).exec().is_err());
            lua.gc_collect().unwrap();
        }
        let ok: i32 = lua
            .load("return 1 + 1")
            .set_environment(env)
            .eval()
            .unwrap();
        assert_eq!(ok, 2);
    }
}
