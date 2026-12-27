//! Turns a cutout into a layer ready to receive the effects.

use image::imageops::{self, FilterType};
use image::{Rgba, Rgba32FImage, RgbaImage};

/// Everything is drawn at twice the final size, so that shrinking smooths the edges.
pub const DRAWING_SCALE: u32 = 2;
const STICKER_SIZE: u32 = 512;
const CANVAS_SIZE: u32 = STICKER_SIZE * DRAWING_SCALE;
const MIN_ALPHA: u8 = 8; // anything fainter counts as empty

/// Finds the corners of the visible area, or `None` if everything is transparent.
fn content_bounds(cutout: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let mut bounds = None;
    for (x, y, pixel) in cutout.enumerate_pixels() {
        if pixel[3] > MIN_ALPHA {
            bounds = match bounds {
                None => Some((x, y, x, y)),
                Some((left, top, right, bottom)) => {
                    Some((left.min(x), top.min(y), right.max(x), bottom.max(y)))
                }
            };
        }
    }
    bounds
}

/// Cuts off the empty borders around the content.
pub fn crop_to_content(cutout: &RgbaImage) -> Option<RgbaImage> {
    let (left, top, right, bottom) = content_bounds(cutout)?;
    let (width, height) = (right - left + 1, bottom - top + 1);
    Some(imageops::crop_imm(cutout, left, top, width, height).to_image())
}

/// Converts to 0.0..=1.0 and multiplies each color by its alpha, so that the
/// color hidden in transparent pixels weighs nothing when pixels are mixed.
pub fn premultiply(image: &RgbaImage) -> Rgba32FImage {
    Rgba32FImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0.map(|v| v as f32 / 255.0);
        Rgba([r * a, g * a, b * a, a])
    })
}

/// Undoes `premultiply` and goes back to 8 bits per channel.
pub fn unpremultiply(image: &Rgba32FImage) -> RgbaImage {
    RgbaImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        let divisor = a.max(1e-6); // never divide by zero
        let color = [r / divisor, g / divisor, b / divisor, a];
        Rgba(color.map(|v| (v * 255.0).round() as u8))
    })
}

/// Scales the cutout to fit and places it in the middle of a transparent canvas,
/// leaving `padding` sticker pixels free on every side.
pub fn center_on_canvas(cutout: &Rgba32FImage, padding: u32) -> Rgba32FImage {
    let (width, height) = cutout.dimensions();
    let available = CANVAS_SIZE - 2 * padding * DRAWING_SCALE;
    let scale = available as f32 / width.max(height) as f32;
    let new_width = ((width as f32 * scale).round() as u32).max(1);
    let new_height = ((height as f32 * scale).round() as u32).max(1);

    let resized = imageops::resize(cutout, new_width, new_height, FilterType::Lanczos3);
    let mut canvas = Rgba32FImage::new(CANVAS_SIZE, CANVAS_SIZE);
    let x = (CANVAS_SIZE - new_width) / 2;
    let y = (CANVAS_SIZE - new_height) / 2;
    imageops::replace(&mut canvas, &resized, x.into(), y.into());
    canvas
}

/// Shrinks the drawing to the final sticker size: each pixel becomes the
/// average of the block it came from.
///
/// `imageops::thumbnail` would do this, but its rounding is meant for integers
/// and adds 0.5 to every decimal value.
pub fn shrink_to_sticker(drawing: &Rgba32FImage) -> Rgba32FImage {
    let block_size = (DRAWING_SCALE * DRAWING_SCALE) as f32;
    let mut sticker = Rgba32FImage::new(STICKER_SIZE, STICKER_SIZE);
    for (x, y, pixel) in drawing.enumerate_pixels() {
        let target = sticker.get_pixel_mut(x / DRAWING_SCALE, y / DRAWING_SCALE);
        for (sum, channel) in target.0.iter_mut().zip(pixel.0) {
            *sum += channel / block_size;
        }
    }
    sticker
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crops_to_the_visible_pixels() {
        let mut cutout = RgbaImage::new(10, 10);
        cutout.put_pixel(2, 3, Rgba([255, 0, 0, 255]));
        cutout.put_pixel(6, 4, Rgba([255, 0, 0, 255]));

        assert_eq!(content_bounds(&cutout), Some((2, 3, 6, 4)));
        assert_eq!(crop_to_content(&cutout).unwrap().dimensions(), (5, 2));
    }

    #[test]
    fn transparent_image_has_no_content() {
        assert_eq!(content_bounds(&RgbaImage::new(4, 4)), None);
    }

    #[test]
    fn hidden_colors_do_not_leak() {
        // left half: opaque red; right half: transparent, with green hidden in it
        let cutout = RgbaImage::from_fn(8, 8, |x, _| {
            if x < 4 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 255, 0, 0])
            }
        });
        let sticker = unpremultiply(&center_on_canvas(&premultiply(&cutout), 32));

        assert!(sticker.pixels().all(|pixel| pixel[1] == 0));
    }
}
