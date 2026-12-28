//! Fixes what background removal leaves behind: specks, holes and rough edges.
//!
//! Distances are in pixels of the input image.

use image::RgbaImage;

use crate::distance::{distance_to, near, without_thin};
use crate::grid::{Grid, Mask};
use crate::regions::{Neighbors, keep_regions};
use crate::white_outline::find_white_outline;

const CERTAIN: f32 = 0.6; // alpha from which a pixel surely belongs to the character
const DOUBTFUL: f32 = 0.06; // average alpha that tells a doubtful area from a real hole
const SOFT_EDGE: u32 = 5; // how far the edge of a hole may be soft
/// Pieces smaller than this, relative to the whole, are leftovers.
pub const SMALLEST_PIECE: f32 = 0.01;

/// What to do with a white outline that came with the image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OldOutline {
    Keep,
    /// Remove it if there is one.
    Detect,
    /// Remove it; it is already known that there is one.
    Remove,
}

/// Cleans the transparency of a cutout, or returns `None` if nothing is left.
///
/// `smallest_piece` is almost always `SMALLEST_PIECE`.
pub fn clean_cutout(
    cutout: &RgbaImage,
    old_outline: OldOutline,
    smallest_piece: f32,
) -> Option<RgbaImage> {
    let mut alpha = alpha_of(cutout);
    let mut character = silhouette(&alpha, smallest_piece);
    if old_outline != OldOutline::Keep
        && let Some(outline) =
            find_white_outline(cutout, &character, old_outline == OldOutline::Remove)
    {
        character = peel(&character, &outline, smallest_piece);
        alpha = alpha.combine(&near(&outline, 3.0), |a, near| if near { 0.0 } else { a });
    }
    if !character.any() {
        return None;
    }
    let alpha = refine(&alpha, &character);

    let mut result = cutout.clone();
    for (pixel, alpha) in result.pixels_mut().zip(alpha.values()) {
        pixel[3] = (alpha * 255.0).round() as u8;
    }
    Some(result)
}

/// Erases loose dots, common in GIFs that came without a background, and leaves
/// everything else as it is.
pub fn remove_specks(cutout: &RgbaImage) -> RgbaImage {
    let solid = alpha_of(cutout).map(|alpha| alpha >= 0.5);
    let total = solid.count();
    let large = |region: &[(u32, u32)]| region.len() * 500 > total;
    // the soft edges of what stays are close to it
    let kept = near(
        &keep_regions(&solid, Neighbors::SidesAndCorners, large),
        2.0,
    );

    let mut result = cutout.clone();
    for (x, y, pixel) in result.enumerate_pixels_mut() {
        if !kept.get(x, y) {
            pixel[3] = 0;
        }
    }
    result
}

/// Whether a cutout has a white outline that came with the image.
pub fn has_old_outline(cutout: &RgbaImage) -> bool {
    let character = silhouette(&alpha_of(cutout), SMALLEST_PIECE);
    find_white_outline(cutout, &character, false).is_some()
}

fn alpha_of(image: &RgbaImage) -> Grid<f32> {
    Grid::from_fn(image.width(), image.height(), |x, y| {
        image.get_pixel(x, y)[3] as f32 / 255.0
    })
}

/// The character: what is certain, plus the inner areas left in doubt.
fn silhouette(alpha: &Grid<f32>, smallest_piece: f32) -> Mask {
    let certain = keep_large(&alpha.map(|a| a >= CERTAIN), smallest_piece);

    // a hole between arm and body has almost no alpha; a doubtful area has some
    let holes = holes(&certain);
    let depth = distance_to(&certain, SOFT_EDGE);
    let doubtful = keep_regions(&holes, Neighbors::Sides, |region| {
        alpha_in_the_middle(region, alpha, &depth) > DOUBTFUL
    });
    certain.or(&doubtful)
}

