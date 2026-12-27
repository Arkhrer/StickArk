//! Shapes of the borders that go around the image.

use image::Rgba32FImage;

use crate::distance::distance_to;
use crate::grid::{Grid, Mask};

/// How much the outline ignores small notches in the shape, in pixels.
const SMOOTHING: f32 = 5.0;
/// How far the line reaches under the image, to leave no gap between them.
const RIM: f32 = 2.5;

/// The solid part of the drawing: where it is mostly opaque.
pub fn solid_shape(drawing: &Rgba32FImage) -> Mask {
    Mask::from_fn(drawing.width(), drawing.height(), |x, y| {
        drawing.get_pixel(x, y)[3] >= 0.5
    })
}

/// A thin line that follows every detail of the shape, `width` pixels outwards.
///
/// Inside the shape only the rim is painted; otherwise the line would darken
/// the translucent parts of the image.
pub fn line(solid: &Mask, width: f32) -> Grid<f32> {
    let hollow = solid.map(|inside| !inside);
    grow(solid, width).combine(&grow(&hollow, RIM), f32::min)
}

/// A border of the given width, in pixels, that skips over narrow gaps.
pub fn outline(solid: &Mask, width: f32) -> Grid<f32> {
    let blurred = solid.to_opacity().blur(SMOOTHING);
    // the blur also eats thin tips; put back what was solid from the start
    let shape = blurred.combine(solid, |opacity, inside| inside || opacity >= 0.5);
    grow(&shape, width)
}

/// Extends the shape in every direction, with a soft edge.
fn grow(shape: &Mask, width: f32) -> Grid<f32> {
    distance_to(shape, width.ceil() as u32 + 1)
        .map(|distance| (width + 0.5 - distance).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A solid square from 20 to 39 in a 60x60 mask.
    fn square() -> Mask {
        Mask::from_fn(60, 60, |x, y| {
            (20..40).contains(&x) && (20..40).contains(&y)
        })
    }

    #[test]
    fn outline_has_the_requested_width() {
        let outline = outline(&square(), 6.0);

        assert_eq!(outline.get(15, 30), 1.0); // 5 pixels away
        assert_eq!(outline.get(14, 30), 0.5); // 6: the soft edge
        assert_eq!(outline.get(13, 30), 0.0); // 7 pixels away
    }

    #[test]
    fn line_is_hollow() {
        let line = line(&square(), 4.0);

        assert_eq!(line.get(17, 30), 1.0); // 3 pixels outside
        assert_eq!(line.get(20, 30), 1.0); // the rim, under the image
        assert_eq!(line.get(30, 30), 0.0); // the middle
        assert_eq!(line.get(14, 30), 0.0); // 6 pixels outside
    }
}
