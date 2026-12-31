//! Timers, logging, introspection and loading, and what the prelude hands back to Rust.

use handos_model::command::Level;
use mlua::{Function, Table, Value, chunk::ChunkMode};

use super::{Raw, convert};
use crate::{
    LogLevel, Notice,
    ctx::{Parts, refs},
    sched::{Callback, Due, Timer},
    std_lib, values, vm,
};

/// Raised only when a stable function changes incompatibly.
pub(crate) const API: u32 = 1;
/// `h.every(0, f)` would keep the script thread busy for ever.
const MIN_INTERVAL_S: f32 = 0.005;

pub(super) fn register(raw: &Raw) -> mlua::Result<()> {
    raw.set("api", API)?;
    raw.set("version", env!("CARGO_PKG_VERSION"))?;
    raw.set("null", Value::NULL)?;
    raw.add("config", "h.config", |c, _| {
        Ok(convert::from_json(c.lua, &c.ctx.shared.config.borrow())?)
    })?;

    raw.add("after", "h.after", |c, a| {
        Ok(timer(
            c,
            a.seconds(0, "seconds")?,
            a.function(1, "fn")?,
            false,
        ))
    })?;
    raw.add("every", "h.every", |c, a| {
        Ok(timer(
            c,
            a.seconds(0, "seconds")?,
            a.function(1, "fn")?,
            true,
        ))
    })?;
    raw.add("on_ready", "h.on_ready", |c, a| {
        let running = c.ctx.running.get();
        let callback = Callback {
            f: a.function(0, "fn")?,
            process: None,
            package: running.package,
            binding: None,
        };
        c.ctx.sched.borrow_mut().on_ready.push(callback);
        Ok(())
    })?;
    raw.add(
        "time",
        "h.time",
        |c, _| Ok(c.ctx.now_us.get() as f64 * 1e-6),
    )?;
    raw.add("log", "h.log", |c, a| {
        let level = match a.string(0, "level")?.as_str() {
            "debug" => LogLevel::Debug,
            "warn" => LogLevel::Warn,
            "error" => LogLevel::Error,
            _ => LogLevel::Info,
        };
        c.ctx.notice(Notice::Log {
            package: c.ctx.package_name(c.package),
            level,
            text: a.string(1, "text")?,
        });
        Ok(())
    })?;
    // How `h.log` prints a table.
    raw.add("show", "h.log", |_, a| {
        Ok(crate::report::show_all(a.values.iter().cloned().collect()))
    })?;
    raw.add("notify", "h.notify", |c, a| {
        let text = a.string(0, "text")?;
        let o = a.opts(1)?;
        let levels = [
            ("info", Level::Info),
            ("warn", Level::Warn),
            ("error", Level::Error),
        ];
        let level = o.choice("level", &levels)?.unwrap_or_default();
        o.finish()?;
        c.ctx.toast(text, level);
        Ok(())
    })?;
    raw.add("can", "h.can", |c, a| {
        Ok(c.ctx.can(c.package, &a.string(0, "capability")?))
    })?;
    raw.add("supports", "h.backend.supports", |c, a| {
        let name = a.string(0, "feature")?;
        Ok(c.ctx.shared.features.borrow().contains(&name))
    })?;

    // The source of a module, compiled for the calling package; `nil` when it has none like it.
    raw.add("module", "require", |c, a| {
        let name = a.string(0, "name")?;
        let packages = c.ctx.packages.borrow();
        let Some(package) = packages.get(c.package) else {
            return Ok(None);
        };
        let Some((file, source)) = package.source.module(&name) else {
            return Ok(None);
        };
        let chunk = c
            .lua
            .load(source)
            .set_name(format!("={}", package.source.chunk_name(file)))
            .set_mode(ChunkMode::Text)
            .set_environment(package.env.clone())
            .into_function();
        Ok(Some(chunk.map_err(|error| {
            handos_model::ApiError::invalid(vm::syntax_message(&error))
        })?))
    })?;
    // A part of the standard library, in an environment of its own with this package's `handos`.
    raw.add("std", "h.std", |c, a| {
        let name = a.string(0, "name")?;
        let handos: Table = c
            .ctx
            .packages
            .borrow()
            .get(c.package)
            .map(|p| p.env.raw_get("handos"))
            .transpose()?
            .ok_or_else(|| mlua::Error::runtime("the package is gone"))?;
        let Some(code) = std_lib::bytecode(&name) else {
            return Ok(None);
        };
        let env = vm::environment(c.lua, &refs::base(c.lua)?)?;
        env.raw_set("handos", handos)?;
        let chunk: Function = c
            .lua
            .load(code)
            .set_name(format!("=std/{name}"))
            .set_mode(ChunkMode::Binary)
            .set_environment(env)
            .into_function()?;
        Ok(Some(chunk))
    })?;

    // Called by the prelude only.
    raw.add("methods", "methods", |c, a| {
        let methods = a.value(1);
        if let Value::Table(methods) = methods {
            methods.set_readonly(true);
            values::set_methods(c.lua, &a.string(0, "kind")?, methods)?;
        }
        Ok(())
    })?;
    raw.add("parts", "parts", |c, a| {
        let table = |index: usize| {
            a.value(index)
                .as_table()
                .cloned()
                .ok_or_else(|| mlua::Error::runtime("the prelude is broken"))
        };
        refs::set_position(c.lua, table(4)?)?;
        let parts = Parts {
            hands: [table(0)?, table(1)?],
            item: table(2)?,
            process: table(3)?,
        };
        if let Some(package) = c.ctx.packages.borrow_mut().get_mut(c.package) {
            package.parts = Some(parts);
        }
        Ok(())
    })
}

fn timer(c: &super::Call, seconds: f32, f: Function, repeat: bool) -> f64 {
    let id = c.ctx.next_id();
    let running = c.ctx.running.get();
    let seconds = if repeat {
        seconds.max(MIN_INTERVAL_S)
    } else {
        seconds
    };
    let timer = Timer {
        callback: Callback {
            f,
            process: running.process,
            package: running.package,
            binding: Some(id),
        },
        every: repeat.then_some(seconds),
        running: None,
    };
    let mut sched = c.ctx.sched.borrow_mut();
    sched.timers.insert(id, timer);
    sched.schedule(c.ctx.after(seconds), Due::Timer(id));
    id.0 as f64
}
