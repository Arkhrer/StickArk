//! Removes the background of an image with an AI model.

use anyhow::Result;
use clap::ValueEnum;
use image::imageops::{self, FilterType};
use image::{DynamicImage, GrayImage, Luma, RgbImage, RgbaImage};

use crate::engine::Engine;
use crate::models::{self, Model};

const MODEL_SIZE: u32 = 1024; // the model only takes squares of this size
/// The measures used by the cleanup assume an image between these sizes.
const WORKING_SIZES: std::ops::RangeInclusive<u32> = 1024..=1536;

/// The average of each color channel in the images the models were trained with.
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];

/// Which model finds the subject of the image.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Method {
    /// The three models vote; best result, but the slowest
    Vote,
    /// Good and fast
    Ben3,
    /// The most careful with fine details
    Birefnet,
    /// Made for anime
    Isnet,
}

/// A model that separates the subject, and how to talk to it.
struct Network {
    model: &'static Model,
    /// The spread of the color channels the model expects in its input.
    spread: [f32; 3],
    /// Turns what the model answers into opacities from 0 to 1.
    to_opacity: fn(&mut [f32]),
}

const BEN3: Network = Network {
    model: &models::BEN3,
    spread: [0.229, 0.224, 0.225],
    to_opacity: |values| values.iter_mut().for_each(|v| *v = v.clamp(0.0, 1.0)),
};

const BIREFNET: Network = Network {
    model: &models::BIREFNET,
    spread: [0.229, 0.224, 0.225],
    to_opacity: |values| {
        // the answer is a score without limits; the sigmoid squeezes it
        values
            .iter_mut()
            .for_each(|v| *v = 1.0 / (1.0 + (-*v).exp()));
        stretch(values);
    },
};

const ISNET: Network = Network {
    model: &models::ISNET,
    spread: [1.0, 1.0, 1.0],
    to_opacity: stretch,
};

impl Method {
    fn networks(self) -> &'static [Network] {
        match self {
            Method::Vote => &[BEN3, BIREFNET, ISNET],
            Method::Ben3 => &[BEN3],
            Method::Birefnet => &[BIREFNET],
            Method::Isnet => &[ISNET],
        }
    }
}

/// Whether the image already comes without a background.
pub fn is_cutout(image: &RgbaImage) -> bool {
    let transparent = image.pixels().filter(|pixel| pixel[3] < 16).count();
    transparent * 50 > image.pixels().len() // more than 2%
}

/// Finds the subject of the image and makes the rest transparent.
pub fn remove_background(
    engine: &mut Engine,
    image: &RgbaImage,
    method: Method,
) -> Result<RgbaImage> {
    let image = to_working_size(DynamicImage::from(image.clone()).into_rgb8());
    let masks = method
        .networks()
        .iter()
        .map(|network| find_subject(engine, &image, network))
        .collect::<Result<Vec<_>>>()?;
    let mask = majority(&masks);

    let mut cutout = DynamicImage::from(image).into_rgba8();
    for (pixel, mask) in cutout.pixels_mut().zip(mask.pixels()) {
        pixel[3] = mask[0];
    }
    Ok(cutout)
}

fn to_working_size(image: RgbImage) -> RgbImage {
    let (width, height) = image.dimensions();
    let longest = width.max(height);
    let target = longest.clamp(*WORKING_SIZES.start(), *WORKING_SIZES.end());
    if target == longest {
        return image;
    }
    let resize = |side: u32| ((side * target) as f32 / longest as f32).round().max(1.0) as u32;
    imageops::resize(&image, resize(width), resize(height), FilterType::Lanczos3)
}

/// A mask of the same size as the image: white on the subject.
fn find_subject(engine: &mut Engine, image: &RgbImage, network: &Network) -> Result<GrayImage> {
    let side = MODEL_SIZE as usize;
    let input = to_model_input(image, network.spread);
    let mut output = engine.run(network.model, [1, 3, side, side], &input)?;
    (network.to_opacity)(&mut output);

    let mask = GrayImage::from_fn(MODEL_SIZE, MODEL_SIZE, |x, y| {
        Luma([(output[y as usize * side + x as usize] * 255.0) as u8])
    });
    let (width, height) = image.dimensions();
    Ok(imageops::resize(&mask, width, height, FilterType::Lanczos3))
}

/// Makes the smallest value 0 and the largest 1.
fn stretch(values: &mut [f32]) {
    let smallest = values.iter().copied().fold(f32::INFINITY, f32::min);
    let largest = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let range = (largest - smallest).max(f32::EPSILON);
    for value in values {
        *value = (*value - smallest) / range;
    }
}

/// The middle value of each pixel. With three masks, it is what at least two
/// of them agree on, and unlike a vote it keeps the edges soft.
fn majority(masks: &[GrayImage]) -> GrayImage {
    let (width, height) = masks[0].dimensions();
    GrayImage::from_fn(width, height, |x, y| {
        let mut values: Vec<u8> = masks.iter().map(|mask| mask.get_pixel(x, y)[0]).collect();
        values.sort_unstable();
        Luma([values[values.len() / 2]])
    })
}

/// The pixels as the model wants them: first all the reds, then all the
/// greens, then all the blues.
fn to_model_input(image: &RgbImage, spread: [f32; 3]) -> Vec<f32> {
    let square = imageops::resize(image, MODEL_SIZE, MODEL_SIZE, FilterType::Lanczos3);
    let brightest = square.iter().copied().max().unwrap_or(0).max(1) as f32;

    (0..3)
        .flat_map(|channel| {
            square.pixels().map(move |pixel| {
                (pixel[channel] as f32 / brightest - MEAN[channel]) / spread[channel]
            })
        })
        .collect()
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

    #[test]
    fn model_input_is_split_by_channel() {
        let red = RgbImage::from_pixel(10, 10, image::Rgb([255, 0, 0]));
        let input = to_model_input(&red, [0.5, 0.25, 1.0]);
        let side = (MODEL_SIZE * MODEL_SIZE) as usize;

        assert_eq!(input.len(), 3 * side);
        assert_eq!(input[0], (1.0 - MEAN[0]) / 0.5);
        assert_eq!(input[side], (0.0 - MEAN[1]) / 0.25);
    }

    #[test]
    fn majority_overrules_a_single_mistake() {
        let mask = |values: [u8; 4]| GrayImage::from_vec(4, 1, values.to_vec()).unwrap();
        let result = majority(&[
            mask([255, 0, 255, 100]),
            mask([255, 0, 0, 140]),
            mask([0, 255, 255, 120]),
        ]);

        assert_eq!(result, mask([255, 0, 255, 120]));
    }

    #[test]
    fn stretch_uses_the_whole_range() {
        let mut values = [2.0, 3.0, 6.0];
        stretch(&mut values);
        assert_eq!(values, [0.0, 0.25, 1.0]);

        let mut flat = [0.7; 3]; // must not divide by zero
        stretch(&mut flat);
        assert_eq!(flat, [0.0; 3]);
    }
}
