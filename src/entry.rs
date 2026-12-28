//! What the window knows about each sticker.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use image::{ImageFormat, RgbaImage, imageops};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::background::Method;
use crate::maker::{Cutout, Options};
use crate::pack::FinishedSticker;
use crate::picture::Treatment;
use crate::sticker::Style;
use crate::window::Choices;
use crate::worker::Opened;

/// In the order of the list in ui/options.slint.
const METHODS: [Method; 4] = [Method::Ben3, Method::Birefnet, Method::Isnet, Method::Vote];
const THUMBNAIL_SIZE: u32 = 128;
/// Longer animations start with their best loop, in milliseconds.
const SHORT_ANIMATION: u32 = 3000;

/// A sticker in the window, from the image it came from to the finished file.
pub struct Sticker {
    pub id: i32,
    pub file: PathBuf,
    pub name: String,
    pub animated: bool,
    /// What the window shows: the original image until the sticker is ready.
    pub picture: Image,
    pub thumbnail: Image,
    pub has_background: bool,
    pub options: Options,
    pub style: Style,
    /// Made with the current options.
    pub cutout: Option<Arc<Cutout>>,
    /// The style may already be another one; see `ready`.
    pub finished: Option<(Style, FinishedSticker)>,
    /// How many times it was finished.
    pub version: u32,
    pub problem: Option<String>,
}

impl Sticker {
    pub fn new(id: i32, file: PathBuf, opened: &Opened) -> Self {
        let mut options = Options::default();
        options.timing.find_loop = opened.length > SHORT_ANIMATION;
        Self {
            id,
            name: name_of(&file),
            file,
            animated: opened.length > 0,
            picture: to_slint(&opened.preview),
            thumbnail: thumbnail(&opened.preview),
            has_background: opened.has_background,
            options,
            style: Style::default(),
            cutout: None,
            finished: None,
            version: 0,
            problem: None,
        }
    }

    pub fn apply(&mut self, choices: &Choices) {
        let options = Options {
            treatment: Treatment {
                method: if self.has_background && !choices.remove_background {
                    None
                } else {
                    METHODS.get(choices.method as usize).copied()
                },
                reduce_noise: choices.denoise,
                enlarge: choices.enlarge,
                clean_colors: choices.clean_colors,
            },
            keep_outline: choices.keep_outline,
            ..self.options.clone()
        };
        if options != self.options {
            self.options = options;
            self.cutout = None;
            self.finished = None;
            self.problem = None;
        }
        self.set_style(Style {
            line: choices.line as u32,
            outline: choices.outline as u32,
            shadow: choices.shadow,
        });
    }

    pub fn set_style(&mut self, style: Style) {
        if style != self.style {
            self.style = style;
            if self.cutout.is_some() {
                self.problem = None; // it may work with the new style
            }
        }
    }

    pub fn needs_cutout(&self) -> bool {
        self.cutout.is_none() && self.problem.is_none()
    }

    pub fn needs_effects(&self) -> bool {
        self.cutout.is_some() && self.problem.is_none() && self.ready().is_none()
    }

    /// The finished sticker, unless something changed since then.
    pub fn ready(&self) -> Option<&FinishedSticker> {
        let (style, sticker) = self.finished.as_ref()?;
        (*style == self.style).then_some(sticker)
    }

    pub fn receive_cutout(&mut self, cutout: Result<Arc<Cutout>>) {
        match cutout {
            Ok(cutout) => self.cutout = Some(cutout),
            Err(error) => self.problem = Some(format!("{error:#}")),
        }
    }

    pub fn receive_sticker(&mut self, style: Style, sticker: Result<FinishedSticker>) {
        match sticker {
            Ok(sticker) => {
                self.thumbnail = thumbnail(&sticker.image);
                // the real file, so that what you see is what WhatsApp gets
                let file = image::load_from_memory_with_format(&sticker.file, ImageFormat::WebP);
                self.picture = match file {
                    Ok(image) => to_slint(&image.into_rgba8()),
                    Err(_) => to_slint(&sticker.image),
                };
                self.version += 1;
                self.finished = Some((style, sticker));
            }
            Err(error) => self.problem = Some(format!("{error:#}")),
        }
    }
}

pub fn to_choices(options: &Options, style: &Style, has_background: bool) -> Choices {
    let treatment = &options.treatment;
    let method = METHODS
        .iter()
        .position(|&method| Some(method) == treatment.method);
    Choices {
        remove_background: has_background && treatment.method.is_some(),
        method: method.unwrap_or(0) as i32,
        keep_outline: options.keep_outline,
        denoise: treatment.reduce_noise,
        clean_colors: treatment.clean_colors,
        enlarge: treatment.enlarge,
        line: style.line as f32,
        outline: style.outline as f32,
        shadow: style.shadow,
    }
}

fn name_of(file: &Path) -> String {
    file.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn thumbnail(image: &RgbaImage) -> Image {
    let longest = image.width().max(image.height()).max(1);
    let resize = |side: u32| (side * THUMBNAIL_SIZE / longest).max(1);
    let (width, height) = (resize(image.width()), resize(image.height()));
    to_slint(&imageops::thumbnail(image, width, height))
}

pub fn to_slint(image: &RgbaImage) -> Image {
    let (width, height) = image.dimensions();
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        image.as_raw(),
        width,
        height,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_survive_the_round_trip() {
        let opened = Opened {
            preview: RgbaImage::new(10, 10),
            length: 5000,
            has_background: true,
        };
        let mut sticker = Sticker::new(1, "cat.gif".into(), &opened);
        let mut choices = to_choices(&sticker.options, &sticker.style, true);
        choices.method = 2;
        choices.outline = 20.0;
        sticker.apply(&choices);

        assert_eq!(sticker.options.treatment.method, Some(Method::Isnet));
        assert!(sticker.options.timing.find_loop); // was not touched
        assert_eq!(to_choices(&sticker.options, &sticker.style, true), choices);
    }
}
