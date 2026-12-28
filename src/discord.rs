//! Turns finished stickers into the files that Discord accepts.
//!
//! Discord wants smaller images than WhatsApp and does not read WebP, so
//! everything becomes PNG, which can also be animated there. A GIF would not do:
//! its pixels are either opaque or transparent, and the shadow needs more.

use std::collections::HashSet;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::codecs::webp::WebPDecoder;
use image::imageops::{self, FilterType};
use image::{AnimationDecoder, ImageFormat, RgbaImage};
use rayon::prelude::*;

use crate::apng::{choose_palette, encode_animation};
use crate::fit::plans;
use crate::language::{tr, tr_with};
use crate::pack::{FinishedSticker, file_name};
use crate::prepare::{premultiply, unpremultiply};
use crate::timing::{Shot, cut, marks};

/// The width and the height of a sticker, in pixels.
const SIZE: u32 = 320;
/// The limit is 512 KiB, a little more than this.
const MAX_BYTES: usize = 512_000;
/// Discord refuses animations longer than this, in milliseconds.
const LONGEST: u32 = 5_000;
/// How many colors an animation may have. With 64 it is still hard to see the
/// difference, so fewer colors come before fewer frames.
const GOOD_COLORS: [usize; 5] = [256, 192, 128, 96, 64];
/// For when even the fewest frames do not fit.
const LAST_COLORS: [usize; 5] = [48, 40, 32, 24, 16];

/// A sticker ready for Discord.
struct DiscordSticker {
    /// The contents of the .png file.
    file: Vec<u8>,
    /// Whether the end of the animation was left out, for being too long.
    shortened: bool,
}

fn convert(sticker: &FinishedSticker) -> Result<DiscordSticker> {
    if sticker.animation.is_none() {
        let mut file = Vec::new();
        // even without any compression, this size would fit
        shrink(&sticker.image).write_to(&mut Cursor::new(&mut file), ImageFormat::Png)?;
        return Ok(DiscordSticker {
            file,
            shortened: false,
        });
    }
    let frames = WebPDecoder::new(Cursor::new(&sticker.file))?.into_frames();
    let (images, durations): (Vec<RgbaImage>, Vec<u32>) = frames
        .collect_frames()?
        .into_par_iter()
        .map(|frame| {
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            (shrink(frame.buffer()), numerator / denominator)
        })
        .unzip();
    let file = encode_to_fit(&images, &cut(&durations, 0, LONGEST), MAX_BYTES)
        .context(tr("the animation does not fit in 512 KB"))?;
    Ok(DiscordSticker {
        file,
        shortened: marks(&durations).last() > Some(&LONGEST),
    })
}

/// Transparent pixels also have a color, which must not mix with the others.
fn shrink(image: &RgbaImage) -> RgbaImage {
    let image = premultiply(image);
    unpremultiply(&imageops::resize(&image, SIZE, SIZE, FilterType::Lanczos3))
}

/// Tries from the best version to the worst, until one fits.
fn encode_to_fit(images: &[RgbaImage], shots: &[Shot], limit: usize) -> Option<Vec<u8>> {
    let plans = plans(shots);
    let good = plans
        .iter()
        .flat_map(|plan| GOOD_COLORS.map(|colors| (plan, colors)));
    let last = plans
        .last()
        .into_iter()
        .flat_map(|plan| LAST_COLORS.map(|colors| (plan, colors)));
    let attempts: Vec<(&Vec<Shot>, usize)> = good.chain(last).collect();

    attempts.par_iter().find_map_first(|(plan, colors)| {
        let frames: Vec<&RgbaImage> = plan.iter().map(|shot| &images[shot.frame]).collect();
        let durations: Vec<u32> = plan.iter().map(|shot| shot.duration).collect();
        let palette = choose_palette(&frames, *colors);
        let file = encode_animation(&frames, &durations, &palette).ok()?;
        (file.len() <= limit).then_some(file)
    })
}

/// Converts each sticker and writes it in its file. Returns the files of the
/// ones that lost their end, for being too long.
pub fn save_all(stickers: &[(PathBuf, FinishedSticker)]) -> Result<Vec<&Path>> {
    let mut shortened = Vec::new();
    for (file, sticker) in stickers {
        let converted = convert(sticker)?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(file, converted.file)
            .with_context(|| tr_with("could not save {}", &[&file.display()]))?;
        if converted.shortened {
            shortened.push(file.as_path());
        }
    }
    Ok(shortened)
}

