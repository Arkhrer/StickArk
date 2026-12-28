//! Opens the gaps that the model left half closed, or closed in some frames.
//!
//! A gap between the legs shows the background, but the model may stop before
//! its tip, or not see it at all in some frames, and then it blinks. When the
//! background has a single color, a gap can be recognized by it, and gets one
//! answer for all its pixels.

use image::RgbaImage;
use rayon::prelude::*;

use crate::distance::without_thin;
use crate::grid::Mask;
use crate::leftovers::erase;
use crate::regions::{Neighbors, keep_regions};
use crate::white_outline::steps_from;

const SAME_COLOR: u8 = 8; // the most that a channel of the background varies
const SURELY_OUTSIDE: u8 = 5; // alpha up to which the model had no doubt
const MIN_AREA: usize = 25;
/// Larger areas, relative to the character, are not touched: they may be the
/// background itself, or clothes of its color.
const MAX_AREA: f32 = 0.01;
const OPEN: f32 = 0.3; // the share left out that shows that it is a gap
/// Less than that is enough if there is a gap there in most of the frames.
const DOUBT: f32 = 0.03;
/// The tip of a gap is so narrow that the background mixes with the lines
/// around it. How dark it may get, how wide it may be and how far it may go:
const MIN_LIGHT: f32 = 0.8;
const TIP_HALF_WIDTH: f32 = 5.0;
const TIP_LENGTH: u32 = 24;

/// The frames must still have the colors of the background, hidden in the
/// transparent part.
pub fn open_gaps(frames: &mut [RgbaImage]) {
    let Some(background) = flat_background(frames) else {
        return;
    };
    let all_certain: Vec<Mask> = frames
        .par_iter()
        .map(|frame| gaps_where(frame, background, |_, left_out| left_out >= OPEN))
        .collect();
    let gaps: Vec<Mask> = frames
        .par_iter()
        .zip(&all_certain)
        .map(|(frame, certain)| {
            let doubtful = gaps_where(frame, background, |region, left_out| {
                (DOUBT..OPEN).contains(&left_out)
                    && is_gap_in_others(region, frames, &all_certain, background)
            });
            with_tips(&certain.or(&doubtful), frame, background)
        })
        .collect();
    frames
        .par_iter_mut()
        .zip(&gaps)
        .for_each(|(frame, gaps)| erase(frame, gaps));
}

/// The color of the background, if it is the same almost everywhere.
pub fn flat_background(frames: &[RgbaImage]) -> Option<[u8; 3]> {
    let outside: Vec<[u8; 3]> = frames
        .iter()
        .flat_map(|frame| frame.pixels().step_by(47)) // a sample is enough
        .filter(|pixel| pixel[3] <= SURELY_OUTSIDE)
        .map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    if outside.is_empty() {
        return None;
    }
    let usual = [0, 1, 2].map(|channel| {
        let mut values: Vec<u8> = outside.iter().map(|color| color[channel]).collect();
        values.sort_unstable();
        values[values.len() / 2]
    });
    let equal = outside.iter().filter(|&&color| is_same(color, usual));
    (equal.count() * 20 >= outside.len() * 19).then_some(usual)
}

/// Whether the difference between two colors is too small to notice.
pub fn is_same(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= SAME_COLOR)
}

/// The small areas with the color of the background that `accept` approves. It
/// receives the pixels and the share of them that the model left out.
fn gaps_where(
    frame: &RgbaImage,
    background: [u8; 3],
    accept: impl Fn(&[(u32, u32)], f32) -> bool,
) -> Mask {
    let same_color = Mask::from_fn(frame.width(), frame.height(), |x, y| {
        is_background(frame, x, y, background)
    });
    let character = frame.pixels().filter(|pixel| pixel[3] >= 128).count();
    let max_area = (character as f32 * MAX_AREA) as usize;

    keep_regions(&same_color, Neighbors::Sides, |region| {
        (MIN_AREA..=max_area).contains(&region.len()) && accept(region, left_out(region, frame))
    })
}

fn is_background(frame: &RgbaImage, x: u32, y: u32, background: [u8; 3]) -> bool {
    let [r, g, b, _] = frame.get_pixel(x, y).0;
    is_same([r, g, b], background)
}

/// From 0, all in the character, to 1, all in the background.
fn left_out(region: &[(u32, u32)], frame: &RgbaImage) -> f32 {
    let transparency = |&(x, y): &(u32, u32)| f32::from(255 - frame.get_pixel(x, y)[3]) / 255.0;
    region.iter().map(transparency).sum::<f32>() / region.len() as f32
}

