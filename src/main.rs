mod distance;
mod outline;
mod paint;
mod prepare;

use std::error::Error;

use outline::{outline, solid_shape};
use paint::{WHITE, paint_behind};
use prepare::{
    DRAWING_SCALE, center_on_canvas, crop_to_content, premultiply, shrink_to_sticker, unpremultiply,
};

const OUTLINE_WIDTH: u32 = 14;
const MARGIN: u32 = 16; // free space between the outline and the border of the sticker
const USAGE: &str = "usage: stickark INPUT OUTPUT";

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or(USAGE)?;
    let output = args.next().ok_or(USAGE)?;

    let cutout = image::open(&input)?.into_rgba8();
    let cropped = crop_to_content(&cutout).ok_or("the image is completely transparent")?;

    let mut drawing = center_on_canvas(&premultiply(&cropped), OUTLINE_WIDTH + MARGIN);
    let solid = solid_shape(&drawing);
    let outline = outline(&solid, (OUTLINE_WIDTH * DRAWING_SCALE) as f32);
    paint_behind(&mut drawing, WHITE, &outline);

    unpremultiply(&shrink_to_sticker(&drawing)).save(&output)?;

    println!("{}×{} -> {output}", cutout.width(), cutout.height());
    Ok(())
}
