//! Real hands: what the tracker's model finds in MediaPipe's test photos (`fist.jpg`, `thumb_up.jpg`,
//! `victory.jpg`, `pointing_up.jpg` and `right_hands.jpg` from
//! <https://storage.googleapis.com/mediapipe-assets/>), kept in `photos.json`.
#![allow(clippy::unwrap_used, reason = "tests fail loudly on bad fixtures")]

use handos_hands::{
    HandState, Landmarks, Quality, Role,
    features::{Finger, PinchModel, Pose, folded, pinch_with, pose, pose_score},
};
use serde_json::Value;

fn hands() -> Vec<(String, HandState)> {
    let photos: Value = serde_json::from_str(include_str!("photos.json")).unwrap();
    let points = |hand: &Value, key: &str| -> Landmarks {
        std::array::from_fn(|i| std::array::from_fn(|k| hand[key][i][k].as_f64().unwrap() as f32))
    };
    let hand = |hand: &Value| {
        let image = points(hand, "image").map(|[x, y, z]| [1.0 - x, y, z]);
        let world = Some(points(hand, "world"));
        HandState {
            role: if hand["role"] == "left" {
                Role::Left
            } else {
                Role::Right
            },
            track_id: 1,
            quality: Quality::Tracked,
            image,
            world,
            raw: (image, world),
            velocity: [[0.0; 2]; 21],
            t_capture_us: 0,
            aspect: hand["aspect"].as_f64().unwrap() as f32,
        }
    };
    let photos = photos.as_object().unwrap().iter();
    photos
        .map(|(name, value)| (name.clone(), hand(value)))
        .collect()
}

#[test]
fn every_pose_reads_as_itself_and_as_no_other() {
    let hands = hands();
    assert_eq!(hands.len(), Pose::NAMED.len());
    for (name, hand) in hands {
        assert_eq!(pose(&hand).name(), name);
        for other in Pose::NAMED.into_iter().filter(|other| other.name() != name) {
            let score = pose_score(&hand, other).unwrap();
            assert!(score < 0.5, "{name} is {score} {}", other.name());
        }
    }
}

/// In a fist, and in most other poses, the thumb lies on a finger with its tip as near to that
/// finger's as in a click.
#[test]
fn a_thumb_on_a_folded_finger_is_no_pinch() {
    for (name, hand) in hands() {
        for finger in [Finger::Index, Finger::Middle, Finger::Ring, Finger::Pinky] {
            let pinch = pinch_with(&hand, finger, &PinchModel::DEFAULT).unwrap();
            let folded = folded(&hand, finger);
            assert!(folded || pinch.strength < 0.7, "{name}: {finger:?}");
            // What this is about: without a look at the finger these are clicks.
            if name == "fist" && finger == Finger::Index
                || name == "point" && finger == Finger::Middle
            {
                assert!(folded && pinch.strength > 0.75, "{name}: {finger:?}");
            }
            assert!(!(folded && name == "open"), "{finger:?}");
        }
    }
}
