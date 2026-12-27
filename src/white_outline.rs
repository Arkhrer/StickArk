//! Detects a white outline that already came with the image.
//!
//! Many images on the internet are stickers already. Without this, the new
//! outline would be drawn around the old one.

use std::collections::VecDeque;

use image::RgbaImage;

use crate::distance::{distance_to, near};
use crate::grid::{Grid, Mask};
use crate::regions::{Neighbors, keep_regions};

const MIN_WHITE: u8 = 245; // every channel of a white pixel is at least this
const MAX_TINT: u8 = 14; // and the channels differ by at most this
const MAX_WIDTH: f32 = 0.045; // of the image side; anything wider is not an outline
const EDGE: f32 = 5.0; // how deep the blurred edge of the cutout goes
const MIN_HALF_WIDTH: f32 = 5.0; // thinner strips are highlights, not outline

/// The pixels of the white outline around `character`, or `None` without one.
///
/// `certain` is for when the outline was already seen, in another frame of the
/// same animation, and even a small piece of it counts.
pub fn find_white_outline(image: &RgbaImage, character: &Mask, certain: bool) -> Option<Mask> {
    let (width, height) = character.size();
    let max_width = (MAX_WIDTH * width.max(height) as f32).round() as u32;

    let outside = character.inverted();
    let edge = near(&outside, EDGE).and(character);
    let white = Mask::from_fn(width, height, |x, y| {
        let [r, g, b, _] = image.get_pixel(x, y).0;
        let (darkest, lightest) = (r.min(g).min(b), r.max(g).max(b));
        character.get(x, y) && darkest >= MIN_WHITE && lightest - darkest <= MAX_TINT
    });

    // walk from the outside in, stepping only on white or on the blurred edge
    let steps = steps_from(&outside, &white.or(&edge), max_width);
    let mut strip = steps.map(|steps| steps.is_some()).and(&white);

    // still white at the maximum depth: those are light clothes, leave them alone
    let frontier = steps.map(|steps| steps == Some(max_width));
    let beyond = near(&frontier, 1.5)
        .and(&white)
        .combine(&steps, |white, steps| white && steps.is_none());
    if beyond.any() {
        strip = strip.without(&near(&beyond, max_width as f32));
    }

    let not_strip = strip.inverted();
    let depth = distance_to(&not_strip, MIN_HALF_WIDTH as u32 + 1);
    let strip = keep_regions(&strip, Neighbors::SidesAndCorners, |region| {
        region
            .iter()
            .any(|&(x, y)| depth.get(x, y) >= MIN_HALF_WIDTH)
    });

    // an outline follows a good part of the border; a highlight does not
    let border = near(&outside, 1.0).and(character);
    let covered = border.and(&near(&strip, 8.0)).count();
    let convincing = covered * 4 >= border.count() && strip.count() >= covered * 6;
    if !strip.any() || !(certain || convincing) {
        return None;
    }
    let with_edge = near(&strip, 6.0).and(&strip.or(&edge));
    Some(with_edge.or(&near(&strip, 2.0).and(character)))
}

/// How many steps it takes to reach each pixel from `start`, walking only on
/// `path`. `None` where it takes more than `max_steps` or there is no way.
fn steps_from(start: &Mask, path: &Mask, max_steps: u32) -> Grid<Option<u32>> {
    let (width, height) = start.size();
    let mut steps = start.map(|inside| inside.then_some(0));
    let mut queue: VecDeque<(u32, u32)> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|&(x, y)| start.get(x, y))
        .collect();

    while let Some((x, y)) = queue.pop_front() {
        let Some(walked) = steps.get(x, y).filter(|&walked| walked < max_steps) else {
            continue;
        };
        for (x, y) in Neighbors::SidesAndCorners.around((x, y), start.size()) {
            if path.get(x, y) && steps.get(x, y).is_none() {
                steps.set(x, y, Some(walked + 1));
                queue.push_back((x, y));
            }
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A red square from 80 to 319, with the first `white` pixels around it white.
    fn square(white: u32) -> (RgbaImage, Mask) {
        let within = |x, y, from: u32, to: u32| (from..to).contains(&x) && (from..to).contains(&y);
        let image = RgbaImage::from_fn(400, 400, |x, y| {
            if within(x, y, 80 + white, 320 - white) {
                Rgba([200, 30, 30, 255])
            } else {
                Rgba([255; 4])
            }
        });
        (image, Mask::from_fn(400, 400, |x, y| within(x, y, 80, 320)))
    }

    #[test]
    fn counts_steps_along_the_path() {
        let start = Mask::from_fn(6, 1, |x, _| x == 0);
        let path = Mask::from_fn(6, 1, |x, _| x != 4);
        let steps = steps_from(&start, &path, 2);

        assert_eq!(
            steps.values().collect::<Vec<_>>(),
            [Some(0), Some(1), Some(2), None, None, None]
        );
    }

    #[test]
    fn finds_an_outline_all_around() {
        let (image, character) = square(14);
        let outline = find_white_outline(&image, &character, false).unwrap();

        assert!(outline.get(85, 200)); // 5 pixels deep
        assert!(!outline.get(200, 200)); // the middle of the square
        assert!(!outline.get(70, 200)); // outside the character
    }

    #[test]
    fn no_white_means_no_outline() {
        let (image, character) = square(0);
        assert!(find_white_outline(&image, &character, false).is_none());
    }

    #[test]
    fn light_clothes_are_not_an_outline() {
        let (image, character) = square(60); // too wide
        assert!(find_white_outline(&image, &character, false).is_none());
    }
}
