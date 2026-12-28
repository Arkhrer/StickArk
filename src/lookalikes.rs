//! Gives back the pieces of the character that the model took for background.
//!
//! A white sleeve over a white background may be left out in the few frames
//! where its white is exactly the same. In the others it is a little darker,
//! and the model gets it right. A piece with the same shape, solid and nearby
//! in another frame, tells the sleeve from a real gap.

use image::RgbaImage;
use rayon::prelude::*;

use crate::distance::near;
use crate::gaps::{flat_background, is_same};
use crate::grid::Mask;
use crate::regions::{Neighbors, visit_regions};

const LIGHTNESS: u8 = 33; // how far from the background a piece may be
const TINT: u8 = 16; // and how much that may vary between the channels
const MIN_AREA: f32 = 0.005; // of the character; small shapes are all alike
const LEFT_OUT: f32 = 0.3; // the share left out that makes a piece suspect
const SOLID: f32 = 0.03; // and the most that its twin may have
const ALIKE: f32 = 0.75; // what two shapes must have in common
const REACH: f32 = 0.13; // how far a piece moves, relative to the image

/// A connected area whose color is close to the one of the background.
struct Piece {
    pixels: Vec<(u32, u32)>,
    center: (i32, i32),
    /// From 0, all in the character, to 1, all in the background.
    left_out: f32,
    /// Whether it is impossible to tell it from the background by its color.
    same_color: bool,
}

/// The frames must still have the colors of the background, hidden in the
/// transparent part.
pub fn restore_lookalikes(frames: &mut [RgbaImage]) {
    let Some(background) = flat_background(frames) else {
        return;
    };
    let pieces: Vec<Vec<Piece>> = frames
        .par_iter()
        .map(|frame| find_pieces(frame, background))
        .collect();
    let twins: Vec<&Piece> = pieces
        .iter()
        .flatten()
        .filter(|piece| piece.left_out < SOLID && !piece.same_color)
        .collect();

    frames.par_iter_mut().zip(&pieces).for_each(|(frame, own)| {
        for piece in own {
            if piece.left_out >= LEFT_OUT && piece.same_color && has_twin(piece, &twins, frame) {
                fill(frame, piece);
            }
        }
    });
}

fn find_pieces(frame: &RgbaImage, background: [u8; 3]) -> Vec<Piece> {
    let light = Mask::from_fn(frame.width(), frame.height(), |x, y| {
        let here = frame.get_pixel(x, y);
        let [r, g, b] = [0, 1, 2].map(|channel| here[channel].abs_diff(background[channel]));
        let farthest = r.max(g).max(b);
        farthest <= LIGHTNESS && farthest - r.min(g).min(b) <= TINT
    });
    let character = frame.pixels().filter(|pixel| pixel[3] >= 128).count();
    let min_area = (character as f32 * MIN_AREA) as usize;

    let mut pieces = Vec::new();
    visit_regions(&light, Neighbors::Sides, |region| {
        // larger than half of the character, it is the background itself
        if region.len() >= min_area.max(1) && region.len() * 2 < character {
            pieces.push(Piece::new(region, frame, background));
        }
    });
    pieces
}

impl Piece {
    fn new(region: &[(u32, u32)], frame: &RgbaImage, background: [u8; 3]) -> Self {
        let count = region.len();
        let (mut x_sum, mut y_sum, mut left_out, mut same) = (0, 0, 0.0, 0);
        for &(x, y) in region {
            let [r, g, b, alpha] = frame.get_pixel(x, y).0;
            x_sum += x as usize;
            y_sum += y as usize;
            left_out += f32::from(255 - alpha) / 255.0;
            same += usize::from(is_same([r, g, b], background));
        }
        Self {
            pixels: region.to_vec(),
            center: ((x_sum / count) as i32, (y_sum / count) as i32),
            left_out: left_out / count as f32,
            same_color: same * 2 > count,
        }
    }
}

/// Whether the same piece appears, solid, in another frame.
fn has_twin(piece: &Piece, twins: &[&Piece], frame: &RgbaImage) -> bool {
    let (width, height) = frame.dimensions();
    let reach = REACH * width.max(height) as f32;
    let mut shape = Mask::from_fn(width, height, |_, _| false);
    for &(x, y) in &piece.pixels {
        shape.set(x, y, true);
    }

    twins.iter().any(|twin| {
        let dx = piece.center.0 - twin.center.0;
        let dy = piece.center.1 - twin.center.1;
        if (dx as f32).hypot(dy as f32) > reach {
            return false;
        }
        // the twin is moved over the piece, center with center
        let moved = twin.pixels.iter().filter_map(|&(x, y)| {
            let x = x.checked_add_signed(dx).filter(|&x| x < width)?;
            let y = y.checked_add_signed(dy).filter(|&y| y < height)?;
            Some((x, y))
        });
        let common = moved.filter(|&(x, y)| shape.get(x, y)).count();
        let total = piece.pixels.len() + twin.pixels.len() - common;
        common as f32 >= ALIKE * total as f32
    })
}

fn fill(frame: &mut RgbaImage, piece: &Piece) {
    let mut shape = Mask::from_fn(frame.width(), frame.height(), |_, _| false);
    for &(x, y) in &piece.pixels {
        shape.set(x, y, true);
    }
    // the soft edge of the hole is over the lines around it
    let shape = near(&shape, 3.0);
    for (pixel, inside) in frame.pixels_mut().zip(shape.values()) {
        if inside {
            pixel[3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A purple body over white, with a light piece in it: a sleeve of 40x20
    /// pixels, or as wide as asked, at `left`.
    fn frame(left: u32, width: u32, white: u8, alpha: u8) -> RgbaImage {
        RgbaImage::from_fn(400, 300, |x, y| {
            let body = (50..350).contains(&x) && (50..250).contains(&y);
            let sleeve = (left..left + width).contains(&x) && (100..120).contains(&y);
            match (sleeve, body) {
                (true, _) => Rgba([white, white, white, alpha]),
                (_, true) => Rgba([90, 60, 160, 255]),
                _ => Rgba([255, 255, 255, 0]),
            }
        })
    }

    /// The alpha of the sleeve in the first frame.
    fn restored(mut frames: Vec<RgbaImage>) -> u8 {
        restore_lookalikes(&mut frames);
        assert_eq!(frames[0].get_pixel(10, 10)[3], 0);
        frames[0].get_pixel(115, 110)[3]
    }

    #[test]
    fn a_sleeve_comes_back_if_it_is_solid_in_another_frame() {
        let frames = vec![frame(100, 40, 255, 0), frame(130, 40, 236, 255)];
        assert_eq!(restored(frames), 255);
    }

    #[test]
    fn a_gap_has_no_twin() {
        let other_shape = frame(130, 90, 236, 255);
        assert_eq!(restored(vec![frame(100, 40, 255, 0), other_shape]), 0);
        // the same gap, but missed by the model, says nothing
        let missed = frame(130, 40, 255, 255);
        assert_eq!(restored(vec![frame(100, 40, 255, 0), missed]), 0);
    }
}
