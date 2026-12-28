//! Stops the edges of an animation from trembling.
//!
//! The AI models look at one frame at a time, so the outline they find changes
//! a little between frames even where nothing moved. GIFs also have dots that
//! dance around. Both go away by averaging each frame with the ones next to
//! it, but only in the places where the picture stood still.

use image::{Rgba, RgbaImage};
use rayon::prelude::*;

use crate::gaps::{flat_background, is_same};
use crate::grid::Grid;

const REACH: usize = 2; // frames on each side
const BLUR: f32 = 2.5; // so that noise does not look like movement
const MOVEMENT: f32 = 7.0; // from about this difference on, it is movement
/// How far around a pixel to look for movement. Between the black and the white
/// sides of a blurred line that moved, there is always a thin strip with the
/// same color as before, as if nothing had happened there.
const AROUND: u32 = 3;

/// Averages each frame with its neighbors in time, except where things moved.
///
/// `alpha_moves` tells whether changes in the transparency are movement (the
/// animation came without a background) or trembling (we removed it).
pub fn steady(frames: &[RgbaImage], alpha_moves: bool) -> Vec<RgbaImage> {
    let blurred: Vec<RgbaImage> = frames
        .par_iter()
        .map(|frame| blur(frame, alpha_moves))
        .collect();
    // when the background is of one color, that color does not tell whether a
    // place still belongs to the character
    let background = if alpha_moves {
        None
    } else {
        flat_background(frames)
    };
    let weights = weights();
    (0..frames.len())
        .into_par_iter()
        .map(|index| {
            let mut result = average(frames, &blurred, &weights, index);
            if let Some(background) = background {
                keep_alpha_where(&mut result, &frames[index], background);
            }
            result
        })
        .collect()
}

/// How much a neighbor counts for each possible difference between pixels.
fn weights() -> [f32; 256] {
    std::array::from_fn(|difference| (-(difference as f32 / MOVEMENT).powi(2)).exp())
}

fn blur(frame: &RgbaImage, with_alpha: bool) -> RgbaImage {
    let (width, height) = frame.dimensions();
    let channel = |index: usize| {
        Grid::from_fn(width, height, |x, y| frame.get_pixel(x, y)[index] as f32).blur(BLUR)
    };
    let colors = [channel(0), channel(1), channel(2)];
    let alpha = with_alpha.then(|| channel(3));
    RgbaImage::from_fn(width, height, |x, y| {
        let [r, g, b] = colors.each_ref().map(|color| color.get(x, y).round() as u8);
        let a = alpha.as_ref().map_or(255, |a| a.get(x, y).round() as u8);
        Rgba([r, g, b, a])
    })
}

fn average(
    frames: &[RgbaImage],
    blurred: &[RgbaImage],
    weights: &[f32; 256],
    index: usize,
) -> RgbaImage {
    let mut sums: Vec<[f32; 4]> = frames[index].pixels().map(|p| p.0.map(f32::from)).collect();
    let mut totals = vec![1.0; sums.len()];

    let first = index.saturating_sub(REACH);
    let last = (index + REACH).min(frames.len() - 1);
    for neighbor in (first..=last).filter(|&neighbor| neighbor != index) {
        let movement = movement_between(&blurred[index], &blurred[neighbor]);
        let cells = sums.iter_mut().zip(&mut totals);
        for (((sum, total), pixel), movement) in
            cells.zip(frames[neighbor].pixels()).zip(movement.values())
        {
            let weight = weights[movement as usize];
            for (sum, value) in sum.iter_mut().zip(pixel.0) {
                *sum += value as f32 * weight;
            }
            *total += weight;
        }
    }

    let mut result = frames[index].clone();
    for ((pixel, sum), total) in result.pixels_mut().zip(sums).zip(totals) {
        pixel.0 = sum.map(|value| (value / total).round() as u8);
    }
    result
}

/// Takes the transparency back from `original` where it has the given color.
fn keep_alpha_where(result: &mut RgbaImage, original: &RgbaImage, color: [u8; 3]) {
    for (pixel, before) in result.pixels_mut().zip(original.pixels()) {
        let [r, g, b, alpha] = before.0;
        if is_same([r, g, b], color) {
            pixel[3] = alpha;
        }
    }
}

/// How much changed at each pixel, or close to it.
fn movement_between(here: &RgbaImage, there: &RgbaImage) -> Grid<f32> {
    Grid::from_fn(here.width(), here.height(), |x, y| {
        largest_difference(here.get_pixel(x, y), there.get_pixel(x, y)) as f32
    })
    .max_around(AROUND)
}

fn largest_difference(a: &Rgba<u8>, b: &Rgba<u8>) -> u8 {
    let [r, g, b, a] = [0, 1, 2, 3].map(|channel| a[channel].abs_diff(b[channel]));
    r.max(g).max(b).max(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(20, 20, Rgba(color))
    }

    #[test]
    fn trembling_alpha_is_averaged() {
        let frames = [200, 255, 190].map(|alpha| plain([80, 80, 80, alpha]));
        let result = steady(&frames, false);
        assert_eq!(result[1].get_pixel(10, 10).0, [80, 80, 80, 215]);
    }

    #[test]
    fn movement_is_left_alone() {
        let frames = [20, 200].map(|gray| plain([gray, gray, gray, 255]));
        assert_eq!(steady(&frames, false), frames);

        let frames = [0, 255].map(|alpha| plain([80, 80, 80, alpha]));
        assert_eq!(steady(&frames, true), frames);
    }

    #[test]
    fn white_that_left_does_not_stay_over_white() {
        // a white ribbon in two frames, and only the background in the third
        let frame = |ribbon: bool| {
            RgbaImage::from_fn(60, 60, |x, y| {
                let inside = ribbon && (20..40).contains(&x) && (20..40).contains(&y);
                Rgba([255, 255, 255, if inside { 255 } else { 0 }])
            })
        };
        let frames = [frame(true), frame(true), frame(false)];
        assert_eq!(steady(&frames, false), frames);
    }

    #[test]
    fn a_line_that_left_makes_no_trace() {
        // a black line over the limit between gray and white
        let line = RgbaImage::from_fn(60, 20, |x, _| match x {
            0..28 => Rgba([190, 190, 190, 255]),
            28..32 => Rgba([0, 0, 0, 255]),
            _ => Rgba([255; 4]),
        });
        let gray = RgbaImage::from_pixel(60, 20, Rgba([190, 190, 190, 255]));
        let result = steady(&[gray, line], false);
        for x in 26..60 {
            assert!(result[0].get_pixel(x, 10)[0].abs_diff(190) <= 2, "at {x}");
        }
    }
}
