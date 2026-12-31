//! Replacing scripts while they run, previewing, evaluating, and what packages may do.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod bench;

use bench::Bench;
use handos_model::{Command, HostEvent, Owner, Role, command::Level, event::Phase};
use handos_script::{Bundle, Ceilings, Grants, LogLevel, Notice, Package, bundle::USER};

const PINCH: &str = "pinch(right, index)";

fn swaps(bench: &Bench) -> Vec<u32> {
    bench
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::Swap { generation, .. } => Some(*generation),
            _ => None,
        })
        .collect()
}

#[test]
fn a_broken_script_leaves_the_running_one_alone() {
    let good = r#"
local h = handos
h.on(h.gesture.pinch({ hand = h.hand.right }), function() print("still here") end)
"#;
    let mut bench = Bench::new(good);
    let before = bench.commands.len();
    for (broken, message) in [
        (
            "local x = = 1",
            "init.luau:1: Expected identifier when parsing expression, got '='",
        ),
        (
            "handos.on()",
            "init.luau:1: invalid_argument: `trigger` of h.on must be a trigger",
        ),
        ("error('at the top')", "init.luau:1: at the top"),
        (
            "handos.desktop.click()",
            "init.luau:1: load_phase: h.desktop.click cannot be used",
        ),
        (
            "local g = handos.gesture\n\nhandos.on(g.present(), print, { mode = \"drwa\" })\nhandos.mode.define(\"draw\")",
            "init.luau:3: there is no mode `drwa`; did you mean `draw`?",
        ),
        ("while true do end", "init.luau:1: stopped after 500 ms"),
    ] {
        let error = bench.apply(Bundle::from_source(broken)).unwrap_err();
        assert!(error.message.starts_with(message), "{}", error.message);
        assert_eq!(error.package, USER);
    }
    assert_eq!(bench.commands.len(), before, "nothing reached the host");
    bench.does(PINCH, Phase::Began);
    assert_eq!(bench.take_log(), ["still here"]);
    assert_eq!(swaps(&bench), [1]);
}

#[test]
fn a_new_generation_replaces_everything_the_old_one_had() {
    let script = r#"
local h = handos
h.on_ready(function() print("ready") end)
h.every(1, function() print("tick") end)
h.flow("f", { trigger = h.gesture.pinch({ hand = h.hand.right }) }, function(p)
  p:on_cleanup(function() print("cleaned") end)
  h.canvas.text({ text = "hello", at = h.hand.right.index.tip })
  p:sleep(100)
end)
"#;
    let mut bench = Bench::new(script);
    bench.does(PINCH, Phase::Began);
    let old = bench.listen(PINCH);
    bench.advance(1.0);
    assert_eq!(bench.take_log(), ["ready", "tick"]);
    bench.apply(Bundle::from_source(script)).unwrap();
    // The cleanup of the old one came before the swap, `ready` after it.
    assert_eq!(bench.take_log(), ["cleaned", "ready"]);
    assert_eq!(swaps(&bench), [1, 2]);
    assert!(bench.living().is_empty());
    // An event for the old generation that was still on its way does nothing.
    let late = bench.trigger(old, Phase::Began, Some(Role::Right));
    bench.event(HostEvent::Trigger(late));
    bench.advance(1.0);
    assert_eq!(bench.take_log(), ["tick"]);
    bench.runtime.unload(bench.now);
    bench.settle();
    bench.advance(5.0);
    assert!(bench.log().is_empty());
    bench.no_errors();
}

#[test]
fn cleanups_have_only_so_much_time_when_scripts_are_replaced() {
    let mut bench = Bench::empty(|options| options.limits.hard_ms = 50.0);
    let slow = Bundle::from_source(
        r#"
local h = handos
h.flow("f", { trigger = h.gesture.pinch({ hand = h.hand.right }) }, function(p)
  for i = 1, 40 do
    p:on_cleanup(function()
      print("cleanup")
      while true do end
    end)
  end
  p:sleep(100)
end)
"#,
    );
    bench.apply(slow).unwrap();
    bench.does(PINCH, Phase::Began);
    bench.apply(Bundle::from_source("")).unwrap();
    // Each is stopped after 50 ms, or a little later on a busy machine, and all of them together
    // after 200.
    let ran = bench.take_log().len();
    assert!((2..=5).contains(&ran), "{ran}");
}

