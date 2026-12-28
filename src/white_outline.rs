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
/// Half of the width of what is certainly an outline. Thinner strips may be just
/// highlights,
const OUTLINE_HALF_WIDTH: f32 = 5.0;
/// but not when it is known that there was an outline.
const LEFTOVER_HALF_WIDTH: f32 = 2.0;

/// The pixels of the white outline around `character`, or `None` without one.
///
/// `certain` is for when the outline was already seen, in another frame of the
/// same animation, and even a small piece of it counts. It is the same when the
/// image shows the outline outside the character: then the AI model has already
/// left most of it out, and only pieces remain.
pub fn find_white_outline(image: &RgbaImage, character: &Mask, certain: bool) -> Option<Mask> {
    let (width, height) = character.size();
    let max_width = (MAX_WIDTH * width.max(height) as f32).round() as u32;
    let all_white = white_pixels(image);
    let certain = certain || is_surrounded(&all_white, character, max_width);

    let outside = character.inverted();
    let edge = near(&outside, EDGE).and(character);
    let white = all_white.and(character);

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

    let depth = distance_to(&strip.inverted(), OUTLINE_HALF_WIDTH as u32 + 1);
    let pieces = |half_width: f32| {
        keep_regions(&strip, Neighbors::SidesAndCorners, |region| {
            region.iter().any(|&(x, y)| depth.get(x, y) >= half_width)
        })
    };
    let thick = pieces(OUTLINE_HALF_WIDTH);

    // an outline follows a good part of the border; a highlight does not
    let border = near(&outside, 1.0).and(character);
    let covered = border.and(&near(&thick, 8.0)).count();
    let convincing = thick.any() && covered * 4 >= border.count() && thick.count() >= covered * 6;
    if !certain && !convincing {
        return None;
    }
    let mut outline = near(&thick, 6.0)
        .and(&thick.or(&edge))
        .or(&near(&thick, 2.0).and(character));
    if certain {
        let thin = pieces(LEFTOVER_HALF_WIDTH).without(&thick);
        outline = outline.or(&near(&thin, 1.5).and(character));
    }
    outline.any().then_some(outline)
}

fn white_pixels(image: &RgbaImage) -> Mask {
    Mask::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, _] = image.get_pixel(x, y).0;
        let (darkest, lightest) = (r.min(g).min(b), r.max(g).max(b));
        darkest >= MIN_WHITE && lightest - darkest <= MAX_TINT
    })
}

/// Whether there is white right outside the character, and something else a
/// little farther. If it is white there too, it is just a white background.
fn is_surrounded(white: &Mask, character: &Mask, max_width: u32) -> bool {
    let max_width = max_width as f32;
    let distance = distance_to(character, (max_width * 1.5) as u32);
    let share_of_white = |from: f32, to: f32| {
        let ring = distance.map(|distance| distance > from && distance <= to);
        ring.and(white).count() as f32 / ring.count().max(1) as f32
    };
    let close = share_of_white(max_width * 0.05, max_width * 0.15);
    let farther = share_of_white(max_width, max_width * 1.5);
    close >= 0.7 && farther <= close / 2.0
}

/// How many steps it takes to reach each pixel from `start`, walking only on
/// `path`. `None` where it takes more than `max_steps` or there is no way.
pub fn steps_from(start: &Mask, path: &Mask, max_steps: u32) -> Grid<Option<u32>> {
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

    /// A red square inside a white one, on blue. The model left the outline out,
    /// except for a thin piece on the left.
    fn leftovers(background: [u8; 4]) -> (RgbaImage, Mask) {
        let within = |x, y, from: u32, to: u32| (from..to).contains(&x) && (from..to).contains(&y);
        let image = RgbaImage::from_fn(400, 400, |x, y| {
            if within(x, y, 100, 300) {
                Rgba([200, 30, 30, 255])
            } else if within(x, y, 88, 312) {
                Rgba([255; 4])
            } else {
                Rgba(background)
            }
        });
        let character = Mask::from_fn(400, 400, |x, y| {
            within(x, y, 100, 300) || ((94..100).contains(&x) && (150..180).contains(&y))
        });
        (image, character)
    }

    #[test]
    fn finds_pieces_when_the_outline_is_outside() {
        let (image, character) = leftovers([60, 90, 200, 255]);
        let outline = find_white_outline(&image, &character, false).unwrap();
        assert!(outline.get(97, 165));
        assert!(!outline.get(110, 165));
    }

    #[test]
    fn a_white_background_is_not_an_outline() {
        let (image, character) = leftovers([255; 4]);
        assert!(find_white_outline(&image, &character, false).is_none());
    }
}
