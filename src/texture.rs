//! What the outline is made of: plain white, paper, vinyl or a rainbow.
//!
//! The noise always starts from the same number, so a sticker comes out the
//! same every time, and the texture stands still from one frame to the next.

use std::f32::consts::{PI, TAU};
use std::sync::LazyLock;

use clap::ValueEnum;
use image::Rgba32FImage;
use serde::{Deserialize, Serialize};

use crate::grid::Grid;
use crate::paint::{Color, WHITE, paint_behind, paint_pattern_behind};
use crate::prepare::{CANVAS_SIZE, DRAWING_SCALE};

const SCALE: f32 = DRAWING_SCALE as f32;
/// How far torn paper can go beyond the width of the outline, in pixels of the
/// drawing. It has to fit in the free space around the sticker.
const TORN_REACH: f32 = 12.0 * SCALE;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Texture {
    #[default]
    Plain,
    Paper,
    /// Paper with an irregular edge
    Torn,
    /// Shiny and rounded, like a thick label
    Vinyl,
    Holographic,
}

// These take a moment to make and never change, so the first sticker that needs
// one makes it for all the others.
//
// Frames are drawn at the same time, and all of them may be waiting here for the
// first one. That is why nothing in this file can use several threads: the one
// that is making the texture could pick another frame meanwhile, and that frame
// would wait forever for its own thread.
static PAPER: LazyLock<Grid<Color>> = LazyLock::new(paper);
static HOLOGRAPHIC: LazyLock<Grid<Color>> = LazyLock::new(holographic);
/// How much the edge of torn paper goes out, in pixels of the drawing.
static TEETH: LazyLock<Grid<f32>> = LazyLock::new(|| {
    noise(11.0, 11.0, 5).combine(&noise(2.5, 2.5, 6), |wave, tooth| {
        (2.6 * wave + 1.1 * tooth) * SCALE
    })
});
/// Where the fibers of torn paper begin to show.
static FIBERS: LazyLock<Grid<f32>> = LazyLock::new(|| noise(3.0, 3.0, 8));

impl Texture {
    /// How far from the line the outline can get, in pixels of the drawing.
    pub fn reach(self, width: f32) -> f32 {
        match self {
            Self::Torn => width + TORN_REACH,
            _ => width,
        }
    }

    /// Paints an outline behind the drawing. `distance` says how far each pixel
    /// is from the line, and `width` is where the outline ends.
    pub fn paint_outline(self, drawing: &mut Rgba32FImage, distance: &Grid<f32>, width: f32) {
        let shape = distance.map(|distance| coverage(width, distance));
        match self {
            Self::Plain => paint_behind(drawing, WHITE, &shape),
            Self::Paper => paint_pattern_behind(drawing, &PAPER, &shape),
            Self::Holographic => paint_pattern_behind(drawing, &HOLOGRAPHIC, &shape),
            Self::Vinyl => paint_pattern_behind(drawing, &vinyl(distance, width), &shape),
            Self::Torn => {
                let edge =
                    TEETH.map(|tooth| (width + tooth).clamp(width * 0.45, width + TORN_REACH));
                let shape = edge.combine(distance, coverage);
                paint_pattern_behind(drawing, &torn_paper(&edge, distance), &shape);
            }
        }
    }
}

/// How much of a pixel is inside a border that ends at `edge`.
fn coverage(edge: f32, distance: f32) -> f32 {
    (edge + 0.5 - distance).clamp(0.0, 1.0)
}

/// Fibers in every direction, with light coming from the bottom right.
fn paper() -> Grid<Color> {
    let grain = noise(1.3, 1.3, 1);
    let across = noise(7.0, 1.2, 2);
    let down = noise(1.2, 7.0, 3);
    let fibers = across.combine(&down, |across, down| 0.45 * (across + down));
    let height = grain.combine(&fibers, |grain, fibers| 0.55 * grain + fibers);

    let slope = height.blur(0.6).slope();
    slope.combine(&noise(10.0, 10.0, 4), |(right, down), stain| {
        let light = (0.965 + 0.12 * (right + down) + 0.012 * stain).clamp(0.76, 1.0);
        [light, light * 0.985, light * 0.95]
    })
}

/// Paper that is a little darker away from the edge, where the white fibers of
/// the inside of the sheet show.
fn torn_paper(edge: &Grid<f32>, distance: &Grid<f32>) -> Grid<Color> {
    let fibers = FIBERS.map(|fiber| (3.2 + 1.2 * fiber) * SCALE);
    let inside = edge
        .combine(distance, |edge, distance| edge - distance)
        .combine(&fibers, |to_edge, fiber| {
            ((to_edge - fiber) / 2.0 + 0.5).clamp(0.0, 1.0)
        });
    PAPER.combine(&inside.blur(0.8), |[r, g, b], inside| {
        let shade = 0.055 * inside;
        [
            r * (1.0 - 0.7 * shade),
            g * (1.0 - shade),
            b * (1.0 - 1.5 * shade),
        ]
    })
}

