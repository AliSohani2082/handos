//! The worked examples of the scripting API design. If one of them becomes awkward, the API is
//! wrong.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod bench;

use bench::Bench;
use handos_model::{
    Command, Role,
    event::{GrabPhase, Phase},
    service::Job,
    trigger::{Resource, Scope},
};
use serde_json::json;

const CLICK_AND_DRAG: &str = r#"
local h = handos
local hand  = h.hand.right
local pinch = h.gesture.pinch({ hand = hand, finger = "index" })

-- the host moves the pointer; no Luau runs per frame
h.desktop.pointer.follow(hand.index.mcp)

-- quick pinch: click where the pointer is
h.on(pinch:tap(), function()
  h.desktop.click("left")
end)

-- held pinch: drag; a lost hand must release the button too
h.on(pinch:hold(0.3), {
  began     = function() h.desktop.pointer.down("left") end,
  ended     = function() h.desktop.pointer.up("left") end,
  cancelled = function() h.desktop.pointer.up("left") end,
})
"#;

#[test]
fn pinch_to_click_and_drag() {
    let mut bench = Bench::new(CLICK_AND_DRAG);
    let follows = bench
        .commands
        .iter()
        .any(|c| matches!(c, Command::Follow { mode, .. } if mode == "default"));
    assert!(follows);

    bench.does("pinch(right, index):tap()", Phase::Fired);
    assert_eq!(
        bench.actions(),
        ["Click { button: Left, at: None, count: 1 }"]
    );

    let hold = "pinch(right, index):hold(0.3)";
    bench.does(hold, Phase::Began);
    bench.does(hold, Phase::Changed);
    bench.does(hold, Phase::Cancelled);
    bench.does(hold, Phase::Began);
    bench.does(hold, Phase::Ended);
    assert_eq!(
        bench.actions()[1..],
        [
            "Button { button: Left, pressed: true }",
            "Button { button: Left, pressed: false }",
            "Button { button: Left, pressed: true }",
            "Button { button: Left, pressed: false }",
        ]
    );
    bench.no_errors();
}

const FIVE_WORDS: &str = r#"
local h = handos
local g = h.gesture
local L, R = h.hand.left, h.hand.right

local palm_touch = g.all({
  g.near({ a = L.index.tip, b = R.palm.center, within = 0.35 }),
  g.pose({ hand = R, is = "open" }),
  g.facing({ hand = R, side = "palm" }),
  g.facing({ hand = L, side = "back" }),
}):hold(0.25)

