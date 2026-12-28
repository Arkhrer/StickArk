//! Makes stickers from start to finish, in two steps: the cutout, which takes
//! seconds because of the AI models, and the effects, which are fast.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::{DynamicImage, GrayImage, ImageFormat, Luma, RgbImage, RgbaImage, imageops};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::cache::{self, Cache, Cached, Parts};
use crate::cleanup::{OldOutline, SMALLEST_PIECE, clean_cutout, has_old_outline, remove_specks};
use crate::correction::{Canvas, Correction};
use crate::engine::{Engine, Processor, Report};
use crate::film::Film;
use crate::fit::encode_to_fit;
use crate::fringes::clean_fringes;
use crate::gaps::open_gaps;
use crate::language::{tr, tr_with};
use crate::leftovers::trim_leftovers;
use crate::lookalikes::restore_lookalikes;
use crate::pack::{AnimationInfo, FinishedSticker};
use crate::palette::Palette;
use crate::picture::{
    FRAME_SIZE, STILL_SIZE, Treatment, cut_out, finish_cutout, improve_cutouts, is_cutout,
};
use crate::prepare::{STICKER_SIZE, content_bounds, join_bounds};
use crate::rescue::rescue;
use crate::steady::steady;
use crate::sticker::{Style, draw};
use crate::timing::{LONGEST_PART, Shot, cut, find_loop, resample};
use crate::webp;

/// WhatsApp refuses animations larger than this, in bytes.
const MAX_ANIMATION_BYTES: usize = 500_000;

/// Change this when what comes after the models starts to give another result.
/// Unlike the version of the cache, it keeps what the models answered.
const FINISH_VERSION: u32 = 7;

/// The same as `SMALLEST_PIECE`, for animations whose movement already told
/// which small pieces, like the tip of a finger, are of the character.
const SMALLEST_MOVING_PIECE: f32 = 0.00015;

/// Everything that changes the cutout. A new choice here means doing the slow
/// step again, unlike a new `Style`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)] // what is missing in a saved file
pub struct Options {
    pub treatment: Treatment,
    /// Keep a white outline that came with the image.
    pub keep_outline: bool,
    /// Also clean images that already came without a background.
    pub clean: bool,
    pub timing: Timing,
}

/// Which part of an animation to use, in milliseconds.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Timing {
    pub start: u32,
    /// `None` goes to the end.
    pub end: Option<u32>,
    /// Look for the shortest part that repeats without a jump. Always done if
    /// the chosen part is too long.
    pub find_loop: bool,
    /// The most frames per second.
    pub rate: f64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            start: 0,
            end: None,
            find_loop: false,
            rate: 20.0,
        }
    }
}

/// Everything that decides how a sticker comes out.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    /// Identifies the image by its content; see `cache::hash`.
    pub image: String,
    pub options: Options,
    pub style: Style,
    /// What the person fixed by hand, in still images.
    pub correction: Option<Arc<Correction>>,
}

impl Recipe {
    pub fn cutout_key(&self) -> String {
        cache::key(&(FINISH_VERSION, &self.image, &self.options))
    }

    fn frame_key(&self, frame: usize, size: u32) -> String {
        frame_key(&self.image, &self.options.treatment, frame, size)
    }

    pub fn sticker_key(&self) -> String {
        let correction = self.correction.as_ref().map(|correction| correction.id());
        cache::key(&(self.cutout_key(), &self.style, correction))
    }
}

/// An image or animation to turn into a sticker.
pub struct Source {
    /// The file it came from, for error messages.
    name: String,
    content: Content,
}

enum Content {
    Still(RgbaImage),
    Animated(Film),
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        let name = path.display().to_string();
        let content =
            Content::open(path).with_context(|| tr_with("could not open {}", &[&name]))?;
        Ok(Self { name, content })
    }

    pub fn is_animated(&self) -> bool {
        matches!(self.content, Content::Animated(_))
    }

    /// How long the animation is, in milliseconds; 0 for a still image.
    pub fn length(&self) -> u32 {
        match &self.content {
            Content::Still(_) => 0,
            Content::Animated(film) => film.length(),
        }
    }

    pub fn has_background(&self) -> bool {
        !is_cutout(self.first_image())
    }

    fn first_image(&self) -> &RgbaImage {
        match &self.content {
            Content::Still(image) => image,
            Content::Animated(film) => &film.frames[0].image,
        }
    }

    /// The image, or the first frame, not larger than a sticker.
    pub fn preview(&self) -> RgbaImage {
        let image = self.first_image();
        let longest = image.width().max(image.height());
        if longest <= STICKER_SIZE {
            return image.clone();
        }
        let resize = |side: u32| (side * STICKER_SIZE / longest).max(1);
        imageops::thumbnail(image, resize(image.width()), resize(image.height()))
    }
}

