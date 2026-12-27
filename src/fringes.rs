//! Cleans colored fringes around the lines of a drawing.
//!
//! JPEG and video store color at a lower resolution than brightness, so color
//! leaks out of the lines and leaves a halo beside them. The brightness is
//! right, and stays untouched: this only removes color that does not exist in
//! any flat area nearby.

use image::{Rgba, RgbaImage};

use crate::distance::near;
use crate::grid::{Grid, Mask};

const REFERENCE_SIZE: f32 = 720.0; // the measures below are for an image of this size
const HALO: f32 = 2.0; // widest halo; anything wider is a color of the drawing
const CONTRAST: f32 = 14.0; // brightness step between neighbors that makes a line
const GRAY: f32 = 127.5; // the value of a color channel when there is no color

/// How far from a line a color must be to be trusted, and how far to look for
/// one. The safest option comes first.
const SEARCHES: [(f32, f32); 3] = [(6.0, 12.0), (4.0, 9.0), (3.0, 6.0)];

/// Brightness and two color channels, from 0 to 255: the way JPEG sees a pixel.
type Channels = [f32; 3];

pub fn clean_fringes(image: &RgbaImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    let scale = (width.max(height) as f32 / REFERENCE_SIZE).max(1.0);
    let channel = |index: usize| {
        Grid::from_fn(width, height, |x, y| {
            separate(image.get_pixel(x, y).0)[index]
        })
    };
    let (brightness, red, blue) = (channel(0), channel(1), channel(2));

    let lines = Lines::find(&brightness, scale);
    // the two channels do not depend on each other, so clean both at once
    let (red, blue) = rayon::join(|| lines.clean(&red), || lines.clean(&blue));

    RgbaImage::from_fn(width, height, |x, y| {
        let alpha = image.get_pixel(x, y)[3];
        let [r, g, b] = merge([brightness.get(x, y), red.get(x, y), blue.get(x, y)]);
        Rgba([r, g, b, alpha])
    })
}

/// The lines of a drawing, and what is needed to correct the color near them.
struct Lines {
    mask: Mask,
    /// How much each pixel belongs to a dark line, from 0 to 1.
    darkness: Grid<f32>,
    scale: f32,
}

impl Lines {
    fn find(brightness: &Grid<f32>, scale: f32) -> Self {
        let step = brightness
            .max_around(1)
            .combine(&brightness.min_around(1), |max, min| max - min);
        // closing fills in whatever is dark and thin; what changed is a line
        let radius = pixels(4.0, scale);
        let closed = brightness.max_around(radius).min_around(radius);
        Self {
            mask: step.map(|step| step > CONTRAST),
            darkness: closed.combine(brightness, |closed, value| {
                ((closed - value - 8.0) / 30.0).clamp(0.0, 1.0)
            }),
            scale,
        }
    }

    /// Removes from a color channel the halos beside the lines.
    fn clean(&self, color: &Grid<f32>) -> Grid<f32> {
        let line_color = self.line_color(color);
        let mut result = color.clone();
        let mut pending = self.mask.map(|_| true);

        for (away, search) in SEARCHES {
            let flat = near(&self.mask, pixels(away, self.scale) as f32).inverted();
            let search = pixels(search, self.scale);
            let reached = near(&flat, search as f32);
            let here = reached.and(&pending);
            if !here.any() {
                continue;
            }

            // accepts what is between the flat areas, the line itself and gray
            let (lowest, highest) = self.flat_range(color, &flat, &reached, search);
            let lowest = lowest.combine(&line_color, |lowest, line| {
                line.map_or(lowest, |line| lowest.min(line)).min(GRAY) - 1.0
            });
            let highest = highest.combine(&line_color, |highest, line| {
                line.map_or(highest, |line| highest.max(line)).max(GRAY) + 1.0
            });

            let excess = color.combine(&highest, |value, highest| (value - highest).max(0.0));
            let lack = color.combine(&lowest, |value, lowest| (lowest - value).max(0.0));
            let cleaned = color
                .combine(&self.only_thin(&excess), |value, excess| value - excess)
                .combine(&self.only_thin(&lack), |value, lack| value + lack);

            result = result
                .combine(&here, |old, here| (!here).then_some(old))
                .combine(&cleaned, |old, cleaned| old.unwrap_or(cleaned));
            pending = pending.without(&here);
        }
        result
    }

