use std::error::Error;

use image::RgbaImage;
use image::imageops::{self, FilterType};

const STICKER_SIZE: u32 = 512;
const PADDING: u32 = 32; // room for the outline, the line and the shadow
const MIN_ALPHA: u8 = 8; // anything fainter counts as empty
const USAGE: &str = "usage: stickark INPUT OUTPUT";

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or(USAGE)?;
    let output = args.next().ok_or(USAGE)?;

    let cutout = image::open(&input)?.into_rgba8();
    let cropped = crop_to_content(&cutout).ok_or("the image is completely transparent")?;
    let sticker = center_on_canvas(&cropped);
    sticker.save(&output)?;

    println!("{}×{} -> {output}", cutout.width(), cutout.height());
    Ok(())
}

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
fn crop_to_content(cutout: &RgbaImage) -> Option<RgbaImage> {
    let (left, top, right, bottom) = content_bounds(cutout)?;
    let (width, height) = (right - left + 1, bottom - top + 1);
    Some(imageops::crop_imm(cutout, left, top, width, height).to_image())
}

/// Scales the cutout to fit and places it in the middle of a transparent canvas.
fn center_on_canvas(cutout: &RgbaImage) -> RgbaImage {
    let (width, height) = cutout.dimensions();
    let scale = (STICKER_SIZE - 2 * PADDING) as f32 / width.max(height) as f32;
    let new_width = (width as f32 * scale).round() as u32;
    let new_height = (height as f32 * scale).round() as u32;

    let resized = imageops::resize(cutout, new_width, new_height, FilterType::Lanczos3);
    let mut canvas = RgbaImage::new(STICKER_SIZE, STICKER_SIZE);
    let x = (STICKER_SIZE - new_width) / 2;
    let y = (STICKER_SIZE - new_height) / 2;
    imageops::overlay(&mut canvas, &resized, x.into(), y.into());
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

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
}
