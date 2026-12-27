//! From the image the user chose to a clean cutout.

use anyhow::{Context, Result};
use image::imageops::{self, FilterType};
use image::{DynamicImage, RgbImage, RgbaImage};

use crate::background::{Method, find_subject};
use crate::cleanup::clean_cutout;
use crate::edge_colors::recover_edge_colors;
use crate::engine::Engine;
use crate::fringes::clean_fringes;
use crate::restore::{enlarge, reduce_noise};

/// The measures used by the cleanup assume an image between these sizes.
const MIN_SIZE: u32 = 1024;
const MAX_SIZE: u32 = 1536;

/// What to do with an image before making a sticker out of it.
pub struct Treatment {
    /// `None` keeps the background.
    pub method: Option<Method>,
    pub reduce_noise: bool,
    pub enlarge: bool,
    pub clean_colors: bool,
    pub keep_outline: bool,
}

/// Whether the image already comes without a background.
pub fn is_cutout(image: &RgbaImage) -> bool {
    let transparent = image.pixels().filter(|pixel| pixel[3] < 16).count();
    transparent * 50 > image.pixels().len() // more than 2%
}

/// Improves the image and removes its background.
pub fn treat(engine: &mut Engine, image: RgbaImage, treatment: &Treatment) -> Result<RgbaImage> {
    let mut image = DynamicImage::from(image).into_rgb8();
    if treatment.clean_colors {
        image = without_fringes(image);
    }
    if treatment.reduce_noise {
        image = reduce_noise(engine, &image).context("could not reduce the noise")?;
    }
    let too_small = image.width().max(image.height()) < MIN_SIZE;
    if treatment.enlarge && too_small {
        image = enlarge(engine, &image).context("could not enlarge the image")?;
    }
    image = to_working_size(image);
    if treatment.clean_colors && (treatment.enlarge || treatment.reduce_noise) {
        image = without_fringes(image); // the models sharpen what was left
    }

    let Some(method) = treatment.method else {
        return Ok(DynamicImage::from(image).into_rgba8());
    };
    let mask = find_subject(engine, &image, method).context("could not find the subject")?;
    let mut cutout = DynamicImage::from(image).into_rgba8();
    for (pixel, mask) in cutout.pixels_mut().zip(mask.pixels()) {
        pixel[3] = mask[0];
    }
    let cutout = clean_cutout(&cutout, !treatment.keep_outline)
        .context("there is nothing solid in the image")?;
    Ok(recover_edge_colors(&cutout))
}

fn without_fringes(image: RgbImage) -> RgbImage {
    let image = DynamicImage::from(image).into_rgba8();
    DynamicImage::from(clean_fringes(&image)).into_rgb8()
}

fn to_working_size(image: RgbImage) -> RgbImage {
    let (width, height) = image.dimensions();
    let longest = width.max(height);
    let target = longest.clamp(MIN_SIZE, MAX_SIZE);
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
        let size = |width, height| to_working_size(RgbImage::new(width, height)).dimensions();

        assert_eq!(size(512, 256), (1024, 512)); // too small
        assert_eq!(size(1200, 900), (1200, 900)); // just right
        assert_eq!(size(3072, 1536), (1536, 768)); // too large
    }
}
