//! Finds the best animation that fits in the size WhatsApp accepts.

use image::RgbaImage;
use rayon::prelude::*;

use crate::timing::{Shot, resample};
use crate::webp::encode_animation;

/// Frames per second, from the smoothest to the lightest.
const RATES: [f64; 5] = [20.0, 15.0, 12.0, 10.0, 8.0];
/// Below this quality, fewer frames look better than worse ones.
const GOOD_QUALITY: usize = 50;
const BEST_QUALITY: usize = 90;
const WORST_QUALITY: usize = 5;
const QUALITY_STEP: usize = 5;

pub struct Fitted {
    pub file: Vec<u8>,
    pub quality: usize,
    pub frames: usize,
}

/// Encodes the animation with as many frames as fit at a good quality, and then
/// with the best quality that still fits. Each shot is a position in `images`.
///
/// Returns `None` if even the worst version is larger than `limit` bytes.
pub fn encode_to_fit(images: &[RgbaImage], shots: &[Shot], limit: usize) -> Option<Fitted> {
    let encode = |plan: &[Shot], quality: usize| {
        let frames: Vec<&RgbaImage> = plan.iter().map(|shot| &images[shot.frame]).collect();
        let durations: Vec<u32> = plan.iter().map(|shot| shot.duration).collect();
        let file = encode_animation(&frames, &durations, quality as f32)?;
        (file.len() <= limit).then_some(Fitted {
            file,
            quality,
            frames: frames.len(),
        })
    };

    let plans = plans(shots);
    let (lightest, smoother) = plans.split_last()?;
    let (plan, floor, first) = smoother
        .par_iter()
        .find_map_first(|plan| Some((plan, GOOD_QUALITY, encode(plan, GOOD_QUALITY)?)))
        .or_else(|| Some((lightest, WORST_QUALITY, encode(lightest, WORST_QUALITY)?)))?;

    let better: Vec<usize> = (floor + QUALITY_STEP..=BEST_QUALITY)
        .step_by(QUALITY_STEP)
        .collect();
    better
        .par_iter()
        .rev()
        .find_map_first(|&quality| encode(plan, quality))
        .or(Some(first))
}

/// The shots as they came, and then with fewer and fewer frames.
pub fn plans(shots: &[Shot]) -> Vec<Vec<Shot>> {
    let mut plans = vec![shots.to_vec()];
    for rate in RATES {
        let plan = resample(shots, rate);
        // an animation needs two frames
        if (2..plans[plans.len() - 1].len()).contains(&plan.len()) {
            plans.push(plan);
        }
    }
    plans
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// Images full of detail, which take a lot of space.
    fn busy_images(count: u32) -> Vec<RgbaImage> {
        let image = |seed| {
            RgbaImage::from_fn(96, 96, |x, y| {
                let value = (x * 31 + y * 17 + seed * 57) * (x + y + seed) % 251;
                Rgba([value as u8, (value / 2) as u8, 90, 255])
            })
        };
        (0..count).map(image).collect()
    }

    fn shots(count: usize) -> Vec<Shot> {
        let shot = |frame| Shot {
            frame,
            duration: 50,
        };
        (0..count).map(shot).collect()
    }

    #[test]
    fn plenty_of_room_means_best_quality() {
        let fitted = encode_to_fit(&busy_images(8), &shots(8), 10_000_000).unwrap();
        assert_eq!((fitted.quality, fitted.frames), (BEST_QUALITY, 8));
    }

    #[test]
    fn little_room_means_fewer_frames() {
        let images = busy_images(8);
        let full = encode_to_fit(&images, &shots(8), 10_000_000).unwrap();
        let limit = full.file.len() / 4;
        let fitted = encode_to_fit(&images, &shots(8), limit).unwrap();

        assert!(fitted.file.len() <= limit);
        assert!(fitted.frames < 8 || fitted.quality < BEST_QUALITY);
        assert!(encode_to_fit(&images, &shots(8), 100).is_none());
    }

    #[test]
    fn plans_never_become_a_still_image() {
        let long = [0, 1].map(|frame| Shot {
            frame,
            duration: 20,
        });
        assert!(plans(&long).iter().all(|plan| plan.len() == 2));
        let sizes: Vec<usize> = plans(&shots(20)).iter().map(Vec::len).collect();
        assert_eq!(sizes, [20, 15, 12, 10, 8]);
    }
}
