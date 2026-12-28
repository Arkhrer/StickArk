//! Puts color behind what is already drawn.

use std::iter;

use image::{Rgba, Rgba32FImage};

use crate::grid::Grid;

pub type Color = [f32; 3];
pub const BLACK: Color = [0.0; 3];
pub const WHITE: Color = [1.0; 3];

/// Paints `color` behind the drawing. `opacity` says how much paint each pixel
/// gets, and it only shows where the drawing lets it through.
pub fn paint_behind(drawing: &mut Rgba32FImage, color: Color, opacity: &Grid<f32>) {
    paint(drawing, iter::repeat(color), opacity);
}

/// The same, with a color for each pixel.
pub fn paint_pattern_behind(drawing: &mut Rgba32FImage, colors: &Grid<Color>, opacity: &Grid<f32>) {
    paint(drawing, colors.values(), opacity);
}

fn paint(drawing: &mut Rgba32FImage, colors: impl Iterator<Item = Color>, opacity: &Grid<f32>) {
    let paints = colors.zip(opacity.values());
    for (pixel, ([red, green, blue], opacity)) in drawing.pixels_mut().zip(paints) {
        let Rgba([r, g, b, a]) = *pixel;
        let visible = opacity * (1.0 - a);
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

    #[test]
    fn paint_shows_only_through_transparency() {
        let mut drawing = Rgba32FImage::new(3, 1);
        drawing.put_pixel(0, 0, Rgba([0.0, 0.0, 0.0, 1.0])); // opaque black
        drawing.put_pixel(1, 0, Rgba([0.0, 0.0, 0.0, 0.5])); // half black
        paint_behind(&mut drawing, WHITE, &Grid::from_fn(3, 1, |_, _| 1.0));

        assert_eq!(drawing.get_pixel(0, 0).0, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(drawing.get_pixel(1, 0).0, [0.5, 0.5, 0.5, 1.0]);
        assert_eq!(drawing.get_pixel(2, 0).0, [1.0; 4]);
    }
}
