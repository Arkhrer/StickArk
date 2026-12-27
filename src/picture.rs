//! From the image the user chose to a clean cutout.

use anyhow::{Context, Result};
use image::imageops::{self, FilterType};
use image::{DynamicImage, RgbImage, RgbaImage};

use crate::background::{Method, find_subjects};
use crate::cleanup::{OldOutline, clean_cutout};
use crate::edge_colors::recover_edge_colors;
use crate::engine::Engine;
use crate::fringes::clean_fringes;
use crate::restore::{enlarge, reduce_noise};

/// The measures used by the cleanup assume an image between these sizes.
const MIN_SIZE: u32 = 1024;
/// The best size for a still image.
pub const STILL_SIZE: u32 = 1536;
/// Animations use less, since every frame takes time and memory.
pub const FRAME_SIZE: u32 = 1024;

/// What to do with an image before making a sticker out of it.
pub struct Treatment {
    /// `None` keeps the background.
    pub method: Option<Method>,
    pub reduce_noise: bool,
    pub enlarge: bool,
    pub clean_colors: bool,
}

/// Whether the image already comes without a background.
pub fn is_cutout(image: &RgbaImage) -> bool {
    let transparent = image.pixels().filter(|pixel| pixel[3] < 16).count();
    transparent * 50 > image.pixels().len() // more than 2%
}

/// Improves the images and makes their background transparent.
///
/// Working on many at once is much faster than one by one, because each model
/// is loaded only once. The edges come out rough; see `finish_cutout`.
pub fn cut_out(
    engine: &mut Engine,
    images: Vec<RgbaImage>,
    treatment: &Treatment,
    max_size: u32,
) -> Result<Vec<RgbaImage>> {
    let mut images: Vec<RgbImage> = images
        .into_iter()
        .map(|image| DynamicImage::from(image).into_rgb8())
        .collect();
    if treatment.clean_colors {
        images = images.into_iter().map(without_fringes).collect();
    }
    if treatment.reduce_noise {
        images = reduce_noise(engine, &images).context("could not reduce the noise")?;
    }
    if treatment.enlarge {
        images = enlarge_small(engine, images).context("could not enlarge the image")?;
    }
    images = images
        .into_iter()
        .map(|image| to_working_size(image, max_size))
        .collect();
    if treatment.clean_colors && (treatment.enlarge || treatment.reduce_noise) {
        // the models sharpen what was left
        images = images.into_iter().map(without_fringes).collect();
    }

    let Some(method) = treatment.method else {
        return Ok(images.into_iter().map(to_rgba).collect());
    };
    let masks = find_subjects(engine, &images, method).context("could not find the subject")?;
    let cutouts = images.into_iter().zip(masks).map(|(image, mask)| {
        let mut cutout = to_rgba(image);
        for (pixel, mask) in cutout.pixels_mut().zip(mask.pixels()) {
            pixel[3] = mask[0];
        }
        cutout
    });
    Ok(cutouts.collect())
}

/// Fixes the edges of what `cut_out` returns, or `None` if nothing was left.
pub fn finish_cutout(cutout: &RgbaImage, old_outline: OldOutline) -> Option<RgbaImage> {
    clean_cutout(cutout, old_outline).map(|cutout| recover_edge_colors(&cutout))
}

fn enlarge_small(engine: &mut Engine, mut images: Vec<RgbImage>) -> Result<Vec<RgbImage>> {
    let is_small = |image: &RgbImage| image.width().max(image.height()) < MIN_SIZE;
    let small: Vec<RgbImage> = images
        .iter()
        .filter(|image| is_small(image))
        .cloned()
        .collect();
    let mut enlarged = enlarge(engine, &small)?.into_iter();
    for image in &mut images {
        if is_small(image) {
            *image = enlarged.next().context("an image is missing")?;
        }
    }
    Ok(images)
}

fn to_rgba(image: RgbImage) -> RgbaImage {
    DynamicImage::from(image).into_rgba8()
}

fn without_fringes(image: RgbImage) -> RgbImage {
    DynamicImage::from(clean_fringes(&to_rgba(image))).into_rgb8()
}

fn to_working_size(image: RgbImage, max_size: u32) -> RgbImage {
    let (width, height) = image.dimensions();
    let longest = width.max(height);
    let target = longest.clamp(MIN_SIZE, max_size);
    if target == longest {
        return image;
    }
    let resize = |side: u32| ((side * target) as f32 / longest as f32).round().max(1.0) as u32;
    imageops::resize(&image, resize(width), resize(height), FilterType::Lanczos3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn recognizes_a_cutout() {
        let photo = RgbaImage::from_pixel(100, 100, Rgba([10, 20, 30, 255]));
        let mut cutout = photo.clone();
        for y in 0..100 {
            (0..10).for_each(|x| cutout.put_pixel(x, y, Rgba([0; 4])));
        }

        assert!(!is_cutout(&photo));
        assert!(is_cutout(&cutout));
    }

    #[test]
    fn working_size_keeps_the_proportion() {
        let size = |width, height| {
            let image = RgbImage::new(width, height);
            to_working_size(image, 1536).dimensions()
        };

        assert_eq!(size(512, 256), (1024, 512)); // too small
        assert_eq!(size(1200, 900), (1200, 900)); // just right
        assert_eq!(size(3072, 1536), (1536, 768)); // too large
    }
}
