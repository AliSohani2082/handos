//! Needs a camera that nobody uses, `/dev/video0` or `HANDOS_CAMERA`:
//!
//!     cargo test -p handos-tracker --test camera -- --ignored
//!
//! Without one, the kernel can pretend: `sudo modprobe vivid`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{env, path::PathBuf};

use handos_tracker::{
    camera::{self, Camera, now_us},
    picture::Rgb,
    serve::wait,
};

fn open() -> Box<dyn Camera> {
    let path = PathBuf::from(env::var_os("HANDOS_CAMERA").unwrap_or("/dev/video0".into()));
    camera::open(&path, 640, 480, 30.0).unwrap()
}

/// The next picture, and how long ago it was taken.
fn next(camera: &mut dyn Camera, from_us: u64, picture: &mut Rgb) -> (u64, u64) {
    let until_us = now_us() + 5_000_000;
    while now_us() < until_us {
        wait(None, Some(camera), until_us).unwrap();
        if let Some(taken_us) = camera.read(from_us, picture).unwrap() {
            return (taken_us, now_us() - taken_us);
        }
    }
    panic!("no picture within five seconds");
}

#[test]
#[ignore = "needs a camera"]
fn pictures_come_from_a_camera_until_it_is_closed() {
    let mut camera = open();
    let info = camera.info();
    println!("{info:?}");
    assert!(info.width > 0 && info.height > 0 && info.fps > 0.0);

    let mut picture = Rgb::default();
    let mut times = Vec::new();
    for _ in 0..60 {
        let (taken_us, age_us) = next(&mut *camera, 0, &mut picture);
        assert!(age_us < 1_000_000, "a picture that is {age_us} µs old");
        assert!(
            times.last().is_none_or(|last| *last < taken_us),
            "pictures go back in time"
        );
        times.push(taken_us);
    }
    assert_eq!(
        [picture.width, picture.height],
        [info.width as usize, info.height as usize]
    );
    assert!(picture.brightness() > 0.0, "the pictures are black");
    let fps = 59e6 / (times[59] - times[0]) as f32;
    println!(
        "{fps:.1} pictures per second, brightness {:.0}",
        picture.brightness()
    );

    // After a break nobody gets an old picture.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let (_, age_us) = next(&mut *camera, 0, &mut picture);
    println!(
        "{age_us} µs old after a break, {} passed over",
        camera.dropped()
    );
    assert!(age_us < 200_000 && camera.dropped() > 0);
    let wanted_us = now_us() + 300_000;
    assert!(next(&mut *camera, wanted_us, &mut picture).0 >= wanted_us);

    // Only one program can use a camera, and then the next one can.
    let second = camera::open(&PathBuf::from("/dev/video0"), 640, 480, 30.0);
    println!(
        "a second one: {:?}",
        second.err().map(|err| format!("{err:#}"))
    );
    drop(camera);
    next(&mut *open(), 0, &mut picture);
}