impl Content {
    fn open(path: &Path) -> Result<Self> {
        Ok(match Film::open(path)? {
            Some(film) => Self::Animated(film),
            None => Self::Still(image::open(path)?.into_rgba8()),
        })
    }
}

/// An image, or all the frames of an animation, without the background.
pub struct Cutout {
    frames: Vec<RgbaImage>,
    movement: Option<Movement>, // `None` in still images
    /// In still images, the colors with the background, from where a correction
    /// brings back what the model removed.
    original: Option<RgbImage>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Movement {
    /// When each frame appears, by its position in `frames`.
    shots: Vec<Shot>,
    /// The part of the film that was used, in milliseconds.
    start: u32,
    end: u32,
}

impl Cutout {
    fn still(image: RgbaImage, had_background: bool, options: &Options) -> Self {
        Self {
            original: Some(DynamicImage::from(image.clone()).into_rgb8()),
            frames: vec![finish_image(image, had_background, options)],
            movement: None,
        }
    }

    /// Where the person can correct it, if it is a still image.
    pub fn canvas(&self) -> Option<Canvas> {
        Some(Canvas::new(&self.frames[0], self.original.as_ref()?))
    }

    /// Draws the effects and encodes the sticker.
    pub fn dress(&self, style: &Style, correction: Option<&Correction>) -> Result<FinishedSticker> {
        let corrected = match (correction, &self.original) {
            (Some(correction), Some(original)) => {
                Some([correction.apply(&self.frames[0], original)])
            }
            _ => None,
        };
        let frames = corrected.as_ref().map_or(&self.frames[..], |frame| frame);
        let mut stickers = draw_all(frames, style)?;
        let Some(movement) = &self.movement else {
            return FinishedSticker::still(stickers.remove(0));
        };
        let fitted = encode_to_fit(&stickers, &movement.shots, MAX_ANIMATION_BYTES)
            .context(tr("it does not fit in 500 KB; choose a shorter part"))?;
        let seconds = (movement.end - movement.start) as f64 / 1000.0;
        Ok(FinishedSticker {
            file: fitted.file,
            image: stickers.remove(0),
            animation: Some(AnimationInfo {
                start: movement.start,
                end: movement.end,
                rate: fitted.frames as f64 / seconds,
                quality: fitted.quality,
            }),
        })
    }
}

const MOVEMENT: &str = "movement.json";
const ORIGINAL: &str = "original.webp";

impl Cached for Cutout {
    fn to_parts(&self) -> Result<Parts> {
        let mut parts: Parts = self
            .frames
            .par_iter()
            .enumerate()
            .map(|(index, frame)| Ok((frame_name(index), encode_png(frame)?)))
            .collect::<Result<_>>()?;
        parts.insert(MOVEMENT.to_string(), serde_json::to_vec(&self.movement)?);
        if let Some(original) = &self.original {
            let original = DynamicImage::from(original.clone()).into_rgba8();
            let file = webp::encode(&original, COLORS_QUALITY).context("libwebp refused it")?;
            parts.insert(ORIGINAL.to_string(), file);
        }
        Ok(parts)
    }

