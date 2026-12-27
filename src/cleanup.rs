//! Fixes what background removal leaves behind: specks, holes and rough edges.
//!
//! Distances are in pixels of the input image.

use image::RgbaImage;

use crate::distance::distance_to;
use crate::grid::{Grid, Mask};
use crate::regions::{Neighbors, keep_regions};

const CERTAIN: f32 = 0.6; // alpha from which a pixel surely belongs to the character
const DOUBTFUL: f32 = 0.06; // average alpha that tells a doubtful area from a real hole
const MIN_AREA: f32 = 0.01; // smaller pieces, relative to the whole, are leftovers

/// Cleans the transparency of a cutout, or returns `None` if nothing is left.
pub fn clean_cutout(cutout: &RgbaImage) -> Option<RgbaImage> {
    let alpha = Grid::from_fn(cutout.width(), cutout.height(), |x, y| {
        cutout.get_pixel(x, y)[3] as f32 / 255.0
    });
    let character = silhouette(&alpha);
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

/// The character: what is certain, plus the inner areas left in doubt.
fn silhouette(alpha: &Grid<f32>) -> Mask {
    let certain = keep_large(&alpha.map(|a| a >= CERTAIN));
    let (width, height) = certain.size();

    // a hole between arm and body has almost no alpha; a doubtful area has some
    let holes = holes(&certain);
    let doubtful = keep_regions(&holes, Neighbors::Sides, |region| {
        let sum: f32 = region.iter().map(|&(x, y)| alpha.get(x, y)).sum();
        sum / region.len() as f32 > DOUBTFUL
    });
    Mask::from_fn(width, height, |x, y| {
        certain.get(x, y) || doubtful.get(x, y)
    })
}

/// Drops the pieces that are too small to be part of the character.
fn keep_large(mask: &Mask) -> Mask {
    let min_area = MIN_AREA * mask.count() as f32;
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

    let empty = closed.map(|inside| !inside);
    let enclosed = keep_regions(&empty, Neighbors::Sides, |region| {
        !region
            .iter()
            .any(|&(x, y)| x == 0 || y == 0 || x == width + 1 || y == height + 1)
    });
    Mask::from_fn(width, height, |x, y| enclosed.get(x + 1, y + 1))
}

/// Solid inside, empty outside, and soft only at the very edge.
fn refine(alpha: &Grid<f32>, character: &Mask) -> Grid<f32> {
    let soft = character.to_opacity().blur(1.2);
    let near = distance_to(character, 4).map(|distance| distance <= 3.0);
    let outside = character.map(|inside| !inside);
    let deep = distance_to(&outside, 5).map(|distance| distance > 4.0);

    let alpha = alpha
        .combine(&near, |a, near| if near { a } else { 0.0 })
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
        let clean = clean_cutout(&dirty).unwrap();

        assert_eq!(clean.get_pixel(1, 1)[3], 0);
        assert_eq!(clean.get_pixel(50, 50)[3], 255);
    }

    #[test]
    fn fills_doubtful_areas_but_keeps_real_holes() {
        let dirty = cutout(|x, y| match (x, y) {
            (30..40, 30..40) => Some(80), // the model was not sure
            (60..70, 60..70) => Some(0),  // a real hole
            _ => None,
        });
        let clean = clean_cutout(&dirty).unwrap();

        assert_eq!(clean.get_pixel(35, 35)[3], 255);
        assert_eq!(clean.get_pixel(65, 65)[3], 0);
    }

    #[test]
    fn nothing_solid_leaves_nothing() {
        assert!(clean_cutout(&RgbaImage::new(10, 10)).is_none());
    }
}