/// A file name for each sticker, without two alike. Some systems see no
/// difference between capital and small letters.
pub fn file_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut used = HashSet::new();
    names
        .into_iter()
        .map(|name| {
            let name = file_name(name);
            let numbered = (2..).map(|number| format!("{name} {number}"));
            std::iter::once(name.clone())
                .chain(numbered)
                .find(|name| used.insert(name.to_lowercase()))
                .map(|name| format!("{name}.png"))
                .expect("the numbers do not end")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::AnimationInfo;
    use crate::webp;
    use image::Rgba;
    use image::codecs::png::PngDecoder;

    fn animated(images: &[RgbaImage], duration: u32) -> FinishedSticker {
        let frames: Vec<&RgbaImage> = images.iter().collect();
        let durations = vec![duration; images.len()];
        FinishedSticker {
            file: webp::encode_animation(&frames, &durations, 80.0).unwrap(),
            image: images[0].clone(),
            animation: Some(AnimationInfo {
                start: 0,
                end: durations.iter().sum(),
                rate: 1000.0 / f64::from(duration),
                quality: 80,
            }),
        }
    }

    fn plain(value: u8) -> RgbaImage {
        RgbaImage::from_pixel(512, 512, Rgba([value, 60, 60, 255]))
    }

    /// The size of the file, and how long each frame lasts.
    fn describe(file: &[u8]) -> ((u32, u32), Vec<u32>) {
        let decoder = PngDecoder::new(Cursor::new(file)).unwrap();
        let frames = decoder.apng().unwrap().into_frames();
        let frames = frames.collect_frames().unwrap();
        let durations = frames.iter().map(|frame| frame.delay().numer_denom_ms().0);
        (frames[0].buffer().dimensions(), durations.collect())
    }

    #[test]
    fn still_stickers_become_ordinary_images() {
        let mut image = plain(200);
        image.put_pixel(0, 0, Rgba([0, 0, 0, 0]));
        let converted = convert(&FinishedSticker::still(image).unwrap()).unwrap();

        let decoder = PngDecoder::new(Cursor::new(&converted.file)).unwrap();
        assert!(!decoder.is_apng().unwrap());
        let image = image::load_from_memory(&converted.file).unwrap();
        assert_eq!((image.width(), image.height()), (320, 320));
        assert!(!converted.shortened);
    }

    #[test]
    fn animations_keep_their_frames() {
        let sticker = animated(&[plain(10), plain(120), plain(240)], 100);
        let converted = convert(&sticker).unwrap();
        assert_eq!(describe(&converted.file), ((320, 320), vec![100; 3]));
        assert!(!converted.shortened);
    }

    #[test]
    fn long_animations_lose_their_end() {
        let images: Vec<RgbaImage> = (0..8).map(|index| plain(index * 30)).collect();
        let converted = convert(&animated(&images, 1000)).unwrap();
        assert_eq!(describe(&converted.file).1, [1000; 5]);
        assert!(converted.shortened);

        let converted = convert(&animated(&images[..5], 1000)).unwrap();
        assert!(!converted.shortened);
    }

    #[test]
    fn saves_every_file_and_tells_which_lost_their_end() {
        let folder = std::env::temp_dir().join("stickark-discord");
        let long: Vec<RgbaImage> = (0..6).map(|index| plain(index * 40)).collect();
        let stickers = [
            (
                folder.join("still.png"),
                FinishedSticker::still(plain(9)).unwrap(),
            ),
            (folder.join("long.png"), animated(&long, 1000)),
        ];
        assert_eq!(save_all(&stickers).unwrap(), [folder.join("long.png")]);
        assert!(stickers.iter().all(|(file, _)| file.exists()));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn little_room_means_fewer_colors_or_frames() {
        let image = |seed: u32| {
            RgbaImage::from_fn(64, 64, |x, y| {
                let value = (x * 31 + y * 17 + seed * 57) * (x + y + seed) % 251;
                Rgba([value as u8, (value / 2) as u8, 90, 255])
            })
        };
        let images: Vec<RgbaImage> = (0..10).map(image).collect();
        let shots = cut(&[50; 10], 0, LONGEST);
        let best = encode_to_fit(&images, &shots, usize::MAX).unwrap();
        let limit = best.len() / 2;
        assert!(encode_to_fit(&images, &shots, limit).unwrap().len() <= limit);
        assert!(encode_to_fit(&images, &shots, 100).is_none());
    }

    #[test]
    fn file_names_do_not_repeat() {
        let names = file_names(["Oguri", "oguri", "a/b", "Oguri", "Oguri 2"]);
        assert_eq!(
            names,
            [
                "Oguri.png",
                "oguri 2.png",
                "a-b.png",
                "Oguri 3.png",
                "Oguri 2 2.png"
            ]
        );
    }
}