    fn from_parts(mut parts: Parts) -> Result<Self> {
        let movement = parts.remove(MOVEMENT).context("incomplete")?;
        let movement: Option<Movement> = serde_json::from_slice(&movement)?;
        let original = match parts.remove(ORIGINAL) {
            Some(file) => Some(image::load_from_memory(&file)?.into_rgb8()),
            None => None,
        };
        // the first versions did not keep the original
        ensure!(movement.is_some() || original.is_some(), "incomplete");
        let frames = (0..parts.len())
            .into_par_iter()
            .map(|index| {
                let file = parts.get(&frame_name(index)).context("incomplete")?;
                Ok(image::load_from_memory(file)?.into_rgba8())
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            frames,
            movement,
            original,
        })
    }
}

/// What the models answered for one image: the original colors, background
/// included, and the transparency. This is what takes the longest to make, and
/// the choice of another part of the same animation uses most of it again.
struct RawCutout(RgbaImage);

const COLORS: &str = "colors.webp";
const ALPHA: &str = "alpha.png";
const COLORS_QUALITY: f32 = 95.0;

impl Cached for RawCutout {
    fn to_parts(&self) -> Result<Parts> {
        // apart, because libwebp erases the colors of what is transparent
        let mut colors = self.0.clone();
        colors.pixels_mut().for_each(|pixel| pixel[3] = 255);
        let alpha = GrayImage::from_fn(colors.width(), colors.height(), |x, y| {
            Luma([self.0.get_pixel(x, y)[3]])
        });
        let colors = webp::encode(&colors, COLORS_QUALITY).context("libwebp refused it")?;
        let mut file = Cursor::new(Vec::new());
        alpha.write_to(&mut file, ImageFormat::Png)?;
        Ok([
            (COLORS.to_string(), colors),
            (ALPHA.to_string(), file.into_inner()),
        ]
        .into())
    }

    fn from_parts(parts: Parts) -> Result<Self> {
        let part = |name: &str| parts.get(name).context("incomplete");
        let mut image = image::load_from_memory(part(COLORS)?)?.into_rgba8();
        let alpha = image::load_from_memory(part(ALPHA)?)?.into_luma8();
        ensure!(image.dimensions() == alpha.dimensions(), "sizes differ");
        for (pixel, alpha) in image.pixels_mut().zip(alpha.pixels()) {
            pixel[3] = alpha[0];
        }
        Ok(Self(image))
    }
}

fn frame_key(image: &str, treatment: &Treatment, frame: usize, size: u32) -> String {
    cache::key(&(image, treatment, frame, size))
}

fn frame_name(index: usize) -> String {
    format!("{index:04}.png")
}

/// A larger file than usual, but written much faster.
fn encode_png(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut file = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut file, CompressionType::Fast, PngFilter::Adaptive);
    image.write_with_encoder(encoder)?;
    Ok(file)
}

/// Makes cutouts, keeping the engine ready between one image and the next.
pub struct Maker {
    processor: Processor,
    report: Report,
    engine: Option<Engine>, // started only if an image needs it
    cache: Option<Cache>,
}

impl Maker {
    pub fn new(processor: Processor, report: Report) -> Self {
        Self {
            processor,
            report,
            engine: None,
            cache: None,
        }
    }

    /// Makes `cut_out` remember what went through the models.
    pub fn with_cache(mut self, cache: Option<Cache>) -> Self {
        self.cache = cache;
        self
    }

    /// Changes where the models run. The same choice again does nothing, or it
    /// would go back to a graphics card that has already failed.
    pub fn use_processor(&mut self, processor: Processor) {
        if processor == self.processor {
            return;
        }
        self.processor = processor;
        if let Some(engine) = &mut self.engine {
            engine.use_processor(processor);
        }
    }

    /// Makes one sticker from each source, in the same order.
    pub fn make(
        &mut self,
        sources: Vec<Source>,
        options: &Options,
        style: &Style,
    ) -> Result<Vec<FinishedSticker>> {
        let mut images = Vec::new();
        let mut films = Vec::new();
        for (position, Source { name, content }) in sources.into_iter().enumerate() {
            match content {
                Content::Still(image) => images.push(((position, name), image)),
                Content::Animated(film) => films.push(((position, name), film)),
            }
        }

        let mut stickers = Vec::new();
        // still images go through each model all together, which is faster
        let (places, images): (Vec<_>, Vec<_>) = images.into_iter().unzip();
        for ((position, name), cutout) in places.into_iter().zip(self.cut_images(images, options)?)
        {
            let sticker = cutout.dress(style, None);
            stickers.push((position, sticker.with_context(|| failure(&name))?));
        }
        for ((position, name), film) in films {
            let sticker = self
                .cut_film(film, options, None)
                .and_then(|cutout| cutout.dress(style, None));
            stickers.push((position, sticker.with_context(|| failure(&name))?));
        }
        stickers.sort_by_key(|(position, _)| *position);
        Ok(stickers.into_iter().map(|(_, sticker)| sticker).collect())
    }

