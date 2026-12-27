mod prepare;

use std::error::Error;

use prepare::{center_on_canvas, crop_to_content, premultiply, unpremultiply};

const USAGE: &str = "usage: stickark INPUT OUTPUT";

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or(USAGE)?;
    let output = args.next().ok_or(USAGE)?;

    let cutout = image::open(&input)?.into_rgba8();
    let cropped = crop_to_content(&cutout).ok_or("the image is completely transparent")?;
    let sticker = center_on_canvas(&premultiply(&cropped));
    unpremultiply(&sticker).save(&output)?;

    println!("{}×{} -> {output}", cutout.width(), cutout.height());
    Ok(())
}