/// The average alpha of a hole, without its edge. The edge is always soft, and
/// in a small hole it is most of the area.
fn alpha_in_the_middle(hole: &[(u32, u32)], alpha: &Grid<f32>, depth: &Grid<f32>) -> f32 {
    let depth_at = |&(x, y): &(u32, u32)| depth.get(x, y);
    let deepest = hole.iter().map(depth_at).fold(0.0, f32::max);
    let enough = (deepest * 0.7).min(SOFT_EDGE as f32);

    let middle = hole.iter().filter(|pixel| depth_at(pixel) >= enough);
    let (sum, count) = middle.fold((0.0, 0), |(sum, count), &(x, y)| {
        (sum + alpha.get(x, y), count + 1)
    });
    sum / count as f32
}

/// Drops the pieces that are too small to be part of the character.
fn keep_large(mask: &Mask, smallest_piece: f32) -> Mask {
    let min_area = smallest_piece * mask.count() as f32;
    keep_regions(mask, Neighbors::SidesAndCorners, |region| {
        region.len() as f32 > min_area
    })
}

/// The empty areas surrounded by the shape.
///
/// Where the shape touches the border of the image, the border closes it: a
/// character cut at the waist has no outline there.
fn holes(shape: &Mask) -> Mask {
    let (width, height) = shape.size();
    // one extra pixel on each side, to draw the closed borders on
    let mut closed = Mask::from_fn(width + 2, height + 2, |x, y| {
        let inside = (1..=width).contains(&x) && (1..=height).contains(&y);
        inside && shape.get(x - 1, y - 1)
    });
    for (border, inner) in [(0, 1), (height + 1, height)] {
        let touching = |x: &u32| closed.get(*x, inner);
        let first = (0..width + 2).find(touching);
        let last = (0..width + 2).rfind(touching);
        if let (Some(first), Some(last)) = (first, last) {
            (first..=last).for_each(|x| closed.set(x, border, true));
        }
    }
    for (border, inner) in [(0, 1), (width + 1, width)] {
        let touching = |y: &u32| closed.get(inner, *y);
        let first = (0..height + 2).find(touching);
        let last = (0..height + 2).rfind(touching);
        if let (Some(first), Some(last)) = (first, last) {
            (first..=last).for_each(|y| closed.set(border, y, true));
        }
    }

    let empty = closed.inverted();
    let enclosed = keep_regions(&empty, Neighbors::Sides, |region| {
        !region
            .iter()
            .any(|&(x, y)| x == 0 || y == 0 || x == width + 1 || y == height + 1)
    });
    Mask::from_fn(width, height, |x, y| enclosed.get(x + 1, y + 1))
}

/// The character without the outline, and without the crumbs left where they met.
fn peel(character: &Mask, outline: &Mask, smallest_piece: f32) -> Mask {
    let rest = character.without(outline);
    let opened = without_thin(&rest, 2.0);
    let smooth = opened.to_opacity().blur(2.0).map(|opacity| opacity >= 0.5);
    keep_large(&smooth, smallest_piece)
}

