//! The thread that scripts run on, with a clock that the test turns.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod bench;

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

use bench::Fake;
use handos_model::Ids;
use handos_script::{Bundle, Ceilings, Limits, Notice, Options, Scripts, World};
use serde_json::json;

#[test]
fn scripts_live_by_the_clock_they_are_given() {
    let time = Arc::new(AtomicU64::new(10_000_000));
    let options = Options {
        services: Arc::new(Fake::default()),
        ids: Ids::default(),
        world: World::default(),
        limits: Limits::default(),
        ceilings: Ceilings::default(),
        features: Vec::new(),
        config: json!({}),
        allow_eval: false,
    };
    let (sender, printed) = mpsc::channel();
    let clock = time.clone();
    let scripts = Scripts::spawn(
        options,
        move || clock.load(Ordering::Relaxed),
        move |_, notices| {
            for notice in notices {
                if let Notice::Log { text, .. } = notice {
                    let _ = sender.send(text);
                }
            }
        },
    )
    .unwrap();
    scripts.run(|runtime, now_us| {
        let source = "local from = handos.time()
            print('ready')
            handos.after(0.02, function() print(handos.time() - from) end)";
        runtime.apply(Bundle::from_source(source), now_us).unwrap();
    });
    let within = |ms| printed.recv_timeout(Duration::from_millis(ms));
    assert_eq!(within(10_000).unwrap(), "ready");
    assert!(within(100).is_err(), "it stands still");
    time.store(10_500_000, Ordering::Relaxed);
    assert_eq!(within(10_000).unwrap(), "0.5");
}