#[test]
fn a_preview_only_says_what_it_would_do() {
    let mut bench = Bench::new("handos.on_ready(function() print('applied') end)");
    let preview = Bundle::from_source(
        r#"
local h = handos
h.on(h.gesture.pinch({ hand = h.hand.right }), function()
  h.desktop.click("left")
  h.desktop.type("hello")
  h.store.set("n", 1)
  h.audio.play({ note = "C4" })
  h.canvas.text({ text = "drawn", at = h.point(1, 1) })
  print(pcall(h.desktop.clipboard.get))
end)
"#,
    );
    bench.runtime.preview(&preview, bench.now).unwrap();
    bench.settle();
    assert!(bench.runtime.previewing());
    bench.does(PINCH, Phase::Began);
    assert!(bench.actions().is_empty());
    assert_eq!(
        bench.toasts(),
        [
            "preview: would click the left button",
            "preview: would type \"hello\"",
            "preview: would store `n`",
        ]
    );
    assert_eq!(
        bench.services.with(|s| (s.played.len(), s.store.len())),
        (1, 0)
    );
    assert_eq!(bench.living().len(), 1);
    assert!(
        bench
            .log()
            .last()
            .unwrap()
            .contains("does not work in a preview")
    );

    bench.take_log();
    assert!(bench.runtime.stop_preview(bench.now).unwrap());
    bench.settle();
    assert_eq!(bench.take_log(), ["applied"]);
    assert!(!bench.runtime.stop_preview(bench.now).unwrap());
    assert_eq!(bench.runtime.generation(), Some(3));
}

#[test]
fn checking_a_bundle_changes_nothing() {
    let bench = Bench::new("print('one')");
    let bundle = Bundle::from_source(
        r#"
local h = handos
print("loading")
h.on(h.gesture.pinch({ hand = h.hand.right }):hold(0.3), print)
h.flow("web", { trigger = h.gesture.present({ hand = "left" }) }, print)
"#,
    );
    let checked = bench.runtime.check(&bundle, 0).unwrap();
    let places: Vec<_> = checked
        .report
        .bindings
        .iter()
        .map(|b| (b.place.as_str(), b.trigger.as_str(), b.flow.as_deref()))
        .collect();
    assert_eq!(
        places,
        [
            ("init.luau:4", "pinch(right, index):hold(0.3)", None),
            ("init.luau:5", "present(left)", Some("web")),
        ]
    );
    assert_eq!(checked.notices.len(), 1);
    assert_eq!(bench.runtime.generation(), Some(1));
    assert_eq!(bench.log(), ["one"]);
}