/// Whether the color of the background, when it appears in this place, is
/// mostly in a gap. Around the character it does not count: the background
/// also passes where, in this frame, there may be a white ribbon.
fn is_gap_in_others(
    region: &[(u32, u32)],
    frames: &[RgbaImage],
    gaps: &[Mask],
    background: [u8; 3],
) -> bool {
    let (mut seen, mut in_gap) = (0, 0);
    for (frame, gaps) in frames.iter().zip(gaps) {
        for &(x, y) in region {
            if is_background(frame, x, y, background) {
                seen += 1;
                in_gap += usize::from(gaps.get(x, y));
            }
        }
    }
    in_gap * 2 >= seen
}

/// The gaps and the narrow ends where the color of the background darkens.
fn with_tips(gaps: &Mask, frame: &RgbaImage, background: [u8; 3]) -> Mask {
    if !gaps.any() {
        return gaps.clone();
    }
    let mixed = Mask::from_fn(frame.width(), frame.height(), |x, y| {
        let here = frame.get_pixel(x, y);
        !gaps.get(x, y)
            && (0..3).all(|c| f32::from(here[c]) >= MIN_LIGHT * f32::from(background[c]))
    });
    let narrow = mixed.without(&without_thin(&mixed, TIP_HALF_WIDTH));
    steps_from(gaps, &narrow, TIP_LENGTH).map(|steps| steps.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A character over white with a white gap of 10x40 pixels, whose alpha is
    /// given for the upper and the lower half.
    fn frame(background: u8, upper: u8, lower: u8) -> RgbaImage {
        RgbaImage::from_fn(400, 300, |x, y| {
            let body = (50..350).contains(&x) && (50..250).contains(&y);
            let gap = (200..210).contains(&x) && (100..140).contains(&y);
            match (gap, body) {
                (true, _) => Rgba([255, 255, 255, if y < 120 { upper } else { lower }]),
                (_, true) => Rgba([90, 60, 160, 255]),
                // a background of one color, or with another at the left
                _ if x < 25 => Rgba([background, 255, 255, 0]),
                _ => Rgba([255, 255, 255, 0]),
            }
        })
    }

    /// The alpha of the two halves of the gap, in the first frame.
    fn opened(mut frames: Vec<RgbaImage>) -> [u8; 2] {
        open_gaps(&mut frames);
        assert_eq!(frames[0].get_pixel(100, 100)[3], 255);
        [110, 130].map(|y| frames[0].get_pixel(205, y)[3])
    }

    #[test]
    fn finishes_a_gap_left_half_closed() {
        assert_eq!(opened(vec![frame(255, 255, 0)]), [0, 0]);
    }

    #[test]
    fn follows_the_tip_but_not_light_clothes() {
        let mut frame = frame(255, 0, 0);
        for y in 85..100 {
            (203..207).for_each(|x| frame.put_pixel(x, y, Rgba([225, 225, 225, 255])));
        }
        for (x, y) in (210..240).flat_map(|x| (100..140).map(move |y| (x, y))) {
            frame.put_pixel(x, y, Rgba([235, 235, 235, 255]));
        }
        let mut frames = [frame];
        open_gaps(&mut frames);
        assert_eq!(frames[0].get_pixel(205, 90)[3], 0);
        assert_eq!(frames[0].get_pixel(220, 120)[3], 255);
    }

    #[test]
    fn a_doubt_is_solved_by_the_other_frames() {
        let doubt = frame(255, 240, 240);
        let open = frame(255, 0, 0);
        assert_eq!(opened(vec![doubt.clone()]), [240, 240]);
        assert_eq!(opened(vec![doubt, open.clone(), open]), [0, 0]);
    }

    #[test]
    fn a_doubt_where_the_background_passes_stays() {
        let doubt = frame(255, 240, 240);
        let nothing = RgbaImage::from_pixel(400, 300, Rgba([255, 255, 255, 0]));
        assert_eq!(opened(vec![doubt, nothing.clone(), nothing]), [240, 240]);
    }

    #[test]
    fn white_that_was_never_in_doubt_stays() {
        let open = frame(255, 0, 0);
        let frames = vec![frame(255, 255, 255), open.clone(), open];
        assert_eq!(opened(frames), [255, 255]);
    }

    #[test]
    fn needs_a_background_of_one_color() {
        assert_eq!(opened(vec![frame(100, 255, 0)]), [255, 0]);
    }
}
