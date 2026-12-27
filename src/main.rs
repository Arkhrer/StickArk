use std::error::Error;

use image::RgbaImage;
use image::imageops::{self, FilterType};

const STICKER_SIZE: u32 = 512;
const PADDING: u32 = 32; // room for the outline, the line and the shadow
const USAGE: &str = "usage: stickark INPUT OUTPUT";

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or(USAGE)?;
    let output = args.next().ok_or(USAGE)?;

    let cutout = image::open(&input)?.into_rgba8();
    let sticker = center_on_canvas(&cutout);
    sticker.save(&output)?;

    println!("{}×{} -> {output}", cutout.width(), cutout.height());
    Ok(())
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
