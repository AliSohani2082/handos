//! Flows, waiting, cancelling, and what happens to handlers that fail or are too slow.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod bench;

use bench::Bench;
use handos_model::{
    Command, HostEvent, Id, Owner, Role,
    event::{GrabPhase, Phase, Reply, TargetPhase},
};
use handos_script::{Notice, Outcome};
use serde_json::json;

const FIST: &str = "pose(right, fist)";

/// Runs `body` as a flow that a fist starts.
fn flow(options: &str, body: &str) -> Bench {
    let mut bench = Bench::new(&format!(
        "local h, g = handos, handos.gesture\n\
         local fist = g.pose({{ hand = h.hand.right, is = \"fist\" }})\n\
         local open = g.pose({{ hand = h.hand.right, is = \"open\" }})\n\
         h.flow(\"test\", {{ trigger = fist, {options} }}, function(p, event)\n{body}\nend)"
    ));
    bench.does(FIST, Phase::Began);
    bench
}

fn ended(bench: &Bench) -> Vec<Outcome> {
    bench
        .notices
        .iter()
        .filter_map(|notice| match notice {
            Notice::ProcessEnded { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .collect()
}

#[test]
fn a_flow_reads_from_top_to_bottom_while_time_passes() {
    let mut bench = flow(
        "",
        r#"
print("began", event.phase, event.hand == h.hand.right)
p:sleep(0.5)
print("slept")
local e = p:wait(open)
print("open", e.phase, e.hand == h.hand.right, e.point.x)
print(p:wait(open, { timeout = 2 }))
print(p:wait_any({ open, 5 }))
print(p:wait_any({ open, timeout = 1 }))
"#,
    );
    assert_eq!(bench.take_log(), ["began began true"]);
    bench.advance(0.4);
    assert!(bench.log().is_empty());
    bench.advance(0.2);
    assert_eq!(bench.take_log(), ["slept"]);
    bench.does("pose(right, open)", Phase::Began);
    assert_eq!(bench.take_log(), ["open began true 500"]);
    bench.advance(2.1);
    assert_eq!(bench.take_log(), ["nil timeout"]);
    bench.advance(5.1);
    assert_eq!(bench.take_log(), ["2 true"]);
    bench.advance(1.1);
    assert_eq!(bench.take_log(), ["nil timeout"]);
    assert_eq!(ended(&bench), [Outcome::Completed]);
    bench.no_errors();
}

#[test]
fn scripts_can_ask_what_the_desktop_can_do_which_may_change() {
    let mut bench = Bench::new(
        r#"local can = handos.backend.supports
handos.every(1, function() print(can("clipboard"), can("windows.focus")) end)"#,
    );
    bench.advance(1.0);
    assert_eq!(bench.take_log(), ["true false"]);
    let now = vec!["windows.focus".into()];
    bench.runtime.set_features(now);
    bench.advance(1.0);
    assert_eq!(bench.take_log(), ["false true"]);
}

#[test]
fn a_wait_is_given_up_when_something_else_came_first() {
    let mut bench = flow("", "p:wait_any({ open, fist, 60 })\np:sleep(100)");
    let waiting = bench.listen("pose(right, open)");
    bench.does(FIST, Phase::Began);
    let dropped = |bench: &Bench, id| {
        bench
            .commands
            .iter()
            .any(|c| matches!(c, Command::Drop(dropped) if *dropped == id))
    };
    assert!(dropped(&bench, waiting), "the other trigger is let go");
    // The minute that was the third choice must not wake the sleep that follows.
    bench.advance(61.0);
    assert!(ended(&bench).is_empty());
    bench.advance(40.0);
    assert_eq!(ended(&bench), [Outcome::Completed]);
}

#[test]
fn waiting_for_the_end_of_a_gesture_also_ends_when_the_hand_is_lost() {
    let mut bench = flow("", "print((p:wait(open, { phase = \"ended\" })).phase)");
    bench.does("pose(right, open)", Phase::Began);
    assert!(bench.log().is_empty());
    bench.does("pose(right, open)", Phase::Cancelled);
    assert_eq!(bench.take_log(), ["cancelled"]);
}

#[test]
fn cleanups_run_last_first_and_then_everything_goes() {
    let body = r##"
local dot = h.canvas.shape({ kind = "ellipse", at = h.hand.right.palm.center, size = 20 })
p:on_cleanup(function() print("first", dot:exists()) end)
p:on_cleanup(function() print("second") end)
h.on(open, function() print("inside") end)
h.every(1, function() print("tick") end)
p:push_mode("sleep")
p:sleep(10)
print("never")
"##;
    let mut bench = flow("timeout = 3.5", body);
    assert_eq!(bench.living().len(), 1);
    bench.does("pose(right, open)", Phase::Began);
    bench.advance(3.6);
    assert_eq!(
        bench.take_log(),
        ["inside", "tick", "tick", "tick", "second", "first true"]
    );
    assert_eq!(ended(&bench), [Outcome::TimedOut]);
    assert!(bench.living().is_empty());
    // Its handlers and timers are gone too.
    bench.does("pose(right, open)", Phase::Began);
    bench.advance(5.0);
    assert!(bench.log().is_empty());
    bench.no_errors();
}

#[test]
fn a_flow_can_end_itself_and_others() {
    let mut bench = Bench::new(
        r#"
local h = handos
local long = h.flow("long", function(p, name)
  p:on_cleanup(function() print(name, "cleaned", p:alive()) end)
  p:sleep(100)
end)
h.flow("start", { trigger = h.gesture.present({ hand = "right" }) }, function(p)
  local other = long:start("other")
  p:sleep(1)
  print(other:alive())
  other:cancel()
  print(other:alive())
  other:cancel()
  p:cancel()
  print("never")
end)
"#,
    );
    bench.does("present(right)", Phase::Began);
    bench.advance(2.0);
    assert_eq!(bench.take_log(), ["true", "false", "other cleaned false"]);
    assert_eq!(ended(&bench), [Outcome::Cancelled, Outcome::Cancelled]);
    bench.no_errors();
}

#[test]
fn children_can_be_joined_and_take_the_process_with_them_when_they_fail() {
    let mut bench = flow(
        "",
        r#"
local a = p:spawn(function() p:sleep(2) return "two" end)
local b = p:spawn(function() return "at once" end)
print(b:join(), a:join(), a:join())
print(p:wait_any({ a, open }))
p:spawn(function() p:sleep(1) error("it broke") end)
p:sleep(100)
"#,
    );
    bench.advance(2.1);
    assert_eq!(bench.take_log(), ["at once two two", "1 two"]);
    bench.advance(1.1);
    assert_eq!(ended(&bench), [Outcome::Failed]);
    assert_eq!(bench.errors(), ["init.luau:10: it broke"]);
}

#[test]
fn concurrency_decides_what_a_second_start_does() {
    let body = "print(\"start\")\np:sleep(1)\nprint(\"end\")";
    let twice = |options: &str| {
        let mut bench = flow(options, body);
        bench.advance(0.5);
        bench.does(FIST, Phase::Began);
        bench.advance(2.0);
        bench.no_errors();
        bench.take_log()
    };
    assert_eq!(twice(""), ["start", "end"]);
    assert_eq!(
        twice("concurrency = \"restart\""),
        ["start", "start", "end"]
    );
    assert_eq!(
        twice("concurrency = \"parallel\""),
        ["start", "start", "end", "end"]
    );
}

#[test]
fn going_to_sleep_ends_flows_unless_they_want_to_stay() {
    for (options, left) in [("", 0), ("on_sleep = \"keep\"", 1)] {
        let mut bench = flow(options, "p:sleep(100)");
        bench.mode("sleep", "default");
        let processes = bench.runtime.inspect().unwrap().processes.len();
        assert_eq!(processes, left, "{options}");
    }
}

#[test]
fn things_made_by_a_handler_belong_to_the_script_and_not_to_a_flow() {
    let mut bench = flow(
        "",
        r##"
local kept = h.canvas.text({ text = "kept", at = h.point(1, 2) })
h.canvas.text({ text = "gone", at = h.point(1, 2) })
h.interact.grab(kept, {
  on_hover = function(_, over) print("hover", over) end,
  on_grab = function() print("grab") end,
  on_detach = function() print("detach") end,
  on_drop = function() print("drop") end,
  on_cancel = function() print("cancel") end,
})
p:detach(kept)
"##,
    );
    assert_eq!(bench.living().len(), 1);
    // What made it grabbable went with it.
    for (phase, said) in [
        (GrabPhase::Hover(true), "hover true"),
        (GrabPhase::Grabbed, "grab"),
        (GrabPhase::Detached, "detach"),
        (GrabPhase::Dropped, "drop"),
        (GrabPhase::Cancelled, "cancel"),
    ] {
        bench.grab(0, phase);
        assert_eq!(bench.take_log(), [said]);
    }
    bench.no_errors();
}

#[test]
fn nothing_of_a_flow_runs_once_it_is_cancelled() {
    let mut bench = flow(
        "",
        r#"
p:on_cleanup(function() print("cleanup", p:alive()) end)
h.on(open, function() print("a handler") end)
h.every(0.1, function() print("a timer") end)
local ready = p:spawn(function() return true end)
p:spawn(function() print("cancel") p:cancel() end)
ready:join()
print("went on")
"#,
    );
    bench.does("pose(right, open)", Phase::Began);
    bench.advance(1.0);
    assert_eq!(bench.take_log(), ["cancel", "cleanup false"]);
    assert_eq!(ended(&bench), [Outcome::Cancelled]);
    bench.no_errors();
}

#[test]
fn a_handler_that_fails_lets_go_of_what_it_pressed() {
    let mut bench = Bench::new(
        r#"
local h, g = handos, handos.gesture
h.on(g.pose({ hand = h.hand.right, is = "fist" }), function()
  h.desktop.key_down("shift")
  error("oops")
end)
h.every(1, function()
  h.desktop.pointer.down()
  error("oops")
end)
"#,
    );
    let fist = bench.listen(FIST);
    bench.does(FIST, Phase::Began);
    bench.advance(1.0);
    let inputs: Vec<(&str, Owner, Option<Id>)> = bench
        .commands
        .iter()
        .filter_map(|command| match *command {
            Command::Desktop { owner, handler, .. } => Some(("press", owner, handler)),
            Command::LetGo { owner, handler } => Some(("let go", owner, handler)),
            _ => None,
        })
        .collect();
    let scripts = Owner::Generation(1);
    let timer = inputs[2].2;
    assert!(timer.is_some_and(|timer| timer != fist));
    assert_eq!(
        inputs,
        [
            ("press", scripts, Some(fist)),
            ("let go", scripts, Some(fist)),
            ("press", scripts, timer),
            ("let go", scripts, timer),
        ]
    );
}

#[test]
fn a_cleanup_cannot_leave_the_microphone_on() {
    let mut bench = flow(
        "",
        "p:on_cleanup(function() h.audio.record() end)\np:sleep(100)",
    );
    bench.mode("sleep", "default");
    assert_eq!(ended(&bench), [Outcome::Cancelled]);
    let (recorded, cancelled) = bench
        .services
        .with(|s| (s.recordings[0].0, s.cancelled.clone()));
    assert_eq!(cancelled, [recorded]);
}

#[test]
fn sounds_belong_to_whoever_plays_them() {
    let play = "h.audio.play({ note = 60 })\n";
    let owners = |bench: &Bench| {
        bench.services.with(|s| {
            let played: Vec<Owner> = s.played.iter().map(|(_, owner)| *owner).collect();
            (played, s.silenced.clone())
        })
    };
    // A flow that comes to its end lets its sounds end, too.
    let done = flow("", play);
    let (played, silenced) = owners(&done);
    assert!(matches!(played[..], [Owner::Process { .. }]));
    assert_eq!(silenced, []);
    // One that is stopped takes them along.
    for (after, outcome) in [
        ("p:sleep(100)", Outcome::Cancelled),
        ("error('oops')", Outcome::Failed),
    ] {
        let mut bench = flow("", &format!("{play}{after}"));
        bench.mode("sleep", "default");
        assert_eq!(ended(&bench), [outcome]);
        let (played, silenced) = owners(&bench);
        assert_eq!(played, silenced, "{after}");
    }
    // So do scripts that are replaced.
    let mut bench = Bench::new(&format!(
        "local h = handos\nh.on_ready(function() {play} end)"
    ));
    bench.apply(handos_script::Bundle::from_source("")).unwrap();
    let scripts = Owner::Generation(1);
    assert_eq!(owners(&bench), (vec![scripts], vec![scripts]));
}

#[test]
fn an_error_in_a_flow_names_its_line_even_after_it_has_waited() {
    let mut bench = flow("", "p:sleep(1)\nlocal word = nil\nprint(word.x)");
    bench.advance(1.1);
    assert_eq!(
        bench.errors(),
        ["init.luau:7: attempt to index nil with 'x'"]
    );
    assert_eq!(bench.toasts(), bench.errors());
    assert_eq!(ended(&bench), [Outcome::Failed]);
}

#[test]
fn errors_can_be_caught_and_looked_at_across_a_wait() {
    let mut bench = flow(
        "",
        r#"
local ok, e = pcall(function()
  p:sleep(0.1)
  return h.provider("llm"):call("complete", { prompt = "x" })
end)
print(ok, e.code, e.message, tostring(e))
local ok, e = pcall(h.canvas.text, { txt = "x" })
print(ok, e.code, e.message)
"#,
    );
    bench.advance(0.2);
    let id = bench.services.last_job().0;
    let error = handos_model::ApiError::new(handos_model::Code::ProviderError, "no key");
    bench.services.finish(id, Err(error));
    bench.settle();
    assert_eq!(
        bench.take_log(),
        [
            "false provider_error no key init.luau:8: provider_error: no key",
            "false invalid_argument h.canvas.text has no option `txt`; did you mean `text`?",
        ]
    );
    bench.no_errors();
}

#[test]
fn an_answer_that_never_comes_is_given_up() {
    let mut bench = flow(
        "",
        "print(pcall(h.http.request, { url = \"http://a.b\", timeout = 3 }))",
    );
    bench.advance(7.9);
    assert!(bench.log().is_empty());
    bench.advance(0.2);
    let log = bench.take_log();
    assert!(log[0].starts_with("false init.luau:5: timeout"), "{log:?}");
    assert_eq!(bench.services.with(|s| s.cancelled.len()), 1);
}

#[test]
fn an_answer_can_come_before_the_script_waits_for_it() {
    let mut bench = flow(
        "",
        "print(h.json.encode(h.http.request({ url = \"http://a.b\" })))",
    );
    let answer = Reply::Json(json!({ "status": 200, "body": "ok" }));
    let id = bench.services.last_job().0;
    bench.services.finish(id, Ok(answer));
    bench.settle();
    assert_eq!(bench.take_log(), [r#"{"body":"ok","status":200}"#]);
}

#[test]
fn waiting_in_the_wrong_place_explains_itself() {
    let mut bench = flow(
        "",
        r#"
local function try(f) local ok, e = pcall(f) print(e.code, (e.message:match("^[^,:]+"))) end
p:on_cleanup(function() try(function() p:sleep(1) end) end)
try(function() p:wait({}) end)
try(function() p:wait_any({}) end)
try(function() p:wait(open, { timeot = 1 }) end)
local thread = coroutine.create(function() try(function() h.desktop.type("x") end) end)
coroutine.resume(thread)
process = p
-- A handler of the flow may wait like the flow itself.
h.after(0.1, function() p:sleep(0.05) print("waited") end)
p:sleep(0.2)
"#,
    );
    bench.runtime.eval("process:sleep(1)", 1, bench.now);
    bench.settle();
    let refused = bench.notices.iter().any(|notice| {
        matches!(notice, Notice::Evaluated { result: Err(error), .. }
            if error.ends_with("p:sleep only works inside its own flow function"))
    });
    assert!(refused, "{:?}", bench.notices);
    bench.advance(1.0);
    assert_eq!(
        bench.take_log(),
        [
            "invalid_argument p",
            "invalid_argument there is nothing to wait for",
            "invalid_argument p",
            "unsupported h.desktop.type has to wait",
            "waited",
            "invalid_argument p",
        ]
    );
    bench.no_errors();
}

#[test]
fn yielding_by_hand_is_an_error_and_coroutines_of_ones_own_work() {
    let mut bench = flow(
        "",
        r#"
local numbers = coroutine.wrap(function() for i = 1, 3 do coroutine.yield(i) end end)
print(numbers(), numbers(), numbers())
coroutine.yield()
print("never")
"#,
    );
    assert_eq!(bench.take_log(), ["1 2 3"]);
    assert!(
        bench.errors()[0].contains("p:sleep"),
        "{:?}",
        bench.errors()
    );
    bench.advance(1.0);
}

#[test]
fn a_handler_that_keeps_failing_is_switched_off_and_lets_go() {
    let mut bench = Bench::new(
        r#"
local h = handos
h.on(h.gesture.pinch({ hand = h.hand.right }), {
  began     = function() h.desktop.pointer.down() end,
  changed   = function() error("oops") end,
  cancelled = function() h.desktop.pointer.up() end,
})
h.on(h.gesture.present({ hand = h.hand.left }), function() error("rarely") end)
"#,
    );
    let pinch = "pinch(right, index)";
    let id = bench.listen(pinch);
    bench.does(pinch, Phase::Began);
    for _ in 0..3 {
        bench.advance(1.0);
        bench.does(pinch, Phase::Changed);
    }
    assert_eq!(bench.errors().len(), 3);
    assert_eq!(
        bench.actions(),
        [
            "Button { button: Left, pressed: true }",
            "Button { button: Left, pressed: false }"
        ]
    );
    assert!(
        bench
            .commands
            .iter()
            .any(|c| matches!(c, Command::Drop(dropped) if *dropped == id))
    );
    assert!(bench.toasts().last().unwrap().contains("switched off"));

    // Three errors far apart are not a reason.
    for _ in 0..4 {
        bench.does("present(left)", Phase::Began);
        bench.advance(6.0);
    }
    let left = bench.runtime.inspect().unwrap().bindings;
    assert_eq!(left.len(), 1);
    assert_eq!((left[0].place.as_str(), left[0].events), ("init.luau:8", 4));
}

#[test]
fn updates_that_come_too_fast_are_thinned_out_and_never_pile_up() {
    let mut bench = Bench::new(
        r#"
local h = handos
h.on(h.gesture.pinch({ hand = h.hand.right }), {
  changed = function(e) print(e.point.x) h.desktop.clipboard.set("x") end,
  ended   = function() print("ended") end,
})
"#,
    );
    let pinch = "pinch(right, index)";
    bench.does(pinch, Phase::Began);
    let id = bench.listen(pinch);
    for x in [1.0, 2.0, 3.0] {
        let mut event = bench.trigger(id, Phase::Changed, Some(Role::Right));
        event.point[0] = x;
        bench.runtime.handle(HostEvent::Trigger(event));
    }
    bench.settle();
    assert_eq!(bench.take_log(), ["3"]);
    // The handler still waits for the clipboard.
    bench.does(pinch, Phase::Changed);
    assert!(bench.log().is_empty());
    let asked = bench.asked().0;
    bench.reply(asked, Ok(Reply::Done));
    bench.does(pinch, Phase::Changed);
    assert_eq!(bench.take_log(), ["500"]);
    // An end overtakes an update that nobody has seen yet.
    let update = bench.trigger(id, Phase::Changed, Some(Role::Right));
    let end = bench.trigger(id, Phase::Ended, Some(Role::Right));
    bench.runtime.handle(HostEvent::Trigger(update));
    bench.runtime.handle(HostEvent::Trigger(end));
    bench.settle();
    assert_eq!(bench.take_log(), ["ended"]);
    bench.no_errors();
}

#[test]
fn watches_report_changes_at_the_rate_they_were_asked_for() {
    let mut bench = Bench::new(
        r#"
local h = handos
local R = h.hand.right
h.on_ready(function()
  R.palm.center:watch(10, function(p) print(p and p.x) end)
  R.visible:watch(60, function(on) print(on) end)
end)
"#,
    );
    let wants = |bench: &Bench| {
        bench
            .commands
            .iter()
            .rev()
            .find_map(|c| match c {
                Command::WantFrames(on) => Some(*on),
                _ => None,
            })
            .unwrap_or(false)
    };
    assert!(wants(&bench));
    assert_eq!(bench.take_log(), ["1200", "true"]);
    // The palm moves a little on every frame of a second.
    for i in 0..30 {
        let hand = bench.snapshot.hands[1].as_mut().unwrap();
        hand.palm[0] = 1200.0 + i as f32;
        bench.frame();
    }
    let told = bench.take_log().len();
    assert!((8..=11).contains(&told), "{told}");
    bench.snapshot.hands[1] = None;
    for _ in 0..4 {
        bench.frame();
    }
    let mut log = bench.take_log();
    // Where the palm was last seen may still have been due.
    log.retain(|line| line.parse::<f32>().is_err());
    log.sort();
    assert_eq!(log, ["false", "nil"]);
    bench.no_errors();
}

#[test]
fn a_spring_is_watched_to_its_end_without_any_hand() {
    let mut bench = Bench::new(
        r#"
local h = handos
h.on_ready(function()
  h.signal.timer(1):watch(10, function(t) print(string.format("%.1f", t)) end)
end)
"#,
    );
    bench.advance(2.0);
    let log = bench.take_log();
    assert_eq!(log.first().map(String::as_str), Some("0.0"));
    assert_eq!(log.last().map(String::as_str), Some("1.0"));
    assert!((10..=13).contains(&log.len()), "{log:?}");
    // And then it costs nothing any more.
    assert_eq!(bench.runtime.next_deadline(), None);
}

#[test]
fn a_custom_gesture_is_scored_on_every_frame_and_stopped_when_it_is_slow() {
    let mut bench = Bench::new(
        r#"
local h = handos
local score = 0.25
h.on(h.gesture.custom("wave", function() return score end, { enter = 0.7 }), function() end)
h.gesture.custom("lazy", function()
  local x = 0
  for i = 1, 50000 do x += math.sin(i) end
  return x
end)
h.gesture.custom("broken", function() error("no score") end)
"#,
    );
    assert!(
        bench
            .commands
            .iter()
            .any(|c| matches!(c, Command::WantFrames(true)))
    );
    bench.frame();
    let scores = |bench: &Bench| -> Vec<_> {
        let report = bench.runtime.inspect().unwrap();
        report
            .recognisers
            .into_iter()
            .map(|r| (r.name, r.score, r.disabled))
            .collect()
    };
    assert_eq!(scores(&bench)[0], ("wave".into(), 0.25, false));
    assert_eq!(scores(&bench)[2], ("broken".into(), 0.0, true));
    for _ in 1..29 {
        bench.frame();
    }
    assert!(!scores(&bench)[1].2, "29 slow frames may be an accident");
    // The clock of a virtual computer now and then stands still, and the count starts again.
    for _ in 0..1000 {
        if scores(&bench)[1].2 {
            break;
        }
        bench.frame();
    }
    assert_eq!(scores(&bench)[1], ("lazy".into(), 0.0, true));
    let errors = bench.errors();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("`broken` is switched off: init.luau:10: no score"));
    assert!(errors[1].contains("`lazy` is switched off: it takes more than"));
}

#[test]
fn items_can_be_dropped_on_targets_that_accept_them() {
    let mut bench = Bench::new(
        r##"
local h = handos
h.on_ready(function()
  local bin = h.canvas.shape({ kind = "rect", at = h.point(100, 100), size = { 80, 80 } })
  local note = h.canvas.text({ text = "note", at = h.point(5, 5), data = { n = 7 } })
  h.interact.grab(note, {
    on_hover = function(item, on) print("hover", item == note, on) end,
    on_drop  = function(item, at, target) print("dropped", at.x, target == bin) end,
  })
  h.interact.target(bin, {
    accepts  = function(item) return item.data.n == 7 end,
    on_enter = function(item) print("over the bin") end,
    on_drop  = function(item, at) print("in the bin", at.y) end,
  })
end)
"##,
    );
    let note = bench.grabs()[0].item;
    bench.grab(0, GrabPhase::Hover(true));
    bench.target_event(0, note, TargetPhase::Ask);
    assert!(matches!(
        bench.commands.last(),
        Some(Command::Accept { ok: true, .. })
    ));
    bench.target_event(0, note, TargetPhase::Enter);
    bench.target_event(0, note, TargetPhase::Drop);
    let event = handos_model::event::GrabEvent {
        id: bench.grabs()[0].id,
        item: note,
        hand: Role::Right,
        phase: GrabPhase::Dropped,
        at: [12.0, 34.0],
        target: Some(bench.targets()[0].id),
    };
    bench.event(HostEvent::Grab(event));
    assert_eq!(
        bench.take_log(),
        [
            "hover true true",
            "over the bin",
            "in the bin 200",
            "dropped 12 true"
        ]
    );
    bench.no_errors();
}
