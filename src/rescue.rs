//! Brings back what the model missed in some frames of an animation.
//!
//! The model looks at one frame at a time, and may lose a hand that floats away
//! from the body. The other frames have the evidence that it lacks: a piece is
//! of the character if it has its colors, if the model at least suspected it in
//! some frame with the same drawing, and if it is not what usually appears in
//! that place, which would be the scenery.

use image::{RgbaImage, imageops};
use rayon::prelude::*;

use crate::distance::{near, without_thin};
use crate::grid::{Grid, Mask};
use crate::palette::Palette;
use crate::regions::{Neighbors, keep_regions};

/// Half of the size of the frames: enough for this, and four times faster.
const REDUCTION: u32 = 2;
const MIN_ODDS: f32 = 0.7; // of the colors of a missing piece
const MIN_AREA: usize = 60; // of a missing piece
const CHANGE: u8 = 22; // from this difference on, it is not what usually appears there
const SAME_DRAWING: f32 = 12.0; // average difference between two copies of a drawing
const SUSPICION: f32 = 0.03; // average alpha that shows the model hesitated
/// Pieces smaller than one in this many pixels of the character need to move
/// to be part of it, and not some speck of the background.
const SMALL_PIECE: usize = 100;

/// The color usually seen at each place when nothing is in front of it.
type Background = Grid<Option<[u8; 3]>>;

/// Corrects the transparency of the frames of an animation, whose background
/// must still be there, hidden in the transparent part.
pub fn rescue(frames: Vec<RgbaImage>, palette: &Palette) -> Vec<RgbaImage> {
    let small: Vec<RgbaImage> = frames.par_iter().map(reduce).collect();
    let background = usual_background(&small);
    frames
        .into_par_iter()
        .enumerate()
        .map(|(index, mut frame)| {
            let found = missing_pieces(&small, index, &background, palette);
            let specks = specks(&small[index], &found, &background);
            if found.any() || specks.any() {
                correct(&mut frame, &alpha_of(&small[index]), &found, &specks);
            }
            frame
        })
        .collect()
}

fn reduce(frame: &RgbaImage) -> RgbaImage {
    let side = |side: u32| (side / REDUCTION).max(1);
    imageops::thumbnail(frame, side(frame.width()), side(frame.height()))
}

fn alpha_of(image: &RgbaImage) -> Grid<f32> {
    Grid::from_fn(image.width(), image.height(), |x, y| {
        image.get_pixel(x, y)[3] as f32 / 255.0
    })
}

/// The median, over time, of what appears where the model sees nothing. `None`
/// where that happens in too few frames.
fn usual_background(frames: &[RgbaImage]) -> Background {
    let empty: Vec<Mask> = frames
        .par_iter()
        .map(|frame| near(&alpha_of(frame).map(|alpha| alpha > 0.05), 4.0).inverted())
        .collect();
    let enough = (frames.len() / 10).max(3);

    let (width, height) = frames[0].dimensions();
    Grid::from_fn(width, height, |x, y| {
        let seen: Vec<[u8; 4]> = frames
            .iter()
            .zip(&empty)
            .filter(|(_, empty)| empty.get(x, y))
            .map(|(frame, _)| frame.get_pixel(x, y).0)
            .collect();
        (seen.len() >= enough).then(|| {
            [0, 1, 2].map(|channel| {
                let mut values: Vec<u8> = seen.iter().map(|color| color[channel]).collect();
                values.sort_unstable();
                values[values.len() / 2]
            })
        })
    })
}

/// What is of the character in a frame, although the model left it out.
fn missing_pieces(
    frames: &[RgbaImage],
    index: usize,
    background: &Background,
    palette: &Palette,
) -> Mask {
    let frame = &frames[index];
    let similar = palette.odds(frame).blur(0.8).map(|odds| odds > MIN_ODDS);
    let left_out = alpha_of(frame).map(|alpha| alpha < 0.5);
    let candidates = without_thin(&similar, 1.0).and(&left_out);

    keep_regions(&candidates, Neighbors::SidesAndCorners, |region| {
        region.len() >= MIN_AREA
            && moved(region, frame, background) != Some(false)
            && frames
                .iter()
                .any(|other| same_drawing(region, frame, other) && suspected(region, other))
    })
}

/// Loose dots that the model took for the character.
fn specks(frame: &RgbaImage, found: &Mask, background: &Background) -> Mask {
    let solid = alpha_of(frame).map(|alpha| alpha >= 0.5);
    let total = solid.count();
    let found = near(found, 1.5);
    keep_regions(&solid, Neighbors::SidesAndCorners, |region| {
        region.len() * SMALL_PIECE < total
            && !region.iter().any(|&(x, y)| found.get(x, y))
            && moved(region, frame, background) != Some(true)
    })
}

