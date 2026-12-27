//! Draws the white border that makes the image look like a sticker.

use image::{Luma, Rgba, Rgba32FImage, imageops};

use crate::distance::{Plane, distance_to};

/// How much the outline ignores small notches in the shape, in pixels.
const SMOOTHING: f32 = 5.0;

/// Puts a white outline of the given width, in pixels, behind the sticker.
pub fn add_outline(sticker: &mut Rgba32FImage, width: f32) {
    let shape = smooth_shape(sticker);
    let distance = distance_to(&shape, width.ceil() as u32 + 1);

    for (pixel, distance) in sticker.pixels_mut().zip(distance.pixels()) {
        // 1 inside the outline, 0 outside, and in between on the very edge
        let outline = (width + 0.5 - distance[0]).clamp(0.0, 1.0);
        // white only shows where the image lets it through
        let visible = outline * (1.0 - pixel[3]);
        *pixel = Rgba(pixel.0.map(|channel| channel + visible));
    }
}

/// The solid part of the sticker, with narrow gaps filled in.
fn smooth_shape(sticker: &Rgba32FImage) -> Plane {
    let solid = Plane::from_fn(sticker.width(), sticker.height(), |x, y| {
        let alpha = sticker.get_pixel(x, y)[3];
        Luma([if alpha >= 0.5 { 1.0 } else { 0.0 }])
    });
    let mut shape = imageops::blur(&solid, SMOOTHING);
    // the blur also eats thin tips; put back what was solid from the start
    for (pixel, solid) in shape.pixels_mut().zip(solid.pixels()) {
        pixel[0] = pixel[0].max(solid[0]);
    }
    shape
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_has_the_requested_width() {
        // an opaque black square from 20 to 39
        let mut sticker = Rgba32FImage::from_fn(60, 60, |x, y| {
            let inside = (20..40).contains(&x) && (20..40).contains(&y);
            Rgba([0.0, 0.0, 0.0, if inside { 1.0 } else { 0.0 }])
        });
        add_outline(&mut sticker, 6.0);

        assert_eq!(sticker.get_pixel(30, 30).0, [0.0, 0.0, 0.0, 1.0]); // untouched
        assert_eq!(sticker.get_pixel(15, 30).0, [1.0; 4]); // 5 pixels away
        assert_eq!(sticker.get_pixel(14, 30).0, [0.5; 4]); // 6: the soft edge
        assert_eq!(sticker.get_pixel(13, 30).0, [0.0; 4]); // 7 pixels away
    }
}
