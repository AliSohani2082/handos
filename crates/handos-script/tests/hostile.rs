//! Scripts that are wrong or mean no good. None of them may take the runtime down, hold it up, or
//! stop the handlers of another package.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod bench;

use std::time::{Duration, Instant};

use bench::Bench;
use handos_model::{HostEvent, Role, event::Phase};
use handos_script::{Bundle, Grants, Package, bundle::USER};

/// What goes wrong, and what the message has to say about it.
const ATTACKS: [(&str, &str, &str); 29] = [
    (
        "endless loop",
        "while true do end",
        "init.luau:1: stopped after 50 ms",
    ),
    (
        "endless loop in pcall",
        "while true do pcall(function() while true do end end) end",
        "init.luau:1: stopped after 50 ms",
    ),
    (
        "endless loop after a wait",
        "handos.desktop.clipboard.set('x')\nwhile true do end",
        "init.luau:2: stopped after 50 ms",
    ),
    (
        "memory bomb",
        "local t = {} for i = 1, 1e9 do t[i] = string.rep('x', 1024) .. i end",
        "",
    ),
    (
        "memory bomb in pcall",
        "while true do pcall(function() local t = {} while true do \
         table.insert(t, string.rep('y', 4096)) end end) end",
        "",
    ),
    (
        "string doubling",
        "local s = 'x' while true do s = s .. s end",
        "",
    ),
    ("one huge string", "local s = string.rep('x', 2^30)", ""),
    (
        "deep recursion",
        "local function f(n) return f(n + 1) + 1 end f(1)",
        "stack overflow",
    ),
    (
        "deep recursion at the memory limit",
        "local hog = {} pcall(function() while true do table.insert(hog, string.rep('z', 65536)) \
         end end) local function f(n) return f(n + 1) + 1 end f(1)",
        "",
    ),
    (
        "recursion through pcall",
        "local function f() pcall(f) end f() error('got through')",
        "init.luau:1: got through",
    ),
    (
        "huge error value",
        "local e = {} for i = 1, 1e6 do e[i] = i end error(e)",
        "",
    ),
    (
        "error value that hides",
        "error(setmetatable({}, { __tostring = function() while true do end end }))",
        "init.luau:1: a table was raised as an error",
    ),
    (
        "error value with a trap",
        "error(setmetatable({}, { __index = function() while true do end end }))",
        "init.luau:1: a table was raised as an error",
    ),
    (
        "nil index",
        "local x\nprint(x.y)",
        "init.luau:2: attempt to index nil with 'y'",
    ),
    (
        "nil call",
        "nope()",
        "init.luau:1: attempt to call a nil value",
    ),
    (
        "arithmetic",
        "return 1 + {}",
        "init.luau:1: attempt to perform arithmetic (add)",
    ),
    (
        "error without a value",
        "error()",
        "init.luau:1: nothing was raised as an error",
    ),
    (
        "error with a function",
        "error(print)",
        "init.luau:1: a function was raised as an error",
    ),
    (
        "wrong receiver",
        "handos.hand.right.index.tip.offset(1, 2, 3)",
        "init.luau:1: invalid_argument: `point` of point:offset must be a Point",
    ),
    (
        "unknown part of the API",
        "handos.desktop.clik()",
        "init.luau:1: invalid_argument: h.desktop has no \"clik\"",
    ),
    (
        "not a number",
        "handos.canvas.text({ text = 'x', at = { 0/0, 1 } })",
        "init.luau:1: invalid_argument: `at` of h.canvas.text must be a Point",
    ),
    (
        "no such note",
        "handos.audio.play({ note = 'H9' })",
        "init.luau:1: invalid_argument: `note` of h.audio.play must be a note",
    ),
    (
        "table that contains itself",
        "local t = {} t.t = t handos.json.encode(t)",
        "init.luau:1: invalid_argument",
    ),
    (
        "text that is not text",
        "handos.canvas.text({ text = '\\xff\\xfe', at = { 1, 1 } })",
        "init.luau:1: invalid_argument: `text` of h.canvas.text must be a string",
    ),
    (
        "canvas flood",
        "handos.flow('flood', function(p) while true do for _ = 1, 50 do \
         handos.canvas.text({ text = 'x', at = { 1, 1 } }) end p:sleep(0) end end):start()",
        "init.luau:1: invalid_argument: the canvas is full",
    ),
    (
        "signal mixed with itself",
        "local p = handos.hand.right.palm.center for _ = 1, 60 do \
         p = handos.signal.lerp(p, p, 0.5) end handos.canvas.text({ text = 'x', at = p })",
        "init.luau:1: invalid_argument: this signal is made of more than 256 parts",
    ),
    (
        "endless chain of signals",
        "local p = handos.hand.right.palm.center while true do p = p:offset(1, 0) end",
        "init.luau:1: invalid_argument: this signal is made of more than 256 parts",
    ),
    (
        "endlessly nested trigger",
        "local t = handos.gesture.present({ hand = 'left' }) while true do \
         t = handos.gesture.all({ t }) end",
        "init.luau:1: invalid_argument: a trigger may be made of at most 128 parts",
    ),
    (
        "metamethods that wait",
        "local t = setmetatable({}, { __index = function() coroutine.yield() end }) print(t.x)",
        "",
    ),
];

