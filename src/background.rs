//! Removes the background of an image with an AI model.

use anyhow::Result;
use image::imageops::{self, FilterType};
use image::{DynamicImage, GrayImage, Luma, RgbImage, RgbaImage};
use ort::session::Session;
use ort::value::Tensor;

use crate::models;

const MODEL_SIZE: u32 = 1024; // the model only takes squares of this size
/// The measures used by the cleanup assume an image between these sizes.
const WORKING_SIZES: std::ops::RangeInclusive<u32> = 1024..=1536;

/// The average and the spread of each color channel in the images the model
/// was trained with. It expects its input on the same scale.
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const SPREAD: [f32; 3] = [0.229, 0.224, 0.225];

/// Whether the image already comes without a background.
pub fn is_cutout(image: &RgbaImage) -> bool {
    let transparent = image.pixels().filter(|pixel| pixel[3] < 16).count();
    transparent * 50 > image.pixels().len() // more than 2%
}

/// Finds the subject of the image and makes the rest transparent.
pub fn remove_background(image: &RgbaImage) -> Result<RgbaImage> {
    let image = to_working_size(DynamicImage::from(image.clone()).into_rgb8());
    let mask = find_subject(&image)?;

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
fn find_subject(image: &RgbImage) -> Result<GrayImage> {
    let environment = ort::init().with_telemetry(false).build()?;
    let mut session = Session::builder(&environment)?.commit_from_file(models::BEN3.path()?)?;

    let side = MODEL_SIZE as usize;
    let input = Tensor::from_array(([1, 3, side, side], to_model_input(image)))?;
    let outputs = session.run(ort::inputs![input])?;
    let (_, values) = outputs[0].try_extract_tensor::<f32>()?;

    let mask = GrayImage::from_fn(MODEL_SIZE, MODEL_SIZE, |x, y| {
        let value = values[y as usize * side + x as usize];
        Luma([(value.clamp(0.0, 1.0) * 255.0) as u8])
    });
    let (width, height) = image.dimensions();
    Ok(imageops::resize(&mask, width, height, FilterType::Lanczos3))
}

/// The pixels as the model wants them: first all the reds, then all the
/// greens, then all the blues.
fn to_model_input(image: &RgbImage) -> Vec<f32> {
    let square = imageops::resize(image, MODEL_SIZE, MODEL_SIZE, FilterType::Lanczos3);
    let brightest = square.iter().copied().max().unwrap_or(0).max(1) as f32;

    (0..3)
        .flat_map(|channel| {
            square.pixels().map(move |pixel| {
                (pixel[channel] as f32 / brightest - MEAN[channel]) / SPREAD[channel]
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
        let input = to_model_input(&red);
        let side = (MODEL_SIZE * MODEL_SIZE) as usize;

        assert_eq!(input.len(), 3 * side);
        assert_eq!(input[0], (1.0 - MEAN[0]) / SPREAD[0]);
        assert_eq!(input[side], (0.0 - MEAN[1]) / SPREAD[1]);
    }
}
