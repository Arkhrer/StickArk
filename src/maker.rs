//! Makes stickers from start to finish.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use rayon::prelude::*;

use crate::cleanup::{OldOutline, clean_cutout, has_old_outline, remove_specks};
use crate::engine::{Engine, Processor};
use crate::film::Film;
use crate::fit::{Fitted, encode_to_fit};
use crate::fringes::clean_fringes;
use crate::pack::FinishedSticker;
use crate::picture::{
    FRAME_SIZE, STILL_SIZE, Treatment, cut_out, finish_cutout, improve_cutouts, is_cutout,
};
use crate::prepare::{content_bounds, join_bounds};
use crate::steady::steady;
use crate::sticker::{Style, draw, make_sticker};
use crate::timing::{Shot, cut, find_loop, resample};

/// WhatsApp refuses animations longer than this, in milliseconds,
const MAX_LENGTH: u32 = 10_000;
/// and larger than this, in bytes.
const MAX_ANIMATION_BYTES: usize = 500_000;
/// Below this quality, a person may prefer a shorter animation.
const LOW_QUALITY: usize = 40;

/// Everything a person can choose.
pub struct Options {
    pub style: Style,
    pub treatment: Treatment,
    /// Keep a white outline that came with the image.
    pub keep_outline: bool,
    /// Also clean images that already came without a background.
    pub clean: bool,
    pub processor: Processor,
    pub timing: Timing,
}

