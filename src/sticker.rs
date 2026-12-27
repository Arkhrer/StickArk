//! Puts all the steps together: from a cutout to a finished sticker.

use image::RgbaImage;

use crate::outline::{line, outline, solid_shape};
use crate::paint::{BLACK, WHITE, paint_behind};
use crate::prepare::{
    Bounds, DRAWING_SCALE, center_on_canvas, content_bounds, crop, premultiply, shrink_to_sticker,
    unpremultiply,
};
use crate::shadow::add_soft_shadow;

const MARGIN: u32 = 16; // free space around the outline, for the shadow

/// Which effects to draw. Widths are in sticker pixels, and 0 turns them off.
pub struct Style {
    pub line: u32,
    pub outline: u32,
    pub shadow: bool,
}

/// Draws the sticker, or returns `None` if the cutout is fully transparent.
pub fn make_sticker(cutout: &RgbaImage, style: &Style) -> Option<RgbaImage> {
    Some(draw(cutout, content_bounds(cutout)?, style))
}

/// Draws the sticker with a given framing. The frames of an animation must all
/// use the same, or the character would jump around.
pub fn draw(cutout: &RgbaImage, bounds: Bounds, style: &Style) -> RgbaImage {
    let cropped = crop(cutout, bounds);
    let padding = style.line + style.outline + MARGIN;
    let mut drawing = center_on_canvas(&premultiply(&cropped), padding);

    let scale = DRAWING_SCALE as f32;
    let line_width = style.line as f32 * scale;
    let outline_width = style.outline as f32 * scale;

    // from front to back: each layer goes behind everything painted before it
    let solid = solid_shape(&drawing);
    if style.line > 0 {
        paint_behind(&mut drawing, BLACK, &line(&solid, line_width));
    }
    if style.outline > 0 {
        let outline = outline(&solid, line_width + outline_width);
        paint_behind(&mut drawing, WHITE, &outline);
    }
    if style.shadow {
        add_soft_shadow(&mut drawing, scale);
    }
    unpremultiply(&shrink_to_sticker(&drawing))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn red_square() -> RgbaImage {
        RgbaImage::from_pixel(50, 50, Rgba([255, 0, 0, 255]))
    }

    #[test]
    fn without_effects_only_the_image_remains() {
        let style = Style {
            line: 0,
            outline: 0,
            shadow: false,
        };
        let sticker = make_sticker(&red_square(), &style).unwrap();

        assert_eq!(sticker.dimensions(), (512, 512));
        assert_eq!(sticker.get_pixel(16, 256).0, [255, 0, 0, 255]);
        assert_eq!(sticker.get_pixel(15, 256).0, [0, 0, 0, 0]);
    }

    #[test]
    fn effects_come_in_the_right_order() {
        let style = Style {
            line: 2,
            outline: 14,
            shadow: true,
        };
        let sticker = make_sticker(&red_square(), &style).unwrap();

        // from the image outwards, in the middle of the left side
        assert_eq!(sticker.get_pixel(32, 256).0, [255, 0, 0, 255]);
        assert_eq!(sticker.get_pixel(31, 256).0, [0, 0, 0, 255]);
        assert_eq!(sticker.get_pixel(24, 256).0, [255, 255, 255, 255]);
        // below the outline there is only shadow: black and translucent
        let [r, g, b, a] = sticker.get_pixel(256, 500).0;
        assert_eq!([r, g, b], [0, 0, 0]);
        assert!(a > 0 && a < 255);
    }

    #[test]
    fn transparent_image_makes_no_sticker() {
        let style = Style {
            line: 2,
            outline: 14,
            shadow: true,
        };
        assert!(make_sticker(&RgbaImage::new(10, 10), &style).is_none());
    }
}
