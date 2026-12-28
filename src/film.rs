//! Reads animations: GIF, animated WebP and animated PNG.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use anyhow::{Context, Result};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::{self, FilterType};
use image::{AnimationDecoder, Frames, ImageFormat, ImageReader, Rgb, RgbImage, RgbaImage};

use crate::language::tr;

const MAX_SIZE: u32 = 1024; // larger frames would only waste memory
const MAX_LENGTH: u32 = 60_000; // the rest of a longer file is ignored
const SAMPLE_SIZE: u32 = 64;
const SAME_FRAME: u8 = 3; // samples closer than this show the same thing

/// An image and how long it stays on the screen, in milliseconds.
pub struct Frame {
    pub image: RgbaImage,
    pub duration: u32,
    /// A tiny version, to compare frames quickly.
    pub sample: RgbImage,
}

pub struct Film {
    pub frames: Vec<Frame>,
}

impl Film {
    /// Reads an animation, or returns `None` if the file is a still image.
    pub fn open(path: &Path) -> Result<Option<Self>> {
        let Some(frames) = decode(path)? else {
            return Ok(None);
        };
        let mut film = Film { frames: Vec::new() };
        for frame in frames {
            let frame = frame.context(tr("the animation is damaged"))?;
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            let duration = numerator / denominator.max(1);
            film.add(frame.into_buffer(), duration);
            if film.length() >= MAX_LENGTH {
                break;
            }
        }
        Ok((film.frames.len() > 1).then_some(film))
    }

    /// Adds a frame, or makes the last one longer if nothing changed.
    fn add(&mut self, image: RgbaImage, duration: u32) {
        // many GIFs say 0 and expect the 100 ms that browsers use instead
        let duration = if duration > 10 { duration } else { 100 };
        let image = shrink(image);
        let sample = sample(&image);
        match self.frames.last_mut() {
            Some(last) if largest_difference(&last.sample, &sample) < SAME_FRAME => {
                last.duration += duration;
            }
            _ => self.frames.push(Frame {
                image,
                duration,
                sample,
            }),
        }
    }

    /// The total time, in milliseconds.
    pub fn length(&self) -> u32 {
        self.frames.iter().map(|frame| frame.duration).sum()
    }

    pub fn durations(&self) -> Vec<u32> {
        self.frames.iter().map(|frame| frame.duration).collect()
    }
}

/// The frames of an animated file, or `None` for any other image.
fn decode(path: &Path) -> Result<Option<Frames<'static>>> {
    let reader = ImageReader::new(BufReader::new(File::open(path)?)).with_guessed_format()?;
    let format = reader.format();
    let file = reader.into_inner();
    Ok(match format {
        Some(ImageFormat::Gif) => Some(GifDecoder::new(file)?.into_frames()),
        Some(ImageFormat::WebP) => {
            let decoder = WebPDecoder::new(file)?;
            decoder.has_animation().then(|| decoder.into_frames())
        }
        Some(ImageFormat::Png) => {
            let decoder = PngDecoder::new(file)?;
            if decoder.is_apng()? {
                Some(decoder.apng()?.into_frames())
            } else {
                None
            }
        }
        _ => None,
    })
}

fn shrink(image: RgbaImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    let longest = width.max(height);
    if longest <= MAX_SIZE {
        return image;
    }
    let resize = |side: u32| (side * MAX_SIZE / longest).max(1);
    imageops::resize(&image, resize(width), resize(height), FilterType::Lanczos3)
}

/// The image over gray, so that transparency also counts as a difference.
fn sample(image: &RgbaImage) -> RgbImage {
    let flat = RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        let alpha = a as f32 / 255.0;
        Rgb([r, g, b].map(|v| (v as f32 * alpha + 128.0 * (1.0 - alpha)).round() as u8))
    });
    imageops::thumbnail(&flat, SAMPLE_SIZE, SAMPLE_SIZE)
}

fn largest_difference(a: &RgbImage, b: &RgbImage) -> u8 {
    let differences = a.iter().zip(b.iter()).map(|(a, b)| a.abs_diff(*b));
    differences.max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn repeated_frames_become_one() {
        let color = |red| RgbaImage::from_pixel(80, 60, Rgba([red, 0, 0, 255]));
        let mut film = Film { frames: Vec::new() };
        film.add(color(10), 40);
        film.add(color(11), 50); // too little to notice
        film.add(color(200), 0); // no duration means 100

        assert_eq!(film.durations(), [90, 100]);
        assert_eq!(film.length(), 190);
    }
}
