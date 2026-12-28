//! Puts all the steps together: from a cutout to a finished sticker.

use image::RgbaImage;
use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::outline::{distance_for_outline, line, solid_shape};
use crate::paint::paint_behind;
use crate::prepare::{
    Bounds, DRAWING_SCALE, center_on_canvas, crop, premultiply, shrink_to_sticker, unpremultiply,
};
use crate::shadow::Shadow;
use crate::texture::Texture;

const MARGIN: u32 = 16; // free space around the outline, for the shadow

/// Which effects to draw. Widths are in sticker pixels, and 0 turns them off.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)] // what is missing in a saved file
pub struct Style {
    pub line: u32,
    pub line_color: Rgb,
    pub outline: u32,
    pub texture: Texture,
    #[serde(deserialize_with = "Shadow::read")]
    pub shadow: Shadow,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            line: 2,
            line_color: [0, 0, 0],
            outline: 14,
            texture: Texture::Plain,
            shadow: Shadow::Soft,
        }
    }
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
        let color = style.line_color.map(|channel| f32::from(channel) / 255.0);
        paint_behind(&mut drawing, color, &line(&solid, line_width));
    }
    if style.outline > 0 {
        let reach = line_width + style.texture.reach(outline_width);
        let distance = distance_for_outline(&solid, reach).map(|distance| distance - line_width);
        style
            .texture
            .paint_outline(&mut drawing, &distance, outline_width);
    }
    style.shadow.paint(&mut drawing, scale);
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
            shadow: Shadow::None,
            ..Style::default()
        };
        let sticker = draw(&red_square(), (0, 0, 49, 49), &style);

        assert_eq!(sticker.dimensions(), (512, 512));
        assert_eq!(sticker.get_pixel(16, 256).0, [255, 0, 0, 255]);
        assert_eq!(sticker.get_pixel(15, 256).0, [0, 0, 0, 0]);
    }

    #[test]
    fn the_line_has_the_chosen_color() {
        let style = Style {
            line: 4,
            line_color: [10, 120, 250],
            ..Style::default()
        };
        let sticker = draw(&red_square(), (0, 0, 49, 49), &style);
        assert_eq!(sticker.get_pixel(32, 256).0, [10, 120, 250, 255]);
    }

    #[test]
    fn effects_come_in_the_right_order() {
        let sticker = draw(&red_square(), (0, 0, 49, 49), &Style::default());

        // from the image outwards, in the middle of the left side
        assert_eq!(sticker.get_pixel(32, 256).0, [255, 0, 0, 255]);
        assert_eq!(sticker.get_pixel(31, 256).0, [0, 0, 0, 255]);
        assert_eq!(sticker.get_pixel(24, 256).0, [255, 255, 255, 255]);
        // below the outline there is only shadow: black and translucent
        let [r, g, b, a] = sticker.get_pixel(256, 500).0;
        assert_eq!([r, g, b], [0, 0, 0]);
        assert!(a > 0 && a < 255);
    }
}
