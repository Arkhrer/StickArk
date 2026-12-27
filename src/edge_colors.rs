//! Recovers the true color of the soft edges of a cutout.
//!
//! In the original image, a pixel on the edge is a mix of the subject and the
//! background behind it. Making it translucent is not enough: the background
//! color stays there as a halo.
//!
//! This is the multi-level foreground estimation of Germer et al. (2020),
//! <https://arxiv.org/abs/2006.14970>, following the implementation in the
//! PyMatting library (MIT license).

use image::{Rgba, RgbaImage};

use crate::grid::Grid;

type Color = [f32; 3];

const SMALL_SIZE: u32 = 32; // up to this size, a level is refined many times
const SMALL_ROUNDS: u32 = 10;
const LARGE_ROUNDS: u32 = 2;
const MIN_SMOOTHNESS: f32 = 1e-5;

/// Replaces the color of each pixel with the color of the subject alone.
///
/// `cutout` must have the colors of the original image, background included.
pub fn recover_edge_colors(cutout: &RgbaImage) -> RgbaImage {
    let (width, height) = cutout.dimensions();
    let color = Grid::from_fn(width, height, |x, y| {
        let [r, g, b, _] = cutout.get_pixel(x, y).0;
        [r, g, b].map(|v| v as f32 / 255.0)
    });
    let alpha = Grid::from_fn(width, height, |x, y| {
        cutout.get_pixel(x, y)[3] as f32 / 255.0
    });

    // starts from the average colors and refines them on larger and larger
    // versions of the image, up to the full size
    let mut subject = Grid::from_fn(1, 1, |_, _| average(&color, &alpha, |a| a > 0.9));
    let mut background = Grid::from_fn(1, 1, |_, _| average(&color, &alpha, |a| a < 0.1));
    let levels = (width.max(height) as f32).log2().ceil().max(1.0) as u32;
    for level in 0..=levels {
        let size_at = |side: u32| {
            let progress = level as f64 / levels as f64;
            (side as f64).powf(progress).round() as u32
        };
        let size = (size_at(width), size_at(height));
        subject = resize(&subject, size);
        background = resize(&background, size);
        refine(
            &mut subject,
            &mut background,
            &resize(&color, size),
            &resize(&alpha, size),
        );
    }

    RgbaImage::from_fn(width, height, |x, y| {
        let [r, g, b] = subject.get(x, y).map(|v| (v * 255.0).round() as u8);
        Rgba([r, g, b, cutout.get_pixel(x, y)[3]])
    })
}

/// The average color where `chosen` accepts the alpha.
fn average(color: &Grid<Color>, alpha: &Grid<f32>, chosen: impl Fn(f32) -> bool) -> Color {
    let mut sum = [0.0_f64; 3];
    let mut count = 0.0;
    for (color, _) in color
        .values()
        .zip(alpha.values())
        .filter(|&(_, a)| chosen(a))
    {
        for (sum, channel) in sum.iter_mut().zip(color) {
            *sum += channel as f64;
        }
        count += 1.0;
    }
    sum.map(|sum| (sum / (count + 1e-5)) as f32)
}

/// Changes the size by repeating or skipping pixels.
fn resize<T: Copy + Send + Sync>(grid: &Grid<T>, (width, height): (u32, u32)) -> Grid<T> {
    let (old_width, old_height) = grid.size();
    Grid::from_fn(width, height, |x, y| {
        grid.get(x * old_width / width, y * old_height / height)
    })
}

/// Adjusts both colors of each pixel so that, mixed by the alpha, they give
/// the color of the image, while staying close to the colors around them.
fn refine(
    subject: &mut Grid<Color>,
    background: &mut Grid<Color>,
    color: &Grid<Color>,
    alpha: &Grid<f32>,
) {
    let (width, height) = alpha.size();
    let small = width.max(height) <= SMALL_SIZE;
    let rounds = if small { SMALL_ROUNDS } else { LARGE_ROUNDS };

    for _ in 0..rounds {
        for y in 0..height {
            for x in 0..width {
                let a = alpha.get(x, y);
                let rest = 1.0 - a;
                let mixed = color.get(x, y);

                // two equations with two unknowns, the same for each channel
                let mut subject_weight = a * a;
                let mut background_weight = rest * rest;
                let mut subject_sum = mixed.map(|channel| a * channel);
                let mut background_sum = mixed.map(|channel| rest * channel);

                let neighbors = [
                    (x.saturating_sub(1), y),
                    ((x + 1).min(width - 1), y),
                    (x, y.saturating_sub(1)),
                    (x, (y + 1).min(height - 1)),
                ];
                for (x, y) in neighbors {
                    // a sudden change of alpha means an edge, where the image
                    // says little and the neighbors must weigh more
                    let weight = MIN_SMOOTHNESS + (a - alpha.get(x, y)).abs();
                    subject_weight += weight;
                    background_weight += weight;
                    let (near_subject, near_background) = (subject.get(x, y), background.get(x, y));
                    for channel in 0..3 {
                        subject_sum[channel] += weight * near_subject[channel];
                        background_sum[channel] += weight * near_background[channel];
                    }
                }

                let cross = a * rest;
                let scale = 1.0 / (subject_weight * background_weight - cross * cross);
                let solve = |weight: f32, own: Color, other: Color| -> Color {
                    std::array::from_fn(|channel| {
                        let value = weight * own[channel] - cross * other[channel];
                        (scale * value).clamp(0.0, 1.0)
                    })
                };
                subject.set(x, y, solve(background_weight, subject_sum, background_sum));
                background.set(x, y, solve(subject_weight, background_sum, subject_sum));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_the_background_from_the_edge() {
        // red subject on the left, green background on the right, and an edge
        // four pixels wide where the two mix
        let cutout = RgbaImage::from_fn(64, 64, |x, _| {
            let a = (1.0 - (x as f32 - 29.0) / 5.0).clamp(0.0, 1.0);
            let mix = |subject: f32, background: f32| {
                (a * subject + (1.0 - a) * background).round() as u8
            };
            let alpha = (a * 255.0).round() as u8;
            Rgba([mix(220.0, 0.0), mix(20.0, 200.0), mix(30.0, 0.0), alpha])
        });
        let clean = recover_edge_colors(&cutout);

        let half = clean.get_pixel(32, 32); // 40% subject
        assert!(cutout.get_pixel(32, 32)[1] > 100); // very green before
        assert!(half[1] < 40, "still green: {half:?}");
        assert!(half[0] > 200, "not red enough: {half:?}");
        assert_eq!(half[3], cutout.get_pixel(32, 32)[3]);
    }

    #[test]
    fn solid_pixels_do_not_change() {
        let cutout = RgbaImage::from_fn(40, 30, |x, y| Rgba([x as u8 * 5, y as u8 * 8, 77, 255]));
        let clean = recover_edge_colors(&cutout);

        for (before, after) in cutout.pixels().zip(clean.pixels()) {
            assert!((0..3).all(|i| before[i].abs_diff(after[i]) <= 1));
        }
    }
}