#[test]
fn code_from_the_command_line_runs_in_the_scripts_own_world() {
    let mut bench = Bench::new("count = 7\nlocal hidden = 1");
    let mut eval = |code: &str| {
        bench.runtime.eval(code, 5, bench.now);
        bench.settle();
        bench.advance(1.0);
        match bench.notices.pop() {
            Some(Notice::Evaluated { id: 5, result }) => result,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(eval("count + 1"), Ok("8".into()));
    assert_eq!(eval("count = 9"), Ok(String::new()));
    assert_eq!(
        eval("count, { 1, x = 'y' }"),
        Ok("9, { 1, x = \"y\" }".into())
    );
    assert_eq!(eval("hidden"), Ok("nil".into()));
    assert_eq!(eval("handos.hand.right:pose()"), Ok("open, 1".into()));
    assert!(eval("1 +").unwrap_err().starts_with("eval:1:"));
    assert_eq!(eval("error('no')"), Err("eval:1: no".into()));

    let mut bench = Bench::empty(|options| options.allow_eval = false);
    bench.apply(Bundle::from_source("")).unwrap();
    bench.runtime.eval("1", 5, 0);
    let refused = Notice::Evaluated {
        id: 5,
        result: Err("`control.eval` is off in handos.yaml".into()),
    };
    assert_eq!(bench.runtime.take_notices(), [refused]);
}

fn package(name: &str, source: &str, grants: &[&str]) -> Package {
    Package::from_source(name, source, Grants::only(grants.iter().copied()))
}

#[test]
fn modules_are_loaded_once_per_package_and_cycles_are_found() {
    let source = r#"
local a, again = require("a"), require("a")
print(a.name, a == again, require("sub/deep"))
for _, name in { "../secret", "nope", "b" } do
  local ok, e = pcall(require, name)
  print(e.message)
end
"#;
    let user = Package::from_source(USER, source, Grants::everything())
        .with_module("a", "print('loading a') return { name = 'a' }")
        .with_module("sub/deep", "return 'deep'")
        .with_module("b", "return require('b')");
    let other = package("other", "print(pcall(require, 'a'))", &[]);
    let mut bench = Bench::empty(|_| {});
    bench
        .apply(Bundle {
            packages: vec![other, user],
        })
        .unwrap();
    assert_eq!(
        bench.take_log(),
        [
            "false other/init.luau:1: invalid_argument: there is no module \"a\": no file modules/a.luau",
            "loading a",
            "a true deep",
            "there is no module \"../secret\": no file modules/../secret.luau",
            "there is no module \"nope\": no file modules/nope.luau",
            "module \"b\" is not ready: it requires itself, or failed",
        ]
    );
}

#[test]
fn a_mistake_in_a_module_nobody_uses_yet_is_found_too() {
    let user = Package::from_source(USER, "print(1)", Grants::everything())
        .with_module("draft", "local x = \nreturn {");
    let error = Bench::empty(|_| {}).apply(Bundle::of(user)).unwrap_err();
    assert!(
        error.message.starts_with("modules/draft.luau:2:"),
        "{}",
        error.message
    );
}

#[test]
fn a_package_may_only_do_what_it_was_allowed() {
    let source = r#"
local h = handos
print(h.can("input.pointer"), h.can("input.keyboard"), h.can("net:a.com"), h.can("net:b.com"))
h.on(h.gesture.pinch({ hand = h.hand.right }), function()
  h.desktop.click()
  for i = 1, 3 do
    local ok, e = pcall(h.desktop.key, "ctrl+c")
    print(e.code, e.message)
  end
  print(select(2, pcall(h.http.request, { url = "https://b.com/x" })).code)
  print(select(2, pcall(h.secret, "KEY")).code)
end)
"#;
    let mut bench = Bench::empty(|_| {});
    let allowed = ["input.pointer", "net:a.com"];
    bench
        .apply(Bundle::of(package("notes", source, &allowed)))
        .unwrap();
    assert_eq!(bench.take_log(), ["true false true false"]);
    bench.does(PINCH, Phase::Began);
    let hint = "notes may not use `input.keyboard`; allow it with \
                `handos grant notes input.keyboard`";
    let mut expected = vec![format!("capability_denied {hint}"); 3];
    expected.extend([
        "capability_denied".to_owned(),
        "capability_denied".to_owned(),
    ]);
    assert_eq!(bench.take_log(), expected);
    assert_eq!(
        bench.actions(),
        ["Click { button: Left, at: None, count: 1 }"]
    );
    // Each refusal is shown once, however often it happens.
    let warnings = bench
        .commands
        .iter()
        .filter(|c| {
            matches!(
                c,
                Command::Toast {
                    level: Level::Warn,
                    ..
                }
            )
        })
        .count();
    assert_eq!(warnings, 3);
    let denied = &bench.runtime.inspect().unwrap().packages[0].denied;
    assert_eq!(denied[..], ["input.keyboard", "net:b.com", "secret:KEY"]);
}

#[test]
fn a_ceiling_holds_for_the_users_own_scripts_too() {
    let mut bench = Bench::empty(|options| {
        options.ceilings = Ceilings::deny(["process.spawn"]);
    });
    bench
        .apply(Bundle::from_source(
            "local h = handos\nh.on_ready(function() print(pcall(h.desktop.exec, 'ls')) end)",
        ))
        .unwrap();
    assert_eq!(
        bench.take_log(),
        [
            "false init.luau:2: capability_denied: `process.spawn:ls` is switched off under \
             `permissions:` in handos.yaml"
        ]
    );
}

#[test]
fn packages_cannot_reach_each_other() {
    let first = package(
        "first",
        r#"
shared = "leaked"
handos.on(handos.gesture.pinch({ hand = "right" }), function()
  handos.canvas.text({ text = "mine", at = handos.point(1, 1), tags = { "word" } })
end)
print(pcall(function() handos.desktop = nil end))
print(pcall(function() string.format = nil end))
"#,
        &[],
    );
    let second = package(
        "second",
        r#"
print(shared, #handos.canvas.find({ tag = "word" }))
handos.on(handos.gesture.pinch({ hand = "right" }), function()
  print(#handos.canvas.find({ tag = "word" }), handos.desktop ~= nil)
end)
"#,
        &[],
    );
    let mut bench = Bench::empty(|_| {});
    bench
        .apply(Bundle {
            packages: vec![first, second],
        })
        .unwrap();
    let both: Vec<_> = bench.listens().iter().map(|l| l.id).collect();
    for id in both {
        let event = bench.trigger(id, Phase::Began, Some(Role::Right));
        bench.event(HostEvent::Trigger(event));
    }
    let log = bench.take_log();
    assert!(
        log[0].contains("attempt to modify a readonly table"),
        "{log:?}"
    );
    assert!(
        log[1].contains("attempt to modify a readonly table"),
        "{log:?}"
    );
    assert_eq!(log[2..], ["nil 0", "0 true"]);
    bench.no_errors();
}

#[test]
fn stored_values_and_settings_come_back() {
    let mut bench = Bench::new(
        r#"
local h = handos
print(h.config.pointer.hand, h.config.clutch)
print(pcall(function() h.config.pointer.hand = "left" end))
h.on_ready(function()
  h.store.set("k", { deep = { list = { 1, h.json.null }, gone = h.json.null } })
  print(h.json.encode(h.store.get("k").deep), h.store.get("other"))
  h.store.delete("k")
  print(h.store.get("k"))
end)
"#,
    );
    let log = bench.take_log();
    assert_eq!(log[0], "right nil");
    assert!(log[1].contains("readonly"), "{log:?}");
    assert_eq!(log[2..], [r#"{"list":[1,null]} nil"#, "nil"]);
    bench.no_errors();
}

#[test]
fn what_a_script_prints_is_readable() {
    let bench = Bench::new(
        r#"
local h = handos
print("text", 1, 1.5, true, nil, { 1, { a = "b" } })
print(h, h.hand.left, h.hand.left.index, h.hand.right.palm)
h.log.warn("careful")
"#,
    );
    let logged: Vec<_> = bench
        .notices
        .iter()
        .filter_map(|n| match n {
            Notice::Log { level, text, .. } => Some((*level, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        logged,
        [
            (LogLevel::Info, "text 1 1.5 true nil { 1, { a = \"b\" } }"),
            (
                LogLevel::Info,
                "handos left hand left index finger right palm"
            ),
            (LogLevel::Warn, "careful"),
        ]
    );
}

#[test]
fn every_command_belongs_to_somebody_of_this_generation() {
    let mut bench = Bench::new(
        r#"
local h = handos
h.flow("f", { trigger = h.gesture.pinch({ hand = h.hand.right }) }, function(p)
  h.canvas.text({ text = "of the process", at = h.point(1, 1) })
  p:sleep(1)
end)
h.on_ready(function() h.canvas.text({ text = "of the script", at = h.point(1, 1) }) end)
"#,
    );
    bench.does(PINCH, Phase::Began);
    let owners: Vec<_> = bench.items().iter().map(|item| item.owner).collect();
    assert_eq!(owners[0], Owner::Generation(1));
    assert!(matches!(owners[1], Owner::Process { generation: 1, .. }));
}
