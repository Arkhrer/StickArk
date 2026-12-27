//! Puts color behind what is already drawn.

use image::{Rgba, Rgba32FImage};

use crate::distance::Plane;

pub type Color = [f32; 3];
pub const BLACK: Color = [0.0; 3];
pub const WHITE: Color = [1.0; 3];

/// Paints `color` behind the drawing. `opacity` says how much paint each pixel
/// gets, and it only shows where the drawing lets it through.
pub fn paint_behind(drawing: &mut Rgba32FImage, color: Color, opacity: &Plane) {
    let [red, green, blue] = color;
    for (pixel, opacity) in drawing.pixels_mut().zip(opacity.pixels()) {
        let Rgba([r, g, b, a]) = *pixel;
        let visible = opacity[0] * (1.0 - a);
        *pixel = Rgba([
            r + red * visible,
            g + green * visible,
            b + blue * visible,
            a + visible,
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    #[test]
    fn paint_shows_only_through_transparency() {
        let mut drawing = Rgba32FImage::new(3, 1);
        drawing.put_pixel(0, 0, Rgba([0.0, 0.0, 0.0, 1.0])); // opaque black
        drawing.put_pixel(1, 0, Rgba([0.0, 0.0, 0.0, 0.5])); // half black
        paint_behind(&mut drawing, WHITE, &Plane::from_pixel(3, 1, Luma([1.0])));

        assert_eq!(drawing.get_pixel(0, 0).0, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(drawing.get_pixel(1, 0).0, [0.5, 0.5, 0.5, 1.0]);
        assert_eq!(drawing.get_pixel(2, 0).0, [1.0; 4]);
    }
}