/// Whether a region differs from what is usually there, or `None` if that is
/// not known.
fn moved(region: &[(u32, u32)], frame: &RgbaImage, background: &Background) -> Option<bool> {
    let differences: Vec<u8> = region
        .iter()
        .filter_map(|&(x, y)| {
            let usual = background.get(x, y)?;
            let here = frame.get_pixel(x, y);
            (0..3).map(|c| here[c].abs_diff(usual[c])).max()
        })
        .collect();
    if differences.len() * 10 <= region.len() * 3 {
        return None;
    }
    let changed = differences.iter().filter(|&&d| d > CHANGE).count();
    Some(changed * 4 > differences.len() * 3)
}

/// Whether two frames show the same thing in a region. Animations repeat their
/// drawings, and the model does not give the same answer to all the copies.
fn same_drawing(region: &[(u32, u32)], a: &RgbaImage, b: &RgbaImage) -> bool {
    let difference = |&(x, y): &(u32, u32)| {
        let (a, b) = (a.get_pixel(x, y), b.get_pixel(x, y));
        (0..3).map(|c| a[c].abs_diff(b[c]) as u32).sum::<u32>()
    };
    let total: u32 = region.iter().map(difference).sum();
    (total as f32) < SAME_DRAWING * 3.0 * region.len() as f32
}

fn suspected(region: &[(u32, u32)], frame: &RgbaImage) -> bool {
    let alpha = |&(x, y): &(u32, u32)| frame.get_pixel(x, y)[3] as f32 / 255.0;
    let total: f32 = region.iter().map(alpha).sum();
    total > SUSPICION * region.len() as f32
}

/// Adds the pieces found to the transparency of a frame, and takes the specks
/// out. The masks and `before`, the transparency they came from, are smaller
/// than the frame; only the difference is enlarged, to keep its fine edges.
fn correct(frame: &mut RgbaImage, before: &Grid<f32>, found: &Mask, specks: &Mask) {
    let after = before
        .combine(&found.to_opacity().blur(0.8), f32::max)
        .combine(
            &near(specks, 2.0),
            |alpha, speck| {
                if speck { 0.0 } else { alpha }
            },
        );
    let gain = after
        .combine(before, |after, before| after - before)
        .resize_smoothly(frame.width(), frame.height());
    for (pixel, gain) in frame.pixels_mut().zip(gain.values()) {
        let alpha = pixel[3] as f32 + gain * 255.0;
        pixel[3] = alpha.round().clamp(0.0, 255.0) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const RED: [u8; 3] = [200, 40, 40];
    const BLUE: [u8; 3] = [40, 40, 200];

    /// A red body over blue, and a red hand that changes place in each frame.
    /// `hand_alpha` is what the model answered about the hand.
    fn animation(hand_alpha: [u8; 6]) -> Vec<RgbaImage> {
        let within = |value: u32, from: u32, size: u32| (from..from + size).contains(&value);
        (0..6)
            .map(|frame| {
                RgbaImage::from_fn(300, 200, |x, y| {
                    let hand = within(x, 140 + frame * 25, 24) && within(y, 80, 24);
                    let body = within(x, 20, 80) && within(y, 40, 120);
                    let (color, alpha) = match (body, hand) {
                        (true, _) => (RED, 255),
                        (_, true) => (RED, hand_alpha[frame as usize]),
                        _ => (BLUE, 0),
                    };
                    let [r, g, b] = color;
                    Rgba([r, g, b, alpha])
                })
            })
            .collect()
    }

    fn alpha_of_hands(frames: Vec<RgbaImage>) -> Vec<u8> {
        let palette = Palette::learn(&frames).unwrap();
        let hands = (152..).step_by(25);
        let frames = rescue(frames, &palette);
        let alphas = frames.iter().zip(hands);
        alphas.map(|(frame, x)| frame.get_pixel(x, 92)[3]).collect()
    }

    #[test]
    fn brings_back_a_hand_the_model_suspected() {
        assert_eq!(alpha_of_hands(animation([30; 6])), [255; 6]);
    }

    #[test]
    fn colors_alone_are_not_enough() {
        assert_eq!(alpha_of_hands(animation([0; 6])), [0; 6]);
    }

    #[test]
    fn scenery_with_the_same_colors_stays_out() {
        let mut frames = animation([30; 6]);
        for frame in &mut frames {
            for (x, y) in (0..30).flat_map(|x| (0..30).map(move |y| (x + 250, y + 150))) {
                frame.put_pixel(x, y, Rgba([200, 40, 40, 10]));
            }
        }
        let palette = Palette::learn(&frames).unwrap();
        let frames = rescue(frames, &palette);
        assert_eq!(frames[0].get_pixel(265, 165)[3], 10);
    }

    #[test]
    fn specks_of_the_background_go_away() {
        let mut frames = animation([255; 6]);
        for (x, y) in (0..6).flat_map(|x| (0..6).map(move |y| (x + 250, y + 20))) {
            frames[2].get_pixel_mut(x, y)[3] = 255; // still blue
        }
        let palette = Palette::learn(&frames).unwrap();
        let frames = rescue(frames, &palette);
        assert_eq!(frames[2].get_pixel(253, 23)[3], 0);
        assert_eq!(frames[2].get_pixel(50, 100)[3], 255);
    }
}
