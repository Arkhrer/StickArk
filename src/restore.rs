//! Improves the quality of an image with AI models: less noise, more pixels.

use anyhow::Result;
use image::{Rgb, RgbImage};

use crate::engine::{Engine, LoadedModel};
use crate::language::tr;
use crate::models::{self, Model};

/// Images are processed in tiles, since a whole one may not fit in the memory
/// of the graphics card. The noise model needs multiples of 64.
const MAX_TILE: u32 = 512;
const TILE_STEP: u32 = 64;
/// Each tile sees a little of its neighbors, so that the seams do not show.
const OVERLAP: u32 = 32;

/// Removes grain and JPEG artifacts.
pub fn reduce_noise(engine: &mut Engine, images: &[RgbImage]) -> Result<Vec<RgbImage>> {
    restore_all(engine, tr("Reducing noise"), &models::SCUNET, 1, images)
}

/// Makes images four times larger, keeping the lines sharp.
pub fn enlarge(engine: &mut Engine, images: &[RgbImage]) -> Result<Vec<RgbImage>> {
    restore_all(engine, tr("Enlarging"), &models::REAL_ESRGAN, 4, images)
}

/// Passes every image through a model that makes them `scale` times larger.
fn restore_all(
    engine: &mut Engine,
    task: &str,
    model: &Model,
    scale: u32,
    images: &[RgbImage],
) -> Result<Vec<RgbImage>> {
    let mut restored = Vec::with_capacity(images.len());
    // the model is loaded for one tile size; neighbors that share it go together
    for group in images.chunk_by(|a, b| tile_sizes(a) == tile_sizes(b)) {
        let (width, height) = tile_sizes(&group[0]);
        let mut model = engine.load(model, [1, 3, height as usize, width as usize])?;
        for image in group {
            model.report(task, restored.len(), images.len())?;
            restored.push(restore(&mut model, scale, image)?);
        }
        model.report(task, restored.len(), images.len())?;
    }
    Ok(restored)
}

fn restore(model: &mut LoadedModel, scale: u32, image: &RgbImage) -> Result<RgbImage> {
    let (width, height) = image.dimensions();
    let (tile_width, tile_height) = tile_sizes(image);
    let (inner_width, inner_height) = (tile_width - 2 * OVERLAP, tile_height - 2 * OVERLAP);

    let corners: Vec<(u32, u32)> = (0..height)
        .step_by(inner_height as usize)
        .flat_map(|top| {
            (0..width)
                .step_by(inner_width as usize)
                .map(move |left| (left, top))
        })
        .collect();
    let tiles = corners
        .into_iter()
        .map(|corner| model.run(&cut_tile(image, corner, (tile_width, tile_height))))
        .collect::<Result<Vec<_>>>()?;

    // each pixel comes from the only tile that has it in its inner part
    let columns = width.div_ceil(inner_width);
    let row_length = tile_width * scale;
    let channel_length = row_length * tile_height * scale;
    Ok(RgbImage::from_fn(width * scale, height * scale, |x, y| {
        let (column, x) = split(x, inner_width * scale);
        let (row, y) = split(y, inner_height * scale);
        let tile = &tiles[(row * columns + column) as usize];
        let position = (y + OVERLAP * scale) * row_length + x + OVERLAP * scale;
        Rgb([0, 1, 2].map(|channel| {
            let value = tile[(channel * channel_length + position) as usize];
            (value * 255.0).round() as u8
        }))
    }))
}

fn tile_sizes(image: &RgbImage) -> (u32, u32) {
    (tile_size(image.width()), tile_size(image.height()))
}

/// The side of the tiles for an image side. It is divided into as few parts as
/// possible, all of the same size, so that no tile is mostly repeated pixels.
fn tile_size(side: u32) -> u32 {
    let parts = side.div_ceil(MAX_TILE - 2 * OVERLAP);
    (side.div_ceil(parts) + 2 * OVERLAP).next_multiple_of(TILE_STEP)
}

/// How many whole times `size` fits in `value`, and what is left.
fn split(value: u32, size: u32) -> (u32, u32) {
    (value / size, value % size)
}

/// The pixels of a tile, one channel after the other. `left` and `top` are the
/// corner of its inner part.
fn cut_tile(image: &RgbImage, (left, top): (u32, u32), (width, height): (u32, u32)) -> Vec<f32> {
    let mut values = Vec::with_capacity((3 * width * height) as usize);
    for channel in 0..3 {
        for y in 0..height {
            for x in 0..width {
                let x = mirror((left + x) as i32 - OVERLAP as i32, image.width());
                let y = mirror((top + y) as i32 - OVERLAP as i32, image.height());
                values.push(image.get_pixel(x, y)[channel] as f32 / 255.0);
            }
        }
    }
    values
}

/// Reflects positions outside the image back into it, as a mirror would.
fn mirror(position: i32, size: u32) -> u32 {
    let last = size as i32 - 1;
    if last == 0 {
        return 0;
    }
    let position = position.rem_euclid(2 * last);
    position.min(2 * last - position) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fit_the_image_and_the_model() {
        assert_eq!(tile_size(10), 128);
        assert_eq!(tile_size(300), 384);
        assert_eq!(tile_size(448), 512);
        assert_eq!(tile_size(498), 320); // two of 320 instead of two of 512
        assert!((1..5000).all(|side| tile_size(side) <= MAX_TILE));
    }

    #[test]
    fn mirror_stays_inside() {
        let mirrored: Vec<u32> = (-3..8).map(|position| mirror(position, 4)).collect();
        assert_eq!(mirrored, [3, 2, 1, 0, 1, 2, 3, 2, 1, 0, 1]);
        assert_eq!(mirror(-5, 1), 0);
    }

    #[test]
    fn tile_includes_the_neighbors() {
        // the red channel tells the column
        let image = RgbImage::from_fn(200, 100, |x, _| Rgb([x as u8, 0, 0]));
        let tile = cut_tile(&image, (64, 0), (128, 128));

        assert_eq!(tile.len(), 3 * 128 * 128);
        assert_eq!((tile[0] * 255.0).round(), 32.0); // 64 minus the overlap
        assert_eq!((tile[OVERLAP as usize] * 255.0).round(), 64.0);
    }
}
