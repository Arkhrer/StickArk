//! Trims what is left of an old white outline around the character.
//!
//! `white_outline` looks for a whole outline. When the model removes most of
//! it, thin white lines remain in the narrow gaps between locks of hair or
//! fingers. The palette tells them from the white of the character itself.

use image::RgbaImage;

use crate::distance::near;
use crate::grid::Mask;
use crate::palette::Palette;
use crate::white_outline::steps_from;

const FOREIGN: f32 = 0.15; // odds below which a color is not of the character
const MIN_WHITE: u8 = 215; // every channel of a whitish pixel is at least this
const MAX_TINT: u8 = 40; // and the channels differ by at most this
const MAX_DEPTH: u32 = 28; // how far from the border to go
/// In a narrow gap the white mixes with the colors around it. Right next to
/// what is surely a leftover, less is enough:
const MIXED: f32 = 0.4;
const MIN_MIXED_WHITE: u8 = 185;
const GAP_DEPTH: u32 = 6;

/// Makes the leftovers transparent, going from the outside in.
///
/// The frame must still have the colors of the background, hidden in the
/// transparent part.
pub fn trim_leftovers(frame: &mut RgbaImage, palette: &Palette) {
    let empty = Mask::from_fn(frame.width(), frame.height(), |x, y| {
        frame.get_pixel(x, y)[3] < 128
    });
    let reached = reach(frame, &empty, palette);
    erase(frame, &reached);
}

/// Makes an area transparent, with soft edges next to what stays.
pub fn erase(frame: &mut RgbaImage, area: &Mask) {
    let alpha_at = |x, y| frame.get_pixel(x, y)[3];
    let (width, height) = frame.dimensions();
    let visible = Mask::from_fn(width, height, |x, y| area.get(x, y) && alpha_at(x, y) > 5);
    if !visible.any() {
        return;
    }

    // one pixel more where something solid came out, since its edge is mixed too
    let solid = Mask::from_fn(width, height, |x, y| {
        area.get(x, y) && alpha_at(x, y) >= 128
    });
    let keep = area
        .or(&near(&solid, 1.0))
        .inverted()
        .to_opacity()
        .blur(1.0);
    let around = near(&visible, 3.0);
    for (x, y, pixel) in frame.enumerate_pixels_mut() {
        let keep = keep.get(x, y);
        if area.get(x, y) && keep < 0.5 {
            pixel[3] = 0;
        } else if around.get(x, y) {
            pixel[3] = pixel[3].min((keep * 255.0).round() as u8);
        }
    }
}

/// The white that can be reached from the empty part.
fn reach(frame: &RgbaImage, empty: &Mask, palette: &Palette) -> Mask {
    let odds = palette.odds(frame);
    let whitish = whiter_than(frame, MIN_WHITE, MAX_TINT);
    let foreign = odds.blur(1.2).map(|odds| odds < FOREIGN).and(&whitish);
    let certain = walk(empty, &foreign, MAX_DEPTH).and(&foreign);

    let light = whiter_than(frame, MIN_MIXED_WHITE, u8::MAX);
    let mixed = odds.blur(0.6).map(|odds| odds < MIXED).and(&light);
    walk(&certain, &mixed, GAP_DEPTH)
}

fn walk(start: &Mask, path: &Mask, max_steps: u32) -> Mask {
    steps_from(start, path, max_steps).map(|steps| steps.is_some())
}

fn whiter_than(image: &RgbaImage, min_white: u8, max_tint: u8) -> Mask {
    Mask::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, _] = image.get_pixel(x, y).0;
        let (darkest, lightest) = (r.min(g).min(b), r.max(g).max(b));
        darkest >= min_white && lightest - darkest <= max_tint
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A red character over a background, with a strip of 8 pixels at its left
    /// that the model took for a part of it.
    fn trimmed(background: [u8; 3], strip: [u8; 3]) -> [u8; 2] {
        let mut frame = RgbaImage::from_fn(200, 100, |x, _| {
            let ([r, g, b], alpha) = match x {
                0..92 => (background, 0),
                92..100 => (strip, 255),
                _ => ([200, 40, 40], 255),
            };
            Rgba([r, g, b, alpha])
        });
        let palette = Palette::learn(std::slice::from_ref(&frame)).unwrap();
        trim_leftovers(&mut frame, &palette);
        [96, 105].map(|x| frame.get_pixel(x, 50)[3])
    }

    #[test]
    fn white_like_the_background_goes_away() {
        assert_eq!(trimmed([250, 250, 250], [250, 250, 250]), [0, 255]);
    }

    #[test]
    fn white_of_the_character_stays() {
        assert_eq!(trimmed([40, 40, 200], [250, 250, 250]), [255, 255]);
    }

    #[test]
    fn other_colors_stay_even_if_they_are_in_the_background() {
        assert_eq!(trimmed([40, 40, 200], [40, 40, 200]), [255, 255]);
    }
}