h.flow("five_words", { trigger = palm_touch }, function(p)
  p:claim("hand:right")            -- nothing else may use the right hand

  -- 1. record until the right hand closes or 15 s pass
  p:state("recording")
  local rec  = h.audio.record({ max = 15 })
  local wave = h.std.waveform({ at = R.palm.center, level = rec.level })
  p:wait_any({ g.pose({ hand = R, is = "fist" }), rec.done })
  local audio = rec:stop()
  wave:remove()

  -- 2. transcribe, then ask for exactly five words
  p:state("thinking")
  local spinner = h.std.spinner({ at = R.palm.center })
  local heard = h.provider("stt"):call("transcribe", { audio = audio })
  local reply = h.provider("llm"):call("complete", {
    system = "Reply with exactly five words as a JSON array of strings.",
    prompt = heard.text,
    format = "json",
  })
  spinner:remove()
  local words = assert(reply.json, "reply was not JSON"); assert(#words == 5, "expected five words")

  -- 3. one word above each fingertip, pluckable by the left hand
  p:state("placing")
  for i, finger in ipairs(R.fingers) do
    local label = h.canvas.text({
      text = words[i], at = finger.tip, offset = { 0, -28 }, tags = { "word" },
    })
    h.interact.grab(label, {
      by        = g.pinch({ hand = L, finger = "index" }),
      detach    = { distance = 1.0, speed = 8 },
      tether    = "slime",
      on_detach = function(item) p:detach(item) end,   -- a plucked word outlives the flow
    })
  end

  -- 4. a shake of the right hand ends the flow; so does a minute of waiting
  p:wait(g.motion({ hand = R, kind = "shake" }), { timeout = 60 })
end)
-- when the function returns, every word the process still owns is removed
"#;

const PALM_TOUCH: &str = "all{near(left.index.tip, right.palm), pose(right, open), \
                          facing(right, palm), facing(left, back)}:hold(0.25)";

/// Runs the flow until the five words hang above the fingertips.
fn five_words() -> Bench {
    let mut bench = Bench::new(FIVE_WORDS);
    bench.does(PALM_TOUCH, Phase::Began);
    bench.no_errors();
    let claimed = bench.commands.iter().any(|c| {
        matches!(c, Command::Claim { resources, .. } if *resources == [Resource::Hand(Role::Right)])
    });
    assert!(claimed, "the right hand is claimed");
    assert!(
        bench
            .commands
            .iter()
            .any(|c| matches!(c, Command::Recording(true)))
    );
    assert!(!bench.living().is_empty(), "the waveform is drawn");

    let waits = bench.listens().last().map(|l| l.scope.clone());
    assert_eq!(waits, Some(Scope::Wait));
    bench.does("pose(right, fist)", Phase::Began);
    assert_eq!(bench.services.with(|s| s.stopped.len()), 1);
    assert!(
        bench
            .commands
            .iter()
            .any(|c| matches!(c, Command::Recording(false)))
    );

    let Job::Provider(call) = bench.services.last_job().1 else {
        panic!("no provider call")
    };
    assert_eq!(
        (call.provider.as_str(), call.method.as_str()),
        ("stt", "transcribe")
    );
    assert_eq!(call.params, json!({ "audio": { "$blob": 0 } }));
    assert_eq!(call.blobs.len(), 1);
    bench
        .services
        .answer(json!({ "text": "a walk by the sea" }));
    bench.settle();

    let Job::Provider(call) = bench.services.last_job().1 else {
        panic!("no provider call")
    };
    assert_eq!(call.params["prompt"], "a walk by the sea");
    bench
        .services
        .answer(json!({ "json": ["sea", "salt", "wind", "gulls", "home"] }));
    bench.settle();
    bench.no_errors();
    assert_eq!(bench.living().len(), 5, "the words, and nothing else");
    assert_eq!(bench.grabs().len(), 5);
    bench
}

#[test]
fn five_words_on_five_fingertips() {
    let mut bench = five_words();
    let texts = bench.texts();
    assert_eq!(
        texts[texts.len() - 5..],
        ["sea", "salt", "wind", "gulls", "home"]
    );

    // One is plucked and outlives the flow, the others go with it.
    let plucked = bench.grabs()[2].item;
    bench.grab(2, GrabPhase::Detached);
    bench.does("shake(right)", Phase::Fired);
    bench.no_errors();
    assert_eq!(bench.living(), [plucked]);
}

#[test]
fn five_words_end_after_a_minute() {
    let mut bench = five_words();
    bench.advance(59.0);
    assert_eq!(bench.living().len(), 5);
    bench.advance(2.0);
    assert!(bench.living().is_empty());
    bench.no_errors();
}

#[test]
fn five_words_leave_nothing_behind_when_a_provider_fails() {
    let mut bench = Bench::new(FIVE_WORDS);
    bench.does(PALM_TOUCH, Phase::Began);
    bench.does("pose(right, fist)", Phase::Began);
    let id = bench.services.last_job().0;
    bench.services.finish(
        id,
        Err(handos_model::ApiError::new(
            handos_model::Code::ProviderError,
            "whisper is not installed",
        )),
    );
    bench.settle();
    assert_eq!(
        bench.errors(),
        ["init.luau:27: provider_error: whisper is not installed"]
    );
    assert!(bench.living().is_empty());
    // The flow can be started again.
    bench.does(PALM_TOUCH, Phase::Began);
    assert_eq!(bench.services.with(|s| s.recordings.len()), 2);
}

#[test]
fn five_words_stop_recording_when_scripts_are_replaced() {
    let mut bench = Bench::new(FIVE_WORDS);
    bench.does(PALM_TOUCH, Phase::Began);
    let recording = bench.services.with(|s| s.recordings[0].0);
    bench
        .apply(handos_script::Bundle::from_source("-- nothing"))
        .unwrap();
    assert!(bench.services.with(|s| s.cancelled.contains(&recording)));
    assert!(bench.living().is_empty());
}

#[test]
fn a_learned_pose_says_that_it_is_not_there_yet() {
    let error = Bench::load(
        r#"
local h, g = handos, handos.gesture
local R = h.hand.right
local thwip = g.all({
  g.learned({ hand = R, is = "spiderman" }),
  g.facing({ hand = R, side = "palm" }),
}):hold(0.15):cooldown(0.6)
"#,
    )
    .err()
    .unwrap();
    assert!(
        error
            .message
            .starts_with("init.luau:5: unsupported: learned poses"),
        "{}",
        error.message
    );
}

#[test]
fn a_pose_throws_a_web_for_a_moment() {
    // The same script with a pose that geometry can recognise.
    let mut bench = Bench::new(
        r#"
local h, g = handos, handos.gesture
local R = h.hand.right

local thwip = g.all({
  g.extended({ hand = R, fingers = { "thumb", "index", "pinky" }, others = "curled" }),
  g.facing({ hand = R, side = "palm" }),
}):hold(0.15):cooldown(0.6)

h.on(thwip, function(e)
  local web = h.canvas.image({ image = "Cargo.toml", at = e.point })
  h.after(1.5, function() web:remove() end)
end)
"#,
    );
    bench.does(
        "all{extended(right, thumb+index+pinky), facing(right, palm)}:hold(0.15):cooldown(0.6)",
        Phase::Began,
    );
    bench.no_errors();
    assert_eq!(bench.living().len(), 1);
    bench.advance(1.4);
    assert_eq!(bench.living().len(), 1);
    bench.advance(0.2);
    assert!(bench.living().is_empty());
}
