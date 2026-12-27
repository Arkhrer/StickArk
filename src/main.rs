mod distance;
mod outline;
mod paint;
mod prepare;
mod shadow;

use std::error::Error;

use outline::{line, outline, solid_shape};
use paint::{BLACK, WHITE, paint_behind};
use prepare::{
    DRAWING_SCALE, center_on_canvas, crop_to_content, premultiply, shrink_to_sticker, unpremultiply,
};
use shadow::add_soft_shadow;

const LINE_WIDTH: u32 = 2;
const OUTLINE_WIDTH: u32 = 14;
const MARGIN: u32 = 16; // free space around the outline, for the shadow
const USAGE: &str = "usage: stickark INPUT OUTPUT";

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or(USAGE)?;
    let output = args.next().ok_or(USAGE)?;

    let cutout = image::open(&input)?.into_rgba8();
    let cropped = crop_to_content(&cutout).ok_or("the image is completely transparent")?;

    let mut drawing = center_on_canvas(&premultiply(&cropped), LINE_WIDTH + OUTLINE_WIDTH + MARGIN);
    let line_width = (LINE_WIDTH * DRAWING_SCALE) as f32;
    let outline_width = (OUTLINE_WIDTH * DRAWING_SCALE) as f32;

    // from front to back: each layer goes behind everything painted before it
    let solid = solid_shape(&drawing);
    paint_behind(&mut drawing, BLACK, &line(&solid, line_width));
    let outline = outline(&solid, line_width + outline_width);
    paint_behind(&mut drawing, WHITE, &outline);
    add_soft_shadow(&mut drawing, DRAWING_SCALE as f32);

    unpremultiply(&shrink_to_sticker(&drawing)).save(&output)?;

    println!("{}×{} -> {output}", cutout.width(), cutout.height());
    Ok(())
}
