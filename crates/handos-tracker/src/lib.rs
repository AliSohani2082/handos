//! Finds hands in the pictures of a webcam. The daemon starts this program and gets the hands from it.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use anyhow::Result;
use handos_proto::{Hand, Handedness};

pub mod camera;
pub mod film;
pub mod hands;
pub mod model;
pub mod network;
pub mod picture;
pub mod serve;
pub mod tracks;

use hands::Finder;
use picture::Rgb;
use serve::Eyes;
use tracks::Tracks;

/// MediaPipe's model, and what it saw.
pub struct Tracker {
    finder: Finder,
    tracks: Tracks,
}

impl Tracker {
    /// Downloads the model if it is missing.
    pub fn new() -> Result<Self> {
        let model = model::read()?;
        let palms = model::entry(&model, "hand_detector.tflite")?;
        let points = model::entry(&model, "hand_landmarks_detector.tflite")?;
        Ok(Self {
            finder: Finder::new(palms, points)?,
            tracks: Tracks::default(),
        })
    }
}

impl Eyes for Tracker {
    fn find(&mut self, picture: &Rgb, taken_us: u64) -> Vec<Hand> {
        let hands = self.finder.find(picture, taken_us);
        let numbers = self.tracks.number(&hands, taken_us);
        let told = hands.iter().zip(numbers).map(|(hand, track_id)| Hand {
            track_id,
            handedness: if hand.right >= 0.5 {
                Handedness::Right
            } else {
                Handedness::Left
            },
            handedness_score: hand.right.max(1.0 - hand.right),
            presence: hand.present,
            landmarks: hand.points,
            world: Some(hand.world),
        });
        told.collect()
    }

    fn forget(&mut self) {
        self.finder.forget();
        self.tracks.forget();
    }
}
