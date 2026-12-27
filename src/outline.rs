//! Shapes of the borders that go around the image.

use image::{Luma, Rgba32FImage, imageops};

use crate::distance::{Plane, distance_to};

/// How much the outline ignores small notches in the shape, in pixels.
const SMOOTHING: f32 = 5.0;
/// How far the line reaches under the image, to leave no gap between them.
const RIM: f32 = 2.5;

/// The solid part of the drawing: 1 where it is mostly opaque, 0 elsewhere.
pub fn solid_shape(drawing: &Rgba32FImage) -> Plane {
    Plane::from_fn(drawing.width(), drawing.height(), |x, y| {
        let alpha = drawing.get_pixel(x, y)[3];
        Luma([if alpha >= 0.5 { 1.0 } else { 0.0 }])
    })
}

/// A thin line that follows every detail of the shape, `width` pixels outwards.
///
/// Inside the shape only the rim is painted; otherwise the line would darken
/// the translucent parts of the image.
pub fn line(solid: &Plane, width: f32) -> Plane {
    let mut hollow = solid.clone();
    for pixel in hollow.pixels_mut() {
        pixel[0] = 1.0 - pixel[0];
    }
    let rim = grow(&hollow, RIM);

    let mut line = grow(solid, width);
    for (pixel, rim) in line.pixels_mut().zip(rim.pixels()) {
        pixel[0] = pixel[0].min(rim[0]);
    }
    line
}

/// A border of the given width, in pixels, that skips over narrow gaps.
pub fn outline(solid: &Plane, width: f32) -> Plane {
    let mut shape = imageops::blur(solid, SMOOTHING);
    // the blur also eats thin tips; put back what was solid from the start
    for (pixel, solid) in shape.pixels_mut().zip(solid.pixels()) {
        pixel[0] = pixel[0].max(solid[0]);
    }
    grow(&shape, width)
}

/// Extends the shape in every direction, with a soft edge.
fn grow(shape: &Plane, width: f32) -> Plane {
    let mut result = distance_to(shape, width.ceil() as u32 + 1);
    for pixel in result.pixels_mut() {
        pixel[0] = (width + 0.5 - pixel[0]).clamp(0.0, 1.0);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A solid square from 20 to 39 in a 60x60 plane.
    fn square() -> Plane {
        Plane::from_fn(60, 60, |x, y| {
            let inside = (20..40).contains(&x) && (20..40).contains(&y);
            Luma([if inside { 1.0 } else { 0.0 }])
        })
    }

    #[test]
    fn outline_has_the_requested_width() {
        let outline = outline(&square(), 6.0);

        assert_eq!(outline.get_pixel(15, 30)[0], 1.0); // 5 pixels away
        assert_eq!(outline.get_pixel(14, 30)[0], 0.5); // 6: the soft edge
        assert_eq!(outline.get_pixel(13, 30)[0], 0.0); // 7 pixels away
    }

    #[test]
    fn line_is_hollow() {
        let line = line(&square(), 4.0);

        assert_eq!(line.get_pixel(17, 30)[0], 1.0); // 3 pixels outside
        assert_eq!(line.get_pixel(20, 30)[0], 1.0); // the rim, under the image
        assert_eq!(line.get_pixel(30, 30)[0], 0.0); // the middle
        assert_eq!(line.get_pixel(14, 30)[0], 0.0); // 6 pixels outside
    }
}
