//! Learns which colors belong to the character, from where the model was sure.
//!
//! In an animation the same colors appear in many frames, so what the model
//! got right in some of them tells about what it missed in the others.

use image::RgbaImage;

use crate::grid::Grid;

/// Each channel is divided in this many levels: similar colors count as one.
const LEVELS: usize = 32;
const SURELY_INSIDE: u8 = 243; // alpha from which the model had no doubt
const SURELY_OUTSIDE: u8 = 5;
/// One pixel in this many is enough to learn from. A prime number, so that the
/// chosen ones do not line up in columns.
const SAMPLE: usize = 5;

/// The odds of each color being of the character and not of the background.
pub struct Palette {
    odds: Vec<f32>, // from 0 to 1, by the position that `level_of` tells
}

impl Palette {
    /// `None` if there is no character or no background to learn from.
    ///
    /// The frames must still have the colors of the background, hidden in the
    /// transparent part.
    pub fn learn(frames: &[RgbaImage]) -> Option<Self> {
        let mut inside = vec![0_u32; LEVELS.pow(3)];
        let mut outside = inside.clone();
        for frame in frames {
            for pixel in frame.pixels().step_by(SAMPLE) {
                let [r, g, b, alpha] = pixel.0;
                if alpha >= SURELY_INSIDE {
                    inside[level_of([r, g, b])] += 1;
                } else if alpha <= SURELY_OUTSIDE {
                    outside[level_of([r, g, b])] += 1;
                }
            }
        }
        let inside = shares(&inside)?;
        let outside = shares(&outside)?;
        let odds = inside.iter().zip(&outside).map(|(inside, outside)| {
            let total = inside + outside;
            // a color never seen says nothing
            if total > 0.0 { inside / total } else { 0.5 }
        });
        Some(Self {
            odds: odds.collect(),
        })
    }

    /// The odds of each pixel of an image.
    pub fn odds(&self, image: &RgbaImage) -> Grid<f32> {
        Grid::from_fn(image.width(), image.height(), |x, y| {
            let [r, g, b, _] = image.get_pixel(x, y).0;
            self.odds[level_of([r, g, b])]
        })
    }
}

/// The position of a color in the lists: red counts the most, then green.
fn level_of(color: [u8; 3]) -> usize {
    let [r, g, b] = color.map(|value| value as usize * LEVELS / 256);
    (r * LEVELS + g) * LEVELS + b
}

/// The share of each color in the whole, or `None` if nothing was counted.
fn shares(counts: &[u32]) -> Option<Vec<f32>> {
    let total: u32 = counts.iter().sum();
    if total == 0 {
        return None;
    }
    let mut shares: Vec<f32> = counts.iter().map(|&n| n as f32 / total as f32).collect();
    // neighbors in blue, in green and in red
    for step in [1, LEVELS, LEVELS * LEVELS] {
        shares = mix_neighbors(&shares, step);
    }
    Some(shares)
}

/// Spreads each value to the levels right before and after it, `step`
/// positions away, so that slightly different shades help each other.
fn mix_neighbors(values: &[f32], step: usize) -> Vec<f32> {
    let mix = |(position, here): (usize, &f32)| {
        let level = position / step % LEVELS;
        let mut sum = here * 2.0;
        if level > 0 {
            sum += values[position - step];
        }
        if level + 1 < LEVELS {
            sum += values[position + step];
        }
        sum / 4.0
    };
    values.iter().enumerate().map(mix).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A red character on the left, over a blue background.
    fn frame() -> RgbaImage {
        RgbaImage::from_fn(40, 20, |x, _| {
            if x < 15 {
                Rgba([200, 40, 40, 255])
            } else {
                Rgba([40, 40, 200, 0])
            }
        })
    }

    fn odds_of(color: [u8; 3]) -> f32 {
        let palette = Palette::learn(&[frame()]).unwrap();
        let [r, g, b] = color;
        let image = RgbaImage::from_pixel(1, 1, Rgba([r, g, b, 255]));
        palette.odds(&image).get(0, 0)
    }

    #[test]
    fn learns_from_what_the_model_was_sure_of() {
        assert_eq!(odds_of([200, 40, 40]), 1.0);
        assert_eq!(odds_of([40, 40, 200]), 0.0);
        assert_eq!(odds_of([192, 48, 40]), 1.0); // almost the same red
        assert_eq!(odds_of([40, 200, 40]), 0.5); // never seen
    }

    #[test]
    fn needs_both_sides_to_learn() {
        let only_character = RgbaImage::from_pixel(10, 10, Rgba([200, 40, 40, 255]));
        assert!(Palette::learn(&[only_character]).is_none());
    }
}
