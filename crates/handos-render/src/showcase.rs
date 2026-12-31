//! A reproducible overlay for visual inspection and software/Vulkan comparisons.

use crate::{Canvas, DisplayList, Panel, Prim, TextEngine, TextRun};
use handos_model::{
    P2, Rgba,
    item::{ImageData, TextAlign},
};
use std::sync::Arc;

pub const SIZE: [u32; 2] = [960, 540];
const WHITE: Rgba = [0.94, 0.96, 1.0, 1.0];
const MUTED: Rgba = [0.60, 0.67, 0.81, 1.0];
const MINT: Rgba = [0.21, 0.96, 0.81, 1.0];
const PINK: Rgba = [1.0, 0.34, 0.60, 1.0];
const NAVY: Rgba = [0.06, 0.09, 0.17, 0.95];

fn label(text: &str, center: P2, size: f32, rgba: Rgba) -> Prim {
    Prim::Text {
        run: Arc::new(TextRun {
            text: text.into(),
            font: None,
            size,
            max_width: None,
            align: TextAlign::Center,
        }),
        center,
        scale: 1.0,
        rotation: 0.0,
        rgba,
    }
}

fn panel(center: P2, size: P2) -> Panel {
    Panel {
        center,
        size,
        rotation: 0.0,
        radius: 20.0,
        fill: NAVY,
        border: [0.40, 0.55, 0.78, 0.32],
        border_width: 1.0,
        glow: 0.0,
    }
}

/// A little sunset over waves as a high-resolution source for the album thumbnail.
fn sunset() -> Arc<ImageData> {
    let mut pixels = Vec::new();
    for row in 0..256 {
        for col in 0..320 {
            let x = (col as f32 - 160.0) / 128.0;
            let y = (row as f32 - 128.0) / 128.0;
            let mut color = [140.0 + 95.0 * y, 58.0 + 50.0 * y, 193.0 - 60.0 * y];
            if x * x + (y + 0.12).powi(2) < 0.30 {
                color = [255.0, 195.0 - 100.0 * y, 127.0 - 98.0 * y];
            }
            for n in 0..5 {
                let t = n as f32;
                if y > 0.08 + t * 0.16 + 0.13 * (4.5 * x + 1.4 * t).sin() {
                    color = [92.0 - t * 20.0, 31.0 + t * 4.0, 153.0 - t * 18.0];
                }
            }
            pixels.extend(color.map(|c| c as u8));
            pixels.push(255);
        }
    }
    Arc::new(ImageData::new(320, 256, pixels).unwrap())
}

pub fn scene() -> DisplayList {
    let mut list = vec![
        Prim::Rect(panel([480.0, 270.0], [918.0, 498.0])),
        Prim::Image {
            image: sunset(),
            center: [77.0, 74.0],
            size: [54.0; 2],
            rotation: -0.08,
            radius: 12.0,
            opacity: 1.0,
            crop: [0.1, 0.0, 0.9, 1.0],
        },
        label("Air strings", [190.0, 72.0], 28.0, WHITE),
        Prim::Line {
            a: [280.0, 60.0],
            b: [280.0, 86.0],
            width: 1.0,
            rgba: [0.4, 0.5, 0.7, 0.5],
        },
        label("ساز هوایی", [350.0, 72.0], 22.0, MUTED),
        Prim::Dot {
            at: [850.0, 74.0],
            radius: 4.0,
            rgba: MINT,
        },
        label("LIVE", [884.0, 74.0], 14.0, MINT),
        Prim::Rect(Panel {
            fill: [0.025, 0.042, 0.10, 0.92],
            radius: 14.0,
            ..panel([480.0, 277.0], [864.0, 312.0])
        }),
    ];
    for x in 0..27 {
        for y in 0..11 {
            list.push(Prim::Dot {
                at: [155.0 + x as f32 * 25.0, 152.0 + y as f32 * 25.0],
                radius: 0.85,
                rgba: [0.52, 0.65, 0.91, 0.26],
            });
        }
    }
    let voices = [
        ("E♭5", MINT, [12.0, -13.0, 6.0], 0.82),
        ("B4", [0.34, 0.65, 1.0, 1.0], [-8.0, 3.0, 0.0], 0.36),
        ("G4", [0.72, 0.46, 1.0, 1.0], [0.0, 4.0, 2.0], 0.54),
        ("D4", PINK, [-20.0, 13.0, 6.0], 0.73),
    ];
    for (n, (note, rgba, bend, sweep)) in voices.into_iter().enumerate() {
        let y = 169.0 + 72.0 * n as f32;
        let a = [148.0, y];
        let b = [812.0, y];
        list.push(label(note, [94.0, y], 19.0, rgba));
        list.push(Prim::Glow {
            a,
            b,
            width: 2.6,
            glow: 20.0,
            bend,
            rgba,
        });
        for at in [a, b] {
            list.push(Prim::Dot {
                at,
                radius: 5.0,
                rgba,
            });
            list.push(Prim::Dot {
                at,
                radius: 2.2,
                rgba: WHITE,
            });
        }
        let ring = Panel {
            fill: [0.0; 4],
            border: [0.22, 0.27, 0.38, 1.0],
            border_width: 3.0,
            ..panel([866.0, y], [32.0; 2])
        };
        list.push(Prim::Ellipse {
            panel: ring,
            sweep: 1.0,
        });
        list.push(Prim::Ellipse {
            panel: Panel {
                border: rgba,
                glow: 4.0,
                ..ring
            },
            sweep,
        });
    }
    for (x, y, color) in [(619.0, 194.0, MINT), (350.0, 380.0, PINK)] {
        for n in 0..26 {
            let a = n as f32 * 2.4;
            let r = 7.0 + (n % 8) as f32 * 3.1;
            list.push(
                Prim::Dot {
                    at: [x + 1.65 * r * a.cos(), y + r * a.sin()],
                    radius: 0.8 + (n % 3) as f32 * 0.45,
                    rgba: color,
                }
                .faded(1.0 - r / 36.0),
            );
        }
    }
    list.extend([
        label("TENSION", [92.0, 475.0], 13.0, MUTED),
        Prim::Line {
            a: [168.0, 475.0],
            b: [812.0, 475.0],
            width: 2.0,
            rgba: [0.22, 0.27, 0.38, 1.0],
        },
        Prim::Band {
            a: [168.0, 475.0],
            b: [606.0, 475.0],
            ra: 5.0,
            rb: 10.0,
            waist: 0.78,
            rgba: MINT,
        },
        Prim::Dot {
            at: [606.0, 475.0],
            radius: 5.0,
            rgba: NAVY,
        },
        label("68%", [868.0, 475.0], 16.0, WHITE),
    ]);
    DisplayList(list)
}

#[test]
#[ignore = "set HANDOS_SHOWCASE to the destination PNG"]
fn save_showcase() {
    let path = std::env::var("HANDOS_SHOWCASE").unwrap();
    let mut canvas = Canvas::new(SIZE[0], SIZE[1]);
    canvas.draw(&scene(), 1.0, &mut TextEngine::new());
    let mut picture = [5, 9, 20, 255].repeat((SIZE[0] * SIZE[1]) as usize);
    canvas.over(&mut picture);
    image::save_buffer(path, &picture, SIZE[0], SIZE[1], image::ColorType::Rgba8).unwrap();
}