/// Solid inside, empty outside, and soft only at the very edge.
fn refine(alpha: &Grid<f32>, character: &Mask) -> Grid<f32> {
    let soft = character.to_opacity().blur(1.2);
    let around = near(character, 3.0);
    let deep = near(&character.inverted(), 4.0).inverted();

    let alpha = alpha
        .combine(&around, |a, around| if around { a } else { 0.0 })
        .combine(&soft, f32::max)
        .combine(&deep, |a, deep| if deep { 1.0 } else { a });

    // loose dots around the character would each get an outline of their own
    let attached = |region: &[(u32, u32)]| region.iter().any(|&(x, y)| character.get(x, y));
    let visible = alpha.map(|a| a > 0.0);
    let kept = keep_regions(&visible, Neighbors::SidesAndCorners, attached);
    let alpha = alpha.combine(&kept, |a, kept| if kept { a } else { 0.0 });

    let solid = alpha.map(|a| a >= 0.5);
    let loose = keep_regions(&solid, Neighbors::SidesAndCorners, |region| {
        !attached(region)
    });
    alpha.combine(&loose, |a, loose| if loose { 0.0 } else { a })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A character 60 pixels wide in the middle of a 100x100 image.
    fn cutout(alpha: impl Fn(u32, u32) -> Option<u8>) -> RgbaImage {
        RgbaImage::from_fn(100, 100, |x, y| {
            let inside = (20..80).contains(&x) && (20..80).contains(&y);
            let default = if inside { 255 } else { 0 };
            Rgba([200, 50, 50, alpha(x, y).unwrap_or(default)])
        })
    }

    #[test]
    fn removes_loose_specks() {
        let dirty = cutout(|x, y| (x < 4 && y < 4).then_some(255));
        let clean = clean_cutout(&dirty, OldOutline::Keep, SMALLEST_PIECE).unwrap();

        assert_eq!(clean.get_pixel(1, 1)[3], 0);
        assert_eq!(clean.get_pixel(50, 50)[3], 255);
    }

    #[test]
    fn small_pieces_stay_when_asked() {
        let hand = cutout(|x, y| (x < 4 && y < 4).then_some(255));
        let clean = clean_cutout(&hand, OldOutline::Keep, 0.001).unwrap();
        assert_eq!(clean.get_pixel(1, 1)[3], 255);
    }

    #[test]
    fn fills_doubtful_areas_but_keeps_real_holes() {
        let dirty = cutout(|x, y| match (x, y) {
            (30..40, 30..40) => Some(80), // the model was not sure
            (60..70, 60..70) => Some(0),  // a real hole
            _ => None,
        });
        let clean = clean_cutout(&dirty, OldOutline::Keep, SMALLEST_PIECE).unwrap();

        assert_eq!(clean.get_pixel(35, 35)[3], 255);
        assert_eq!(clean.get_pixel(65, 65)[3], 0);
    }

    #[test]
    fn a_small_hole_may_have_soft_edges() {
        let dirty = cutout(|x, y| match (x, y) {
            (41..47, 41..47) => Some(0),
            (40..48, 40..48) => Some(90),
            _ => None,
        });
        let clean = clean_cutout(&dirty, OldOutline::Keep, SMALLEST_PIECE).unwrap();
        assert_eq!(clean.get_pixel(44, 44)[3], 0);
    }

    #[test]
    fn nothing_solid_leaves_nothing() {
        assert!(
            clean_cutout(&RgbaImage::new(10, 10), OldOutline::Detect, SMALLEST_PIECE).is_none()
        );
    }

    #[test]
    fn peels_an_old_white_outline() {
        let sticker = RgbaImage::from_fn(400, 400, |x, y| {
            let within = |from, to| (from..to).contains(&x) && (from..to).contains(&y);
            match (within(94, 306), within(80, 320)) {
                (true, _) => Rgba([200, 30, 30, 255]),
                (false, true) => Rgba([255; 4]),
                (false, false) => Rgba([0; 4]),
            }
        });
        let alpha_at = |old_outline, x| {
            let clean = clean_cutout(&sticker, old_outline, SMALLEST_PIECE).unwrap();
            clean.get_pixel(x, 200)[3]
        };

        assert_eq!(alpha_at(OldOutline::Keep, 87), 255); // the outline stays
        assert_eq!(alpha_at(OldOutline::Detect, 87), 0); // the outline is gone
        assert_eq!(alpha_at(OldOutline::Detect, 110), 255); // the character is not
    }

    #[test]
    fn specks_go_away_but_soft_edges_stay() {
        let mut cutout = RgbaImage::new(100, 100);
        for y in 20..80 {
            for x in 20..80 {
                cutout.put_pixel(x, y, Rgba([90, 90, 90, 255]));
            }
            cutout.put_pixel(80, y, Rgba([90, 90, 90, 60]));
        }
        cutout.put_pixel(5, 5, Rgba([0, 0, 0, 255]));

        let clean = remove_specks(&cutout);
        assert_eq!(clean.get_pixel(5, 5)[3], 0);
        assert_eq!(clean.get_pixel(80, 50)[3], 60);
        assert_eq!(clean.get_pixel(50, 50)[3], 255);
    }
}