/// Which part of an animation to use, in milliseconds.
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
        let content = Content::open(path).with_context(|| format!("could not open {name}"))?;
        Ok(Self { name, content })
    }

    pub fn is_animated(&self) -> bool {
        matches!(self.content, Content::Animated(_))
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

pub struct Maker {
    options: Options,
    engine: Option<Engine>, // started only if an image needs it
}

impl Maker {
    pub fn new(options: Options) -> Self {
        Self {
            options,
            engine: None,
        }
    }

    /// Makes one sticker from each source, in the same order.
    pub fn make(&mut self, sources: Vec<Source>) -> Result<Vec<FinishedSticker>> {
        let mut images = Vec::new();
        let mut films = Vec::new();
        for Source { name, content } in sources {
            match content {
                Content::Still(image) => images.push((name, image)),
                Content::Animated(film) => films.push((name, film)),
            }
        }
        ensure!(
            images.is_empty() || films.is_empty(),
            "WhatsApp does not mix still and animated stickers in one pack; make two"
        );
        if films.is_empty() {
            return self.make_still(images);
        }
        films
            .into_iter()
            .map(|(name, film)| self.make_animated(film).with_context(|| failure(&name)))
            .collect()
    }

    fn make_still(&mut self, mut images: Vec<(String, RgbaImage)>) -> Result<Vec<FinishedSticker>> {
        let had_background: Vec<bool> = images.iter().map(|(_, image)| !is_cutout(image)).collect();
        let treatment = &self.options.treatment;
        let improvable: Vec<bool> = images
            .iter()
            .map(|(_, image)| is_cutout(image) && treatment.improves(image))
            .collect();
        self.replace_marked(&mut images, &had_background, Self::cut_out)?;
        self.replace_marked(&mut images, &improvable, Self::improve)?;

        images
            .iter()
            .zip(had_background)
            .map(|((name, image), had_background)| {
                self.finish(image, had_background)
                    .with_context(|| failure(name))
            })
            .collect()
    }

    /// Passes the images marked in `marks` through `process`, all together,
    /// which is faster.
    fn replace_marked(
        &mut self,
        images: &mut [(String, RgbaImage)],
        marks: &[bool],
        process: fn(&mut Self, Vec<RgbaImage>, u32) -> Result<Vec<RgbaImage>>,
    ) -> Result<()> {
        let mut places = Vec::new();
        let mut pictures = Vec::new();
        for ((_, image), marked) in images.iter_mut().zip(marks) {
            if *marked {
                pictures.push(std::mem::take(image)); // leaves an empty image there
                places.push(image);
            }
        }
        if pictures.is_empty() {
            return Ok(()); // no need to start the engine
        }
        let processed = process(self, pictures, STILL_SIZE)?;
        for (place, image) in places.into_iter().zip(processed) {
            *place = image;
        }
        Ok(())
    }

    fn cut_out(&mut self, images: Vec<RgbaImage>, max_size: u32) -> Result<Vec<RgbaImage>> {
        let (engine, treatment) = self.engine()?;
        cut_out(engine, images, treatment, max_size)
    }

    fn improve(&mut self, cutouts: Vec<RgbaImage>, max_size: u32) -> Result<Vec<RgbaImage>> {
        let (engine, treatment) = self.engine()?;
        improve_cutouts(engine, &cutouts, treatment, max_size)
    }

    /// The engine, started on the first use, and what to do with it.
    fn engine(&mut self) -> Result<(&mut Engine, &Treatment)> {
        if self.engine.is_none() {
            let engine = Engine::start(self.options.processor, Box::new(show_progress))?;
            self.engine = Some(engine);
        }
        let engine = self.engine.as_mut().context("the engine did not start")?;
        Ok((engine, &self.options.treatment))
    }

    /// The last fixes, the effects and the file.
    fn finish(&self, image: &RgbaImage, had_background: bool) -> Result<FinishedSticker> {
        let cutout = if had_background {
            self.fix_our_cutout(image)
        } else {
            self.fix_given_cutout(image)
        };
        let sticker = cutout
            .and_then(|cutout| make_sticker(&cutout, &self.options.style))
            .context("there is nothing solid in it")?;
        FinishedSticker::still(sticker)
    }

    fn fix_our_cutout(&self, image: &RgbaImage) -> Option<RgbaImage> {
        if self.options.treatment.method.is_none() {
            return Some(image.clone()); // the person wants the background
        }
        finish_cutout(image, self.old_outline())
    }

    fn fix_given_cutout(&self, image: &RgbaImage) -> Option<RgbaImage> {
        let mut image = image.clone();
        if self.options.treatment.clean_colors {
            image = clean_fringes(&image);
        }
        if self.options.clean {
            image = clean_cutout(&image, self.old_outline())?;
        }
        Some(image)
    }

    fn old_outline(&self) -> OldOutline {
        if self.options.keep_outline {
            OldOutline::Keep
        } else {
            OldOutline::Detect
        }
    }

    fn make_animated(&mut self, film: Film) -> Result<FinishedSticker> {
        let shots = self.choose_shots(&film)?;
        let mut images: Vec<RgbaImage> = film.frames.into_iter().map(|frame| frame.image).collect();
        // no frame appears in two shots, so each one can be taken from the list
        let frames: Vec<RgbaImage> = shots
            .iter()
            .map(|shot| std::mem::take(&mut images[shot.frame]))
            .collect();

        let had_background = !is_cutout(&frames[0]);
        let frames = if had_background {
            self.cut_out(frames, FRAME_SIZE)?
        } else if self.options.treatment.improves(&frames[0]) {
            self.improve(frames, FRAME_SIZE)?
        } else if self.options.treatment.clean_colors {
            frames.par_iter().map(clean_fringes).collect()
        } else {
            frames
        };
        let frames = steady(&frames, !had_background);
        let cutouts = self.finish_frames(frames, had_background);
        let stickers = self.draw_frames(&cutouts)?;

        let shots: Vec<Shot> = (0..)
            .zip(&shots)
            .map(|(frame, shot)| Shot { frame, ..*shot }) // now a position in `stickers`
            .collect();
        let fitted = encode_to_fit(&stickers, &shots, MAX_ANIMATION_BYTES)
            .context("it does not fit in 500 KB; choose a shorter part with --start and --end")?;
        report_fit(&fitted, &shots);
        let image = stickers.into_iter().next().context("no frames")?;
        Ok(FinishedSticker {
            file: fitted.file,
            image,
        })
    }

    /// The frames that will appear, already at the right pace.
    fn choose_shots(&self, film: &Film) -> Result<Vec<Shot>> {
        let timing = &self.options.timing;
        let end = timing.end.unwrap_or(u32::MAX).min(film.length());
        let mut shots = cut(&film.durations(), timing.start, end);
        if timing.find_loop || end.saturating_sub(timing.start) > MAX_LENGTH {
            let samples: Vec<_> = shots
                .iter()
                .map(|shot| &film.frames[shot.frame].sample)
                .collect();
            let durations: Vec<u32> = shots.iter().map(|shot| shot.duration).collect();
            let (loop_start, loop_end) = find_loop(&samples, &durations, MAX_LENGTH);
            let (start, end) = (timing.start + loop_start, timing.start + loop_end);
            eprintln!(
                "Using from {:.2} s to {:.2} s",
                start as f64 / 1000.0,
                end as f64 / 1000.0
            );
            shots = cut(&film.durations(), start, end);
        }
        let shots = resample(&shots, timing.rate);
        ensure!(shots.len() > 1, "the chosen part has a single frame");
        Ok(shots)
    }

    /// Cleans the edges, with the same decisions for all frames.
    fn finish_frames(&self, frames: Vec<RgbaImage>, had_background: bool) -> Vec<RgbaImage> {
        let options = &self.options;
        if had_background && options.treatment.method.is_none() {
            return frames; // the person wants the background
        }
        if !had_background && !options.clean {
            return frames
                .into_par_iter()
                .map(|frame| remove_specks(&frame))
                .collect();
        }
        let old_outline = if !options.keep_outline && most_have_outline(&frames) {
            OldOutline::Remove
        } else {
            OldOutline::Keep
        };
        frames
            .into_par_iter()
            .map(|frame| {
                // a frame where nobody appears is still part of the animation
                let empty = || RgbaImage::new(frame.width(), frame.height());
                finish_cutout(&frame, old_outline).unwrap_or_else(empty)
            })
            .collect()
    }

    /// Draws all frames with one framing, so that the character does not jump.
    fn draw_frames(&self, cutouts: &[RgbaImage]) -> Result<Vec<RgbaImage>> {
        let bounds = cutouts
            .par_iter()
            .filter_map(content_bounds)
            .reduce_with(join_bounds)
            .context("there is nothing solid in it")?;
        Ok(cutouts
            .par_iter()
            .map(|cutout| draw(cutout, bounds, &self.options.style))
            .collect())
    }
}

/// Decided once for the whole animation, or the old outline would flicker.
fn most_have_outline(frames: &[RgbaImage]) -> bool {
    let samples: Vec<&RgbaImage> = frames.iter().step_by((frames.len() / 8).max(1)).collect();
    let outlined = samples.par_iter().filter(|frame| has_old_outline(frame));
    outlined.count() * 2 >= samples.len()
}

fn report_fit(fitted: &Fitted, shots: &[Shot]) {
    let seconds = shots.iter().map(|shot| shot.duration).sum::<u32>() as f64 / 1000.0;
    eprintln!(
        "{seconds:.1} s, {:.0} frames per second, quality {}, {} KB",
        fitted.frames as f64 / seconds,
        fitted.quality,
        fitted.file.len() / 1000
    );
    if fitted.quality < LOW_QUALITY {
        eprintln!("It was compressed a lot; a shorter part would look better.");
    }
}

fn failure(name: &str) -> String {
    format!("could not make a sticker of {name}")
}

/// Keeps a single line up to date while a slow task goes on.
fn show_progress(task: &str, done: usize, total: usize) {
    eprint!("\r{task}: {done}/{total}");
    if done == total {
        eprintln!();
    }
}