    /// The slow step, for a single source.
    pub fn cut_out(&mut self, source: Source, recipe: &Recipe) -> Result<Cutout> {
        let options = &recipe.options;
        match source.content {
            Content::Animated(film) => self.cut_film(film, options, Some(&recipe.image)),
            Content::Still(image) => {
                let had_background = !is_cutout(&image);
                let image = if had_background || options.treatment.improves(&image) {
                    let key = recipe.frame_key(0, STILL_SIZE);
                    self.through_models(vec![image], &[key], &options.treatment, STILL_SIZE)?
                        .remove(0)
                } else {
                    image
                };
                Ok(Cutout::still(image, had_background, options))
            }
        }
    }

    fn cut_images(&mut self, mut images: Vec<RgbaImage>, options: &Options) -> Result<Vec<Cutout>> {
        let treatment = &options.treatment;
        let had_background: Vec<bool> = images.iter().map(|image| !is_cutout(image)).collect();
        let improvable: Vec<bool> = images
            .iter()
            .map(|image| is_cutout(image) && treatment.improves(image))
            .collect();
        replace_marked(&mut images, &had_background, |images| {
            cut_out(self.engine()?, images, treatment, STILL_SIZE)
        })?;
        replace_marked(&mut images, &improvable, |images| {
            improve_cutouts(self.engine()?, &images, treatment, STILL_SIZE)
        })?;

        Ok(images
            .into_par_iter()
            .zip(had_background)
            .map(|(image, had_background)| Cutout::still(image, had_background, options))
            .collect())
    }

    /// Passes images through the models, or gets from the cache the ones that
    /// already did it. `keys` identifies them there; without a cache, it may be
    /// empty. All images must be alike, with or without a background.
    fn through_models(
        &mut self,
        mut images: Vec<RgbaImage>,
        keys: &[String],
        treatment: &Treatment,
        max_size: u32,
    ) -> Result<Vec<RgbaImage>> {
        let had_background = !is_cutout(&images[0]);
        let mut unknown = vec![true; images.len()];
        if let Some(cache) = &self.cache {
            let known: Vec<Option<RawCutout>> =
                keys.par_iter().map(|key| cache.load(key)).collect();
            for (index, known) in known.into_iter().enumerate() {
                if let Some(RawCutout(image)) = known {
                    images[index] = image;
                    unknown[index] = false;
                }
            }
        }
        replace_marked(&mut images, &unknown, |images| {
            let engine = self.engine()?;
            if had_background {
                cut_out(engine, images, treatment, max_size)
            } else {
                improve_cutouts(engine, &images, treatment, max_size)
            }
        })?;
        let Some(cache) = &self.cache else {
            return Ok(images);
        };
        let images = images.into_par_iter().enumerate().map(|(index, image)| {
            let raw = RawCutout(image);
            if let (true, Some(key)) = (unknown[index], keys.get(index)) {
                cache.store(key, &raw);
            }
            raw.0
        });
        Ok(images.collect())
    }

    /// `image` identifies the film in the cache, if it is to be used.
    fn cut_film(&mut self, film: Film, options: &Options, image: Option<&str>) -> Result<Cutout> {
        let (start, end) = choose_part(&film, &options.timing);
        let shots = resample(&cut(&film.durations(), start, end), options.timing.rate);
        ensure!(shots.len() > 1, tr("the chosen part has a single frame"));

        let mut images: Vec<RgbaImage> = film.frames.into_iter().map(|frame| frame.image).collect();
        // no frame appears in two shots, so each one can be taken from the list
        let frames: Vec<RgbaImage> = shots
            .iter()
            .map(|shot| std::mem::take(&mut images[shot.frame]))
            .collect();

        let treatment = &options.treatment;
        let had_background = !is_cutout(&frames[0]);
        let frames = if had_background || treatment.improves(&frames[0]) {
            let keys: Vec<String> = image
                .iter()
                .flat_map(|image| {
                    let key = |shot: &Shot| frame_key(image, treatment, shot.frame, FRAME_SIZE);
                    shots.iter().map(key)
                })
                .collect();
            self.through_models(frames, &keys, treatment, FRAME_SIZE)?
        } else if treatment.clean_colors {
            frames.par_iter().map(clean_fringes).collect()
        } else {
            frames
        };
        Ok(Cutout {
            frames: finish_frames(frames, had_background, options),
            movement: Some(Movement {
                shots: (0..)
                    .zip(&shots)
                    .map(|(frame, shot)| Shot { frame, ..*shot })
                    .collect(),
                start,
                end,
            }),
            original: None,
        })
    }

