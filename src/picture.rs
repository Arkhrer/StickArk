//! From the image the user chose to a clean cutout.

use anyhow::{Context, Result};
use image::imageops::{self, FilterType};
use image::{DynamicImage, GrayImage, Pixel, Rgb, RgbImage, RgbaImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::background::{Method, find_subjects};
use crate::cleanup::{OldOutline, clean_cutout};
use crate::edge_colors::recover_edge_colors;
use crate::engine::Engine;
use crate::fringes::clean_fringes;
use crate::language::tr;
use crate::restore::{enlarge, reduce_noise};

/// The measures used by the cleanup assume an image between these sizes.
const MIN_SIZE: u32 = 1024;
/// The best size for a still image.
pub const STILL_SIZE: u32 = 1536;
/// Animations use less, since every frame takes time and memory.
pub const FRAME_SIZE: u32 = 1024;

/// What to do with an image before making a sticker out of it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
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

impl Default for Treatment {
    fn default() -> Self {
        Self {
            method: Some(Method::Ben3),
            reduce_noise: false,
            enlarge: true,
            clean_colors: false,
        }
    }
}

impl Treatment {
    /// Whether an image that is already a cutout needs the AI models.
    pub fn improves(&self, cutout: &RgbaImage) -> bool {
        self.reduce_noise || (self.enlarge && is_small(cutout.dimensions()))
    }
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
    let images = images
        .into_iter()
        .map(|image| DynamicImage::from(image).into_rgb8())
        .collect();
    let mut images = improve(engine, images, treatment, max_size)?;
    if treatment.clean_colors && (treatment.enlarge || treatment.reduce_noise) {
        // the models sharpen what was left
        images = images.into_iter().map(without_fringes).collect();
    }

    let Some(method) = treatment.method else {
        return Ok(images.into_iter().map(to_rgba).collect());
    };
    let masks = find_subjects(engine, &images, method).context(tr("could not find the subject"))?;
    Ok(images.into_iter().zip(&masks).map(with_alpha).collect())
}

/// Improves images that came without a background, and leaves it that way.
pub fn improve_cutouts(
    engine: &mut Engine,
    cutouts: &[RgbaImage],
    treatment: &Treatment,
    max_size: u32,
) -> Result<Vec<RgbaImage>> {
    let colors = cutouts.par_iter().map(spread_colors).collect();
    let colors = improve(engine, colors, treatment, max_size)?;

    // the same model also enlarges the transparency, or the edges would be
    // blurred next to such sharp colors
    let mut alphas: Vec<RgbImage> = cutouts.iter().map(alpha_as_gray).collect();
    if treatment.enlarge {
        alphas = enlarge_small(engine, alphas).context(tr("could not enlarge the image"))?;
    }
    let pairs = colors.into_iter().zip(alphas);
    Ok(pairs
        .map(|(colors, alpha)| {
            let alpha = DynamicImage::from(alpha).into_luma8();
            let (width, height) = colors.dimensions();
            let alpha = imageops::resize(&alpha, width, height, FilterType::Lanczos3);
            with_alpha((colors, &alpha))
        })
        .collect())
}

/// Everything that can be done before knowing where the subject is.
fn improve(
    engine: &mut Engine,
    mut images: Vec<RgbImage>,
    treatment: &Treatment,
    max_size: u32,
) -> Result<Vec<RgbImage>> {
    if treatment.clean_colors {
        images = images.into_iter().map(without_fringes).collect();
    }
    if treatment.reduce_noise {
        images = reduce_noise(engine, &images).context(tr("could not reduce the noise"))?;
    }
    if treatment.enlarge {
        images = enlarge_small(engine, images).context(tr("could not enlarge the image"))?;
    }
    Ok(images
        .into_iter()
        .map(|image| to_working_size(image, max_size))
        .collect())
}

/// Continues the colors of a cutout into its transparent part, whose own color,
/// almost always black, would leak into the edges when enlarging.
fn spread_colors(cutout: &RgbaImage) -> RgbImage {
    let spread = recover_edge_colors(cutout);
    RgbImage::from_fn(cutout.width(), cutout.height(), |x, y| {
        let original = cutout.get_pixel(x, y);
        let source = if original[3] < 128 {
            spread.get_pixel(x, y)
        } else {
            original
        };
        source.to_rgb()
    })
}

fn alpha_as_gray(image: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        Rgb([image.get_pixel(x, y)[3]; 3])
    })
}

fn with_alpha((image, alpha): (RgbImage, &GrayImage)) -> RgbaImage {
    let mut result = to_rgba(image);
    for (pixel, alpha) in result.pixels_mut().zip(alpha.pixels()) {
        pixel[3] = alpha[0];
    }
    result
}

fn is_small((width, height): (u32, u32)) -> bool {
    width.max(height) < MIN_SIZE
}

/// Fixes the edges of what `cut_out` returns, or `None` if nothing was left.
///
/// See `clean_cutout` for the `smallest_piece`.
pub fn finish_cutout(
    cutout: &RgbaImage,
    old_outline: OldOutline,
    smallest_piece: f32,
) -> Option<RgbaImage> {
    let clean = clean_cutout(cutout, old_outline, smallest_piece)?;
    Some(recover_edge_colors(&clean))
}

fn enlarge_small(engine: &mut Engine, mut images: Vec<RgbImage>) -> Result<Vec<RgbImage>> {
    let small: Vec<RgbImage> = images
        .iter()
        .filter(|image| is_small(image.dimensions()))
        .cloned()
        .collect();
    let mut enlarged = enlarge(engine, &small)?.into_iter();
    for image in &mut images {
        if is_small(image.dimensions()) {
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

    #[test]
    fn spread_colors_covers_the_transparent_part() {
        let mut cutout = RgbaImage::new(64, 64); // transparent black
        for y in 16..48 {
            for x in 16..48 {
                cutout.put_pixel(x, y, Rgba([200, 40, 90, 255]));
            }
        }
        let colors = spread_colors(&cutout);
        assert_eq!(colors.get_pixel(30, 30).0, [200, 40, 90]);
        assert!(colors.get_pixel(14, 30)[0] > 150);
    }
}