/// A rounded border with light coming from the top left.
fn vinyl(distance: &Grid<f32>, width: f32) -> Grid<Color> {
    const LIGHT: [f32; 3] = [-0.5, -0.65, 0.57];
    // up to the middle of the border, and then down
    let height = distance.map(|distance| {
        let position = (distance / width).clamp(0.0, 1.0);
        (PI * position).sin()
    });
    height.blur(1.5).slope().map(|(right, down)| {
        let (right, down) = (right * width * 0.32, down * width * 0.32);
        // how directly the surface faces the light
        let facing = (LIGHT[2] - right * LIGHT[0] - down * LIGHT[1])
            / (right * right + down * down + 1.0).sqrt();
        let shine = 0.3 * facing.clamp(0.0, 1.0).powi(24);
        let light = ((0.80 + 0.27 * facing).clamp(0.76, 1.0) + shine).min(1.0);
        [light * 0.985, light * 0.99, light]
    })
}

/// A diagonal rainbow, a bit wavy and with glitter.
fn holographic() -> Grid<Color> {
    let glitter = noise(0.8, 0.8, 9);
    let waves = noise(45.0, 45.0, 7);
    Grid::in_order(CANVAS_SIZE, CANVAS_SIZE, |x, y| {
        let position = (x as f32 * 0.8 + y as f32 * 0.6) / (CANVAS_SIZE as f32 * 0.22);
        let turn = position + 0.35 * waves.get(x, y);
        let spark = if glitter.get(x, y) > 2.1 { 0.35 } else { 0.0 };
        [0.0, 0.33, 0.67].map(|offset| {
            let color = 0.5 + 0.5 * (TAU * (turn + offset)).cos();
            (0.62 + 0.38 * color + spark).min(1.0)
        })
    })
}

/// Random values that change gradually, around 0 and mostly between -2 and 2.
/// The blur, in pixels, sets how large the spots are.
fn noise(across: f32, down: f32, seed: u64) -> Grid<f32> {
    let mut random = Random(seed);
    let dots = Grid::in_order(CANVAS_SIZE, CANVAS_SIZE, |_, _| random.next() - 0.5);
    let spots = dots.blur_unevenly(across, down);

    // the blur makes everything closer to the average; this undoes it
    let count = spots.values().count() as f32;
    let average = spots.values().sum::<f32>() / count;
    let variance = spots.values().map(|v| (v - average).powi(2)).sum::<f32>() / count;
    spots.map(|value| (value - average) / variance.sqrt())
}

/// A small generator of random numbers, called `SplitMix64`.
struct Random(u64);

impl Random {
    /// The next number, from 0 to 1.
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        bits ^= bits >> 31;
        (bits >> 40) as f32 / (1 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_always_the_same_and_well_spread() {
        let spots = noise(3.0, 3.0, 1);
        assert_eq!(spots, noise(3.0, 3.0, 1));
        assert_ne!(spots, noise(3.0, 3.0, 2));

        let count = spots.values().count() as f32;
        let far = spots.values().filter(|value| value.abs() > 1.0).count() as f32;
        assert!((0.25..0.40).contains(&(far / count))); // 32% in a normal curve
    }

    #[test]
    fn fibers_are_long_in_one_direction() {
        let fibers = noise(7.0, 1.2, 2);
        let slope = fibers.slope();
        let steepness = |pick: fn((f32, f32)) -> f32| -> f32 {
            slope.values().map(|slope| pick(slope).abs()).sum()
        };
        assert!(steepness(|(_, down)| down) > 3.0 * steepness(|(across, _)| across));
    }

    /// Distances to a wall on the left side.
    fn from_the_wall() -> Grid<f32> {
        Grid::in_order(CANVAS_SIZE, CANVAS_SIZE, |x, _| x as f32)
    }

    fn painted(texture: Texture) -> Rgba32FImage {
        let mut drawing = Rgba32FImage::new(CANVAS_SIZE, CANVAS_SIZE);
        texture.paint_outline(&mut drawing, &from_the_wall(), 28.0);
        drawing
    }

    #[test]
    fn every_texture_fills_the_outline() {
        for &texture in Texture::value_variants() {
            let drawing = painted(texture);
            for y in (0..CANVAS_SIZE).step_by(50) {
                let [r, g, b, a] = drawing.get_pixel(10, y).0;
                assert_eq!(a, 1.0, "{texture:?}");
                assert!(r.min(g).min(b) > 0.5 && r.max(g).max(b) <= 1.0);

                let end = texture.reach(28.0) as u32 + 2;
                assert_eq!(drawing.get_pixel(end, y)[3], 0.0, "{texture:?}");
            }
        }
    }

    #[test]
    fn only_torn_paper_has_an_irregular_edge() {
        let widths = |texture| -> Vec<u32> {
            let drawing = painted(texture);
            let filled = |y| {
                (0..100)
                    .filter(|&x| drawing.get_pixel(x, y)[3] > 0.5)
                    .count() as u32
            };
            (0..CANVAS_SIZE).map(filled).collect()
        };
        let spread = |widths: Vec<u32>| widths.iter().max().unwrap() - widths.iter().min().unwrap();
        assert_eq!(spread(widths(Texture::Paper)), 0);
        assert!(spread(widths(Texture::Torn)) > 8);
    }
}
