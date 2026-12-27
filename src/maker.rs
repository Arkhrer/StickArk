//! Makes stickers from start to finish.

use std::path::Path;

use anyhow::{Context, Result};
use image::RgbaImage;

use crate::cleanup::clean_cutout;
use crate::engine::{Engine, Processor};
use crate::fringes::clean_fringes;
use crate::pack::FinishedSticker;
use crate::picture::{Treatment, cut_out, finish_cutout, is_cutout};
use crate::sticker::{Style, make_sticker};

/// Everything a person can choose.
pub struct Options {
    pub style: Style,
    pub treatment: Treatment,
    /// Keep a white outline that came with the image.
    pub keep_outline: bool,
    /// Also clean images that already came without a background.
    pub clean: bool,
    pub processor: Processor,
}

/// An image to turn into a sticker.
pub struct Source {
    /// The file it came from, for error messages.
    name: String,
    image: RgbaImage,
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        let name = path.display().to_string();
        let image = image::open(path).with_context(|| format!("could not open {name}"))?;
        Ok(Self {
            name,
            image: image.into_rgba8(),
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
    pub fn make(&mut self, mut sources: Vec<Source>) -> Result<Vec<FinishedSticker>> {
        let had_background: Vec<bool> = sources
            .iter()
            .map(|source| !is_cutout(&source.image))
            .collect();
        self.cut_out_marked(&mut sources, &had_background)?;

        sources
            .iter()
            .zip(had_background)
            .map(|(source, had_background)| {
                self.finish(&source.image, had_background)
                    .with_context(|| format!("could not make a sticker of {}", source.name))
            })
            .collect()
    }

    /// Cuts out the images marked in `marks`, all together, which is faster.
    fn cut_out_marked(&mut self, sources: &mut [Source], marks: &[bool]) -> Result<()> {
        let mut places = Vec::new();
        let mut pictures = Vec::new();
        for (source, marked) in sources.iter_mut().zip(marks) {
            if *marked {
                pictures.push(std::mem::take(&mut source.image)); // leaves an empty image there
                places.push(&mut source.image);
            }
        }
        let cutouts = self.cut_out(pictures)?;
        for (place, cutout) in places.into_iter().zip(cutouts) {
            *place = cutout;
        }
        Ok(())
    }

    fn cut_out(&mut self, images: Vec<RgbaImage>) -> Result<Vec<RgbaImage>> {
        if images.is_empty() {
            return Ok(images); // no need to start the engine
        }
        let engine = match &mut self.engine {
            Some(engine) => engine,
            None => {
                let engine = Engine::start(self.options.processor, Box::new(show_progress))?;
                self.engine.insert(engine)
            }
        };
        cut_out(engine, images, &self.options.treatment)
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
        finish_cutout(image, self.options.keep_outline)
    }

    fn fix_given_cutout(&self, image: &RgbaImage) -> Option<RgbaImage> {
        let mut image = image.clone();
        if self.options.treatment.clean_colors {
            image = clean_fringes(&image);
        }
        if self.options.clean {
            image = clean_cutout(&image, !self.options.keep_outline)?;
        }
        Some(image)
    }
}

/// Keeps a single line up to date while a slow task goes on.
fn show_progress(task: &str, done: usize, total: usize) {
    eprint!("\r{task}: {done}/{total}");
    if done == total {
        eprintln!();
    }
}
