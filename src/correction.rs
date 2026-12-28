//! What the person fixed by hand in a cutout: what to bring back and what to
//! erase, on top of the answer of the model.
//!
//! It refers to the original image, so it goes on working with another model or
//! with other options.

use std::io::Cursor;

use anyhow::{Result, bail};
use image::{GrayImage, ImageFormat, Luma, RgbImage, RgbaImage, imageops};

use crate::cache::hash;
use crate::distance::near;
use crate::grid::{Grid, Mask};
use crate::regions::{Neighbors, visit_regions};
use crate::separate::{Hint, separate};

/// The longest side of a correction, whatever the size of the image.
const SIZE: u32 = 1024;
/// Longer strokes are analyzed in a smaller size.
const SEPARATION_SIZE: u32 = 480;
/// How much to look around a stroke for examples of each side, in pixels.
const MARGIN: u32 = 40;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fix {
    Nothing,
    Keep,
    Erase,
}

#[derive(Debug)]
pub struct Correction {
    fixes: Grid<Fix>,
    /// Identifies the content.
    id: String,
}

impl PartialEq for Correction {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Correction {
    fn new(fixes: Grid<Fix>) -> Self {
        let (width, height) = fixes.size();
        let mut content: Vec<u8> = fixes.values().map(to_gray).collect();
        content.extend([width, height].map(u32::to_le_bytes).as_flattened());
        Self {
            id: hash(&content),
            fixes,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// A gray image: white where something comes back, and black where it goes.
    pub fn to_png(&self) -> Result<Vec<u8>> {
        let (width, height) = self.fixes.size();
        let image = GrayImage::from_fn(width, height, |x, y| Luma([to_gray(self.fixes.get(x, y))]));
        let mut file = Cursor::new(Vec::new());
        image.write_to(&mut file, ImageFormat::Png)?;
        Ok(file.into_inner())
    }

    pub fn from_png(file: &[u8]) -> Result<Self> {
        let image = image::load_from_memory(file)?.into_luma8();
        if image.width().max(image.height()) != SIZE {
            bail!("a correction has another size");
        }
        Ok(Self::new(Grid::from_fn(
            image.width(),
            image.height(),
            |x, y| match image.get_pixel(x, y)[0] {
                0 => Fix::Erase,
                255 => Fix::Keep,
                _ => Fix::Nothing,
            },
        )))
    }

    /// Changes the transparency of the cutout. What comes back gets its colors
    /// from the original, since the cutout may have others there.
    pub fn apply(&self, cutout: &RgbaImage, original: &RgbImage) -> RgbaImage {
        let (width, height) = cutout.dimensions();
        let keep = self.weight(Fix::Keep, width, height);
        let erase = self.weight(Fix::Erase, width, height);
        let mut result = cutout.clone();
        for (x, y, pixel) in result.enumerate_pixels_mut() {
            let keep = keep.get(x, y);
            for (color, original) in pixel.0.iter_mut().zip(original.get_pixel(x, y).0) {
                *color = (*color as f32 * (1.0 - keep) + original as f32 * keep).round() as u8;
            }
            pixel[3] = correct(pixel[3], keep, erase.get(x, y));
        }
        result
    }

    /// From 0 to 1, how much each pixel gets of a fix. The edges are soft.
    fn weight(&self, fix: Fix, width: u32, height: u32) -> Grid<f32> {
        let chosen = self.fixes.map(|other| other == fix).to_opacity();
        chosen.resize_smoothly(width, height).blur(1.0)
    }
}

fn to_gray(fix: Fix) -> u8 {
    match fix {
        Fix::Erase => 0,
        Fix::Nothing => 128,
        Fix::Keep => 255,
    }
}

fn correct(alpha: u8, keep: f32, erase: f32) -> u8 {
    (alpha as f32 * (1.0 - erase)).max(keep * 255.0).round() as u8
}

/// What the person drew without lifting the brush.
pub struct Stroke {
    /// In pixels of the canvas.
    pub points: Vec<(f32, f32)>,
    pub size: f32,
    /// Bring back instead of erasing.
    pub keep: bool,
    /// Change only the object that is under the stroke, instead of all of it.
    pub follow_edges: bool,
}

/// A copy of the image in the size of the corrections, to paint on.
pub struct Canvas {
    colors: RgbImage,
    alpha: Grid<u8>,
}

impl Canvas {
    pub fn new(cutout: &RgbaImage, original: &RgbImage) -> Self {
        let longest = cutout.width().max(cutout.height());
        let resize = |side: u32| ((side * SIZE) as f32 / longest as f32).round().max(1.0) as u32;
        let (width, height) = (resize(cutout.width()), resize(cutout.height()));
        let small = |image| imageops::resize(image, width, height, imageops::FilterType::Triangle);
        let alpha = GrayImage::from_fn(cutout.width(), cutout.height(), |x, y| {
            Luma([cutout.get_pixel(x, y)[3]])
        });
        let alpha = imageops::resize(&alpha, width, height, imageops::FilterType::Triangle);
        Self {
            colors: small(original),
            alpha: Grid::from_fn(width, height, |x, y| alpha.get_pixel(x, y)[0]),
        }
    }

    /// The transparency after a correction.
    fn corrected(&self, correction: Option<&Correction>) -> Grid<u8> {
        let Some(correction) = correction else {
            return self.alpha.clone();
        };
        let (width, height) = self.alpha.size();
        let keep = correction.weight(Fix::Keep, width, height);
        let erase = correction.weight(Fix::Erase, width, height);
        Grid::from_fn(width, height, |x, y| {
            correct(self.alpha.get(x, y), keep.get(x, y), erase.get(x, y))
        })
    }

    /// The whole image, darker where it was removed.
    pub fn view(&self, correction: Option<&Correction>) -> RgbaImage {
        let alpha = self.corrected(correction);
        RgbaImage::from_fn(self.colors.width(), self.colors.height(), |x, y| {
            let light = 0.25 + 0.75 * alpha.get(x, y) as f32 / 255.0;
            let [r, g, b] = self.colors.get_pixel(x, y).0;
            let [r, g, b] = [r, g, b].map(|color| (color as f32 * light).round() as u8);
            image::Rgba([r, g, b, 255])
        })
    }

    /// Adds a stroke to a correction, or returns `None` if it changes nothing.
    pub fn paint(&self, correction: Option<&Correction>, stroke: &Stroke) -> Option<Correction> {
        let (width, height) = self.alpha.size();
        let solid = self.corrected(correction).map(|alpha| alpha > 127);
        let painted = stroke.mask(width, height);
        // what the tool can change
        let target = if stroke.keep {
            painted.without(&solid)
        } else {
            painted.and(&solid)
        };
        if !target.any() {
            return None;
        }
        let mut area = painted;
        if stroke.follow_edges
            && let Some(object) = self.find_object(&solid, &area, &target)
        {
            // if it found almost nothing, the person meant all that was painted
            if object.and(&target).count() * 50 >= target.count() {
                area = object;
            }
        }
        if !stroke.keep {
            area = area.or(&slivers(&solid, &solid.without(&area)));
        }
        let fixes = match correction {
            // the size may differ by a pixel when the image is enlarged or not
            Some(correction) => correction.fixes.resize(width, height),
            None => area.map(|_| Fix::Nothing),
        };
        let fix = if stroke.keep { Fix::Keep } else { Fix::Erase };
        Some(Correction::new(fixes.combine(&area, |before, painted| {
            if painted { fix } else { before }
        })))
    }

    /// The part of a stroke that belongs to the object the person is after,
    /// which may be a piece of background to erase.
    ///
    /// Outside the stroke, the cutout is taken as right.
    fn find_object(&self, solid: &Mask, painted: &Mask, target: &Mask) -> Option<Mask> {
        let (width, height) = painted.size();
        let (left, top, right, bottom) = bounds(painted)?;
        let (left, top) = (left.saturating_sub(MARGIN), top.saturating_sub(MARGIN));
        let right = (right + MARGIN).min(width - 1);
        let bottom = (bottom + MARGIN).min(height - 1);
        let crop = (right - left + 1, bottom - top + 1);

        let longest = crop.0.max(crop.1);
        let resize = |side: u32| (side * SEPARATION_SIZE.min(longest) / longest).max(1);
        let small = (resize(crop.0), resize(crop.1));
        let colors = imageops::crop_imm(&self.colors, left, top, crop.0, crop.1).to_image();
        let colors = imageops::resize(&colors, small.0, small.1, imageops::FilterType::Triangle);
        let hints = Grid::from_fn(crop.0, crop.1, |x, y| {
            let (x, y) = (x + left, y + top);
            if target.get(x, y) {
                Hint::Open
            } else if solid.get(x, y) {
                Hint::Object
            } else {
                Hint::Background
            }
        });
        let object = separate(&colors, &hints.resize(small.0, small.1))?;
        let object = object.to_opacity().resize_smoothly(crop.0, crop.1);
        // erasing takes what turned out to be background
        let erasing = target.and(solid).any();
        Some(Mask::from_fn(width, height, |x, y| {
            let inside = (left..=right).contains(&x) && (top..=bottom).contains(&y);
            inside && painted.get(x, y) && (object.get(x - left, y - top) > 0.5) != erasing
        }))
    }
}

impl Stroke {
    /// What the brush touched.
    fn mask(&self, width: u32, height: u32) -> Mask {
        let radius = (self.size / 2.0).max(0.5);
        let mut mask = Mask::from_fn(width, height, |_, _| false);
        let ends = self.points.iter().skip(1).chain(self.points.last());
        for (&from, &to) in self.points.iter().zip(ends) {
            let range = |a: f32, b: f32, limit: u32| {
                let start = (a.min(b) - radius).max(0.0) as u32;
                start..((a.max(b) + radius).max(0.0) as u32 + 1).min(limit)
            };
            for y in range(from.1, to.1, height) {
                for x in range(from.0, to.0, width) {
                    let center = (x as f32 + 0.5, y as f32 + 0.5);
                    if distance_to_segment(center, from, to) <= radius {
                        mask.set(x, y, true);
                    }
                }
            }
        }
        mask
    }
}

fn distance_to_segment(point: (f32, f32), from: (f32, f32), to: (f32, f32)) -> f32 {
    let along = (to.0 - from.0, to.1 - from.1);
    let offset = (point.0 - from.0, point.1 - from.1);
    let length = along.0 * along.0 + along.1 * along.1;
    let position = if length > 0.0 {
        ((offset.0 * along.0 + offset.1 * along.1) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (offset.0 - position * along.0).hypot(offset.1 - position * along.1)
}

/// The first and last column and row with something: left, top, right, bottom.
fn bounds(mask: &Mask) -> Option<(u32, u32, u32, u32)> {
    let (width, height) = mask.size();
    let column = |&x: &u32| (0..height).any(|y| mask.get(x, y));
    let row = |&y: &u32| (0..width).any(|x| mask.get(x, y));
    Some((
        (0..width).find(column)?,
        (0..height).find(row)?,
        (0..width).rfind(column)?,
        (0..height).rfind(row)?,
    ))
}

/// Little pieces that an eraser separated from the character. The ones that were
/// already loose stay.
fn slivers(before: &Mask, after: &Mask) -> Mask {
    let mut sizes = before.map(|_| 0);
    visit_regions(before, Neighbors::SidesAndCorners, |region| {
        for &(x, y) in region {
            sizes.set(x, y, region.len());
        }
    });
    let total = before.count();
    let mut found = after.map(|_| false);
    visit_regions(after, Neighbors::SidesAndCorners, |region| {
        let (x, y) = region[0];
        let came_from = sizes.get(x, y);
        if region.len() * 200 < total && came_from > 4 * region.len() {
            for &(x, y) in region {
                found.set(x, y, true);
            }
        }
    });
    // a little more, to take their soft edges too
    near(&found, 4.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, Rgba};

    /// The numbers in these tests go from 0 to 200, a fourth of the image.
    ///
    /// A red square with a blue bar at its side, on green. The model kept the
    /// square and missed the bar.
    fn canvas() -> (RgbaImage, RgbImage) {
        let original = RgbImage::from_fn(800, 800, |x, y| match (x / 4, y / 4) {
            (50..100, 50..150) => Rgb([200, 40, 40]),
            (100..130, 50..150) => Rgb([40, 40, 200]),
            _ => Rgb([60, 200, 60]),
        });
        let cutout = RgbaImage::from_fn(800, 800, |x, y| {
            let [r, g, b] = original.get_pixel(x, y).0;
            let kept = (50..100).contains(&(x / 4)) && (50..150).contains(&(y / 4));
            // the finishing touches may change the hidden colors
            if kept {
                Rgba([r, g, b, 255])
            } else {
                Rgba([0; 4])
            }
        });
        (cutout, original)
    }

    fn at(image: &RgbaImage, x: u32, y: u32) -> Rgba<u8> {
        *image.get_pixel(x * 4, y * 4)
    }

    fn stroke(points: &[(f32, f32)], size: f32, keep: bool, follow_edges: bool) -> Stroke {
        let scale = SIZE as f32 / 200.0;
        Stroke {
            points: points
                .iter()
                .map(|&(x, y)| (x * scale, y * scale))
                .collect(),
            size: size * scale,
            keep,
            follow_edges,
        }
    }

    #[test]
    fn brings_back_exactly_what_was_painted() {
        let (cutout, original) = canvas();
        let canvas = Canvas::new(&cutout, &original);
        let correction = canvas.paint(None, &stroke(&[(115.0, 100.0)], 20.0, true, false));
        let fixed = correction.unwrap().apply(&cutout, &original);

        assert_eq!(at(&fixed, 115, 100).0, [40, 40, 200, 255]);
        assert_eq!(at(&fixed, 115, 120)[3], 0);
        assert_eq!(at(&fixed, 70, 100).0, [200, 40, 40, 255]);
    }

    #[test]
    fn a_careless_stroke_stops_at_the_edge() {
        let (cutout, original) = canvas();
        let canvas = Canvas::new(&cutout, &original);
        // goes 15 pixels beyond the bar
        let line = [(120.0, 65.0), (120.0, 135.0)];
        let correction = canvas
            .paint(None, &stroke(&line, 50.0, true, true))
            .unwrap();
        let fixed = correction.apply(&cutout, &original);

        assert_eq!(at(&fixed, 125, 100)[3], 255);
        assert_eq!(at(&fixed, 134, 100)[3], 0);
    }

    #[test]
    fn erasing_undoes_and_takes_the_slivers() {
        let (cutout, original) = canvas();
        let canvas = Canvas::new(&cutout, &original);
        let line = [(45.0, 55.3), (105.0, 55.3)]; // leaves almost nothing above
        let correction = canvas.paint(None, &stroke(&line, 10.0, false, false));
        let fixed = correction.unwrap().apply(&cutout, &original);

        assert_eq!(at(&fixed, 75, 50)[3], 0);
        assert_eq!(at(&fixed, 75, 100)[3], 255);
    }

    #[test]
    fn a_stroke_with_nothing_to_change_is_ignored() {
        let (cutout, original) = canvas();
        let canvas = Canvas::new(&cutout, &original);
        let inside = |keep| stroke(&[(75.0, 100.0)], 10.0, keep, false);

        assert!(canvas.paint(None, &inside(true)).is_none());
        let erased = canvas.paint(None, &inside(false)).unwrap();
        assert!(canvas.paint(Some(&erased), &inside(false)).is_none());
        assert!(canvas.paint(Some(&erased), &inside(true)).is_some());
    }

    #[test]
    fn survives_the_file() {
        let (cutout, original) = canvas();
        let canvas = Canvas::new(&cutout, &original);
        let correction = canvas.paint(None, &stroke(&[(115.0, 100.0)], 20.0, true, false));
        let correction = correction.unwrap();
        let copy = Correction::from_png(&correction.to_png().unwrap()).unwrap();

        assert_eq!(copy, correction);
        assert_eq!(copy.fixes, correction.fixes);
        assert!(Correction::from_png(b"not an image").is_err());
    }
}