const WITNESS: &str = r#"
handos.on(handos.gesture.present({ hand = "left" }), function() print("alive") end)
"#;

/// A package that must not notice anything, and the user's script with an attack in a handler.
fn attacked(source: &str) -> Bench {
    attacked_within(50.0, source)
}

/// A slow machine may need longer than usual to fill the memory.
fn attacked_within(hard_ms: f32, source: &str) -> Bench {
    let attack = format!(
        "handos.on(handos.gesture.pinch({{ hand = \"right\" }}), function() {source}\nend)"
    );
    let mut bench = Bench::empty(|options| {
        options.limits.memory = 16 << 20;
        options.limits.hard_ms = hard_ms;
    });
    bench
        .apply(Bundle {
            packages: vec![
                Package::from_source("witness", WITNESS, Grants::default()),
                Package::from_source(USER, &attack, Grants::everything()),
            ],
        })
        .unwrap();
    bench
}

fn alive(bench: &mut Bench) -> bool {
    bench.take_log();
    let present = bench.listen("present(left)");
    let event = bench.trigger(present, Phase::Began, Some(Role::Left));
    bench.event(HostEvent::Trigger(event));
    bench.take_log() == ["alive"]
}

#[test]
fn no_script_can_take_the_others_down() {
    let mut wrong = Vec::new();
    for (name, source, message) in ATTACKS {
        let mut bench = attacked(source);
        let started = Instant::now();
        bench.does("pinch(right, index)", Phase::Began);
        if source.contains("clipboard.set") {
            let asked = bench.asked().0;
            bench.reply(asked, Ok(handos_model::event::Reply::Done));
        }
        let took = started.elapsed();
        assert!(took < Duration::from_secs(4), "{name}: {took:?}");
        let errors = bench.errors();
        assert!(!errors.is_empty(), "{name}: no error was reported");
        if !errors[0].contains(message) {
            wrong.push(format!("{name}: {errors:?}"));
        }
        assert!(errors[0].len() < 1_000, "{name}: {} bytes", errors[0].len());
        assert!(alive(&mut bench), "{name}: the other package is dead");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_script_that_eats_its_memory_twice_is_stopped() {
    let mut bench = attacked_within(
        2_000.0,
        "hog = hog or {} while true do table.insert(hog, string.rep('z', 9000) .. #hog) end",
    );
    bench.does("pinch(right, index)", Phase::Began);
    let generation = bench.runtime.generation();
    assert_eq!(generation, Some(2), "{:?}", bench.errors());
    assert!(alive(&mut bench), "it was started again");
    bench.does("pinch(right, index)", Phase::Began);
    assert_eq!(bench.runtime.generation(), None);
    assert!(bench.errors().last().unwrap().contains("are stopped"));
    // Applying it once more is up to the user.
    bench.apply(Bundle::from_source(WITNESS)).unwrap();
    assert!(alive(&mut bench));
}

#[test]
fn many_small_waits_do_not_starve_the_rest() {
    let mut bench =
        attacked("handos.flow('f', function(p) while true do p:sleep(0) end end):start()");
    // `settle` would never come to an end with a process that always has something to do.
    let id = bench.listen("pinch(right, index)");
    let event = bench.trigger(id, Phase::Began, Some(Role::Right));
    bench.runtime.handle(HostEvent::Trigger(event));
    for _ in 0..1_000 {
        bench.runtime.step(bench.now);
    }
    let present = bench.listen("present(left)");
    let event = bench.trigger(present, Phase::Began, Some(Role::Left));
    bench.runtime.handle(HostEvent::Trigger(event));
    bench.runtime.step(bench.now);
    bench.notices.append(&mut bench.runtime.take_notices());
    assert_eq!(bench.take_log(), ["alive"]);
}