    /// The engine, started on the first use.
    fn engine(&mut self) -> Result<&mut Engine> {
        if self.engine.is_none() {
            self.engine = Some(Engine::start(self.processor, self.report.clone())?);
        }
        self.engine.as_mut().context(tr("the engine did not start"))
    }
}

/// Passes the images marked in `marks` through `process`, all together, and
/// puts the results in their places.
fn replace_marked(
    images: &mut [RgbaImage],
    marks: &[bool],
    process: impl FnOnce(Vec<RgbaImage>) -> Result<Vec<RgbaImage>>,
) -> Result<()> {
    let marked = images.iter_mut().zip(marks).filter(|(_, marked)| **marked);
    let (places, pictures): (Vec<_>, Vec<_>) = marked
        .map(|(image, _)| {
            let picture = std::mem::take(image); // leaves an empty image there
            (image, picture)
        })
        .unzip();
    if pictures.is_empty() {
        return Ok(()); // no need to start the engine
    }
    for (place, image) in places.into_iter().zip(process(pictures)?) {
        *place = image;
    }
    Ok(())
}

/// The last fixes to an image. If nothing solid is left, it becomes empty.
fn finish_image(image: RgbaImage, had_background: bool, options: &Options) -> RgbaImage {
    let old_outline = if options.keep_outline {
        OldOutline::Keep
    } else {
        OldOutline::Detect
    };
    let finished = if had_background {
        if options.treatment.method.is_none() {
            return image; // the person wants the background
        }
        finish_cutout(&image, old_outline, SMALLEST_PIECE)
    } else {
        let image = if options.treatment.clean_colors {
            clean_fringes(&image)
        } else {
            image.clone()
        };
        if !options.clean {
            return image;
        }
        clean_cutout(&image, old_outline, SMALLEST_PIECE)
    };
    finished.unwrap_or_else(|| empty_like(&image))
}

/// The same fixes for the frames of an animation, all with the same decisions,
/// and others that only the movement makes possible.
fn finish_frames(
    mut frames: Vec<RgbaImage>,
    had_background: bool,
    options: &Options,
) -> Vec<RgbaImage> {
    if had_background && options.treatment.method.is_none() {
        return steady(&frames, false); // the person wants the background
    }
    let mut smallest_piece = SMALLEST_PIECE;
    if had_background && let Some(palette) = Palette::learn(&frames) {
        frames = rescue(frames, &palette);
        restore_lookalikes(&mut frames);
        open_gaps(&mut frames);
        smallest_piece = SMALLEST_MOVING_PIECE;
        if !options.keep_outline {
            frames
                .par_iter_mut()
                .for_each(|frame| trim_leftovers(frame, &palette));
        }
    }
    let frames = steady(&frames, !had_background);
    if !had_background && !options.clean {
        return frames.par_iter().map(remove_specks).collect();
    }
    let old_outline = if !options.keep_outline && most_have_outline(&frames) {
        OldOutline::Remove
    } else {
        OldOutline::Keep
    };
    frames
        .par_iter()
        .map(|frame| {
            finish_cutout(frame, old_outline, smallest_piece).unwrap_or_else(|| empty_like(frame))
        })
        .collect()
}

fn empty_like(image: &RgbaImage) -> RgbaImage {
    RgbaImage::new(image.width(), image.height())
}

/// Decided once for the whole animation, or the old outline would flicker.
fn most_have_outline(frames: &[RgbaImage]) -> bool {
    let samples: Vec<&RgbaImage> = frames.iter().step_by((frames.len() / 8).max(1)).collect();
    let outlined = samples.par_iter().filter(|frame| has_old_outline(frame));
    outlined.count() * 2 >= samples.len()
}