    /// The average color of the line close to each pixel, if there is one.
    /// The halos on opposite sides of a line cancel each other.
    fn line_color(&self, color: &Grid<f32>) -> Grid<Option<f32>> {
        let radius = 2.5 * self.scale;
        let weight = self.darkness.blur(radius);
        color
            .combine(&self.darkness, |value, darkness| value * darkness)
            .blur(radius)
            .combine(&weight, |sum, weight| {
                (weight > 0.03).then_some(sum / weight)
            })
    }

    /// The lowest and the highest color in the flat areas nearby.
    fn flat_range(
        &self,
        color: &Grid<f32>,
        flat: &Mask,
        reached: &Mask,
        search: u32,
    ) -> (Grid<f32>, Grid<f32>) {
        let reached = reached.to_opacity();
        let weight = reached.blur(1.5 * self.scale);
        // averages only what was reached, so that the rest does not weigh in
        let smooth = |values: Grid<f32>| {
            values
                .combine(&reached, |value, reached| value * reached)
                .blur(1.5 * self.scale)
                .combine(&weight, |sum, weight| sum / weight.max(1e-3))
        };
        let lowest = color
            .combine(flat, |value, flat| if flat { value } else { 255.0 })
            .min_around(search);
        let highest = color
            .combine(flat, |value, flat| if flat { value } else { 0.0 })
            .max_around(search);
        (smooth(lowest), smooth(highest))
    }

    /// Keeps what is as thin as a halo and drops what is wider.
    fn only_thin(&self, values: &Grid<f32>) -> Grid<f32> {
        let radius = pixels(HALO, self.scale);
        let wide = values.min_around(radius).max_around(radius);
        values.combine(&wide, |value, wide| value - wide)
    }
}

/// A measure from the constants above, in pixels of the current image.
fn pixels(measure: f32, scale: f32) -> u32 {
    (measure * scale).round().max(1.0) as u32
}

fn separate([r, g, b, _]: [u8; 4]) -> Channels {
    let [r, g, b] = [r, g, b].map(f32::from);
    let brightness = 0.299 * r + 0.587 * g + 0.114 * b;
    [
        brightness,
        (r - brightness) * 0.713 + GRAY,
        (b - brightness) * 0.564 + GRAY,
    ]
}

fn merge([brightness, red, blue]: Channels) -> [u8; 3] {
    let (red, blue) = (red - GRAY, blue - GRAY);
    [
        brightness + 1.403 * red,
        brightness - 0.714 * red - 0.344 * blue,
        brightness + 1.773 * blue,
    ]
    .map(|value| value.round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAPER: [u8; 4] = [225, 215, 205, 255];

    /// A black vertical line on light paper, with something beside it.
    fn drawing(beside: [u8; 4], width: u32) -> RgbaImage {
        RgbaImage::from_fn(120, 60, |x, _| {
            if (56..60).contains(&x) {
                Rgba([20, 20, 20, 255])
            } else if (60..60 + width).contains(&x) {
                Rgba(beside)
            } else {
                Rgba(PAPER)
            }
        })
    }

    fn tint(pixel: &Rgba<u8>) -> u8 {
        pixel[0].max(pixel[2]).abs_diff(pixel[1])
    }

    #[test]
    fn separating_and_merging_changes_nothing() {
        for color in [[0, 0, 0], [255, 255, 255], [200, 30, 90], [12, 240, 7]] {
            let [r, g, b] = color;
            let back = merge(separate([r, g, b, 255]));
            assert!((0..3).all(|i| back[i].abs_diff(color[i]) <= 1));
        }
    }

    #[test]
    fn removes_a_thin_colored_halo() {
        let dirty = drawing([255, 170, 170, 255], 2);
        let clean = clean_fringes(&dirty);

        assert!(tint(clean.get_pixel(61, 30)) < tint(dirty.get_pixel(61, 30)) / 2);
    }

    #[test]
    fn keeps_the_colors_of_the_drawing() {
        let dirty = drawing([200, 40, 40, 255], 40); // a wide red area
        let clean = clean_fringes(&dirty);

        for x in [10, 58, 80] {
            let (before, after) = (dirty.get_pixel(x, 30), clean.get_pixel(x, 30));
            assert!((0..4).all(|i| before[i].abs_diff(after[i]) <= 2));
        }
    }
}
