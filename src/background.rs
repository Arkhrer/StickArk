//! Finds the subject of an image with AI models.

use anyhow::Result;
use clap::ValueEnum;
use image::imageops::{self, FilterType};
use image::{GrayImage, Luma, RgbImage};
use serde::{Deserialize, Serialize};

use crate::engine::Engine;
use crate::language::tr;
use crate::models::{self, Model};

const MODEL_SIZE: u32 = 1024; // the model only takes squares of this size
/// The average of each color channel in the images the models were trained with.
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];

/// Which model finds the subject of the image.
///
/// The names in the saved files change when a model is replaced: the cache then
/// makes those cutouts again, and `alias` still understands the old sessions.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, ValueEnum)]
pub enum Method {
    /// Good and fast
    Ben3,
    /// The most precise, but heavier
    #[serde(rename = "BirefnetV2", alias = "Birefnet")]
    Birefnet,
    /// Made for anime
    Isnet,
    /// The three vote; best result, but the slowest and the largest download
    Vote,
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

/// For each image, a mask of the same size: white on the subject.
pub fn find_subjects(
    engine: &mut Engine,
    images: &[RgbImage],
    method: Method,
) -> Result<Vec<GrayImage>> {
    // one model goes through all the images before the next one is loaded
    let answers = method
        .networks()
        .iter()
        .map(|network| ask(engine, images, network))
        .collect::<Result<Vec<_>>>()?;

    Ok((0..images.len())
        .map(|index| {
            let masks: Vec<&GrayImage> = answers.iter().map(|masks| &masks[index]).collect();
            majority(&masks)
        })
        .collect())
}

/// The masks of a single model.
fn ask(engine: &mut Engine, images: &[RgbImage], network: &Network) -> Result<Vec<GrayImage>> {
    let side = MODEL_SIZE as usize;
    let mut model = engine.load(network.model, [1, 3, side, side])?;
    let mut masks = Vec::with_capacity(images.len());
    for image in images {
        model.report(tr("Finding the subject"), masks.len(), images.len())?;
        let mut output = model.run(&to_model_input(image, network.spread))?;
        (network.to_opacity)(&mut output);

        let mask = GrayImage::from_fn(MODEL_SIZE, MODEL_SIZE, |x, y| {
            Luma([(output[y as usize * side + x as usize] * 255.0) as u8])
        });
        let (width, height) = image.dimensions();
        masks.push(imageops::resize(&mask, width, height, FilterType::Lanczos3));
    }
    model.report(tr("Finding the subject"), masks.len(), images.len())?;
    Ok(masks)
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
fn majority(masks: &[&GrayImage]) -> GrayImage {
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

    #[test]
    fn old_names_still_open() {
        let read = |name| serde_json::from_str::<Method>(name).unwrap();
        assert_eq!(read(r#""Birefnet""#), Method::Birefnet);
        assert_eq!(read(r#""BirefnetV2""#), Method::Birefnet);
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
            &mask([255, 0, 255, 100]),
            &mask([255, 0, 0, 140]),
            &mask([0, 255, 255, 120]),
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