/// When the sticker starts and ends in the film.
fn choose_part(film: &Film, timing: &Timing) -> (u32, u32) {
    let end = timing.end.unwrap_or(u32::MAX).min(film.length());
    let start = timing.start.min(end);
    if !timing.find_loop && end - start <= LONGEST_PART {
        return (start, end);
    }
    let shots = cut(&film.durations(), start, end);
    let samples: Vec<_> = shots
        .iter()
        .map(|shot| &film.frames[shot.frame].sample)
        .collect();
    let durations: Vec<u32> = shots.iter().map(|shot| shot.duration).collect();
    let (loop_start, loop_end) = find_loop(&samples, &durations, LONGEST_PART);
    (start + loop_start, start + loop_end)
}

/// Draws all frames with one framing, so that the character does not jump.
fn draw_all(frames: &[RgbaImage], style: &Style) -> Result<Vec<RgbaImage>> {
    let bounds = frames
        .par_iter()
        .filter_map(content_bounds)
        .reduce_with(join_bounds)
        .context(tr("there is nothing solid in it"))?;
    Ok(frames
        .par_iter()
        .map(|frame| draw(frame, bounds, style))
        .collect())
}

fn failure(name: &str) -> String {
    tr_with("could not make a sticker of {}", &[&name])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(left: u32) -> RgbaImage {
        RgbaImage::from_fn(200, 200, |x, y| {
            let inside = (left..left + 60).contains(&x) && (70..130).contains(&y);
            image::Rgba([200, 60, 60, if inside { 255 } else { 0 }])
        })
    }

    #[test]
    fn transparent_image_makes_no_sticker() {
        let cutout = Cutout {
            frames: vec![RgbaImage::new(10, 10)],
            movement: None,
            original: None,
        };
        assert!(cutout.dress(&Style::default(), None).is_err());
    }

    #[test]
    fn frames_share_the_same_framing() {
        // the square goes from one side to the other
        let stickers = draw_all(&[square(10), square(130)], &Style::default()).unwrap();
        let center = |x| {
            [
                stickers[0].get_pixel(x, 256)[3],
                stickers[1].get_pixel(x, 256)[3],
            ]
        };

        assert_eq!(center(100), [255, 0]);
        assert_eq!(center(412), [0, 255]);
    }

    #[test]
    fn cutouts_survive_the_cache() {
        let cutout = Cutout {
            frames: vec![square(10), square(130)],
            movement: Some(Movement {
                shots: vec![
                    Shot {
                        frame: 1,
                        duration: 40,
                    },
                    Shot {
                        frame: 0,
                        duration: 60,
                    },
                ],
                start: 100,
                end: 200,
            }),
            original: None,
        };
        let copy = Cutout::from_parts(cutout.to_parts().unwrap()).unwrap();

        assert_eq!(copy.frames, cutout.frames);
        assert_eq!(copy.movement.unwrap().shots, cutout.movement.unwrap().shots);
    }

    #[test]
    fn raw_cutouts_keep_the_hidden_colors() {
        let raw = RawCutout(square(70));
        let copy = RawCutout::from_parts(raw.to_parts().unwrap()).unwrap();

        let close = |a: u8, b: u8| a.abs_diff(b) <= 6;
        for (before, after) in raw.0.pixels().zip(copy.0.pixels()) {
            assert_eq!(before[3], after[3]);
            assert!((0..3).all(|channel| close(before[channel], after[channel])));
        }
    }

    #[test]
    fn a_new_style_keeps_the_cutout() {
        let recipe = Recipe {
            image: "abc".to_string(),
            options: Options::default(),
            style: Style::default(),
            correction: None,
        };
        let mut other = recipe.clone();
        other.style.outline = 20;

        assert_eq!(recipe.cutout_key(), other.cutout_key());
        assert_ne!(recipe.sticker_key(), other.sticker_key());
    }

    #[test]
    fn replaces_only_what_is_marked() {
        let mut images = [1, 2, 3].map(|side| RgbaImage::new(side, side));
        let double = |images: Vec<RgbaImage>| {
            let double = |image: &RgbaImage| RgbaImage::new(image.width() * 2, 1);
            Ok(images.iter().map(double).collect())
        };
        replace_marked(&mut images, &[true, false, true], double).unwrap();
        assert_eq!(images.map(|image| image.width()), [2, 2, 6]);
    }
}
