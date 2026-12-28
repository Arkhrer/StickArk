//! What the window knows about each sticker.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use image::{ImageFormat, RgbaImage, imageops};
use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::background::Method;
use crate::color::Rgb;
use crate::correction::Correction;
use crate::maker::{Cutout, Options, Recipe, Timing};
use crate::pack::FinishedSticker;
use crate::picture::Treatment;
use crate::shadow::Shadow;
use crate::sticker::Style;
use crate::texture::Texture;
use crate::window::Choices;
use crate::worker::{Memory, Opened};

// In the order of the lists in ui/options.slint.
const METHODS: [Method; 4] = [Method::Ben3, Method::Birefnet, Method::Isnet, Method::Vote];
const TEXTURES: [Texture; 5] = [
    Texture::Plain,
    Texture::Paper,
    Texture::Torn,
    Texture::Vinyl,
    Texture::Holographic,
];
const SHADOWS: [Shadow; 3] = [Shadow::None, Shadow::Soft, Shadow::Hard];
const THUMBNAIL_SIZE: u32 = 128;
/// Longer animations start with their best loop, in milliseconds.
const SHORT_ANIMATION: u32 = 3000;
/// How many corrections can be undone.
const MOST_UNDONE: usize = 40;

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
    pub recipe: Recipe,
    /// What the correction was before each change.
    history: Vec<Option<Arc<Correction>>>,
    /// Whether the person is correcting it now, which takes the cutout.
    pub editing: bool,
    /// Whether the cache was already searched and had nothing.
    pub searched: bool,
    /// Made with the current options. It may be missing even when the sticker is
    /// ready, to save memory.
    pub cutout: Option<Arc<Cutout>>,
    /// The recipe may already be another one; see `ready`.
    pub finished: Option<(Recipe, FinishedSticker)>,
    /// How many times it was finished.
    pub version: u32,
    pub problem: Option<String>,
}

impl Sticker {
    pub fn new(id: i32, name: String, opened: Opened) -> Self {
        let mut options = Options::default();
        options.timing.find_loop = opened.length > SHORT_ANIMATION;
        Self {
            id,
            name,
            file: opened.file,
            animated: opened.length > 0,
            picture: to_slint(&opened.preview),
            thumbnail: thumbnail(&opened.preview),
            has_background: opened.has_background,
            recipe: Recipe {
                image: opened.image,
                options,
                style: Style::default(),
                correction: None,
            },
            history: Vec::new(),
            editing: false,
            searched: false,
            cutout: None,
            finished: None,
            version: 0,
            problem: None,
        }
    }

    pub fn apply(&mut self, choices: &Choices) {
        self.set_options(Options {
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
            ..self.recipe.options.clone()
        });
        self.set_style(Style {
            line: choices.line as u32,
            line_color: from_slint_color(choices.line_color),
            outline: choices.outline as u32,
            texture: TEXTURES
                .get(choices.texture as usize)
                .copied()
                .unwrap_or_default(),
            shadow: SHADOWS
                .get(choices.shadow as usize)
                .copied()
                .unwrap_or_default(),
        });
    }

    /// Takes the options of another sticker, except for the part of the
    /// animation, which only makes sense there.
    pub fn copy_options(&mut self, other: &Options) {
        self.set_options(Options {
            timing: self.recipe.options.timing.clone(),
            ..other.clone()
        });
    }

    pub fn set_timing(&mut self, timing: Timing) {
        self.set_options(Options {
            timing,
            ..self.recipe.options.clone()
        });
    }

    fn set_options(&mut self, options: Options) {
        if options != self.recipe.options {
            self.recipe.options = options;
            self.searched = false;
            self.cutout = None;
            self.finished = None;
            self.problem = None;
        }
    }

    pub fn set_style(&mut self, style: Style) {
        if style != self.recipe.style {
            self.recipe.style = style;
            self.effects_changed();
        }
    }

    pub fn correct(&mut self, correction: Option<Arc<Correction>>) {
        if correction != self.recipe.correction {
            let before = std::mem::replace(&mut self.recipe.correction, correction);
            self.history.push(before);
            if self.history.len() > MOST_UNDONE {
                self.history.remove(0);
            }
            self.effects_changed();
        }
    }

    pub fn undo_correction(&mut self) {
        if let Some(before) = self.history.pop() {
            self.recipe.correction = before;
            self.effects_changed();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    fn effects_changed(&mut self) {
        self.searched = false;
        if self.cutout.is_some() {
            self.problem = None; // it may work now
        }
    }

    pub fn set_editing(&mut self, editing: bool) {
        if editing != self.editing {
            self.editing = editing;
            self.searched = false;
        }
    }

    /// Whether the next step starts with a cutout that is not here.
    fn misses_cutout(&self) -> bool {
        let needed = self.ready().is_none() || self.editing;
        needed && self.cutout.is_none() && self.problem.is_none()
    }

    pub fn needs_cutout(&self) -> bool {
        self.misses_cutout() && self.searched
    }

    /// Whether it needs the effects, or a look at the cache.
    pub fn needs_quick_task(&self) -> bool {
        if self.cutout.is_none() {
            return self.misses_cutout() && !self.searched;
        }
        self.ready().is_none() && self.problem.is_none()
    }

    /// The finished sticker, unless something changed since then.
    pub fn ready(&self) -> Option<&FinishedSticker> {
        let (recipe, sticker) = self.finished.as_ref()?;
        (*recipe == self.recipe).then_some(sticker)
    }

    pub fn receive_memory(&mut self, memory: Memory) {
        match memory {
            Memory::Sticker(sticker) => {
                self.receive_sticker(self.recipe.clone(), Ok(sticker));
            }
            Memory::Cutout(cutout) => self.cutout = Some(cutout),
            Memory::Nothing => self.searched = true,
        }
    }

    /// Forgets the cutout, which takes many megabytes, once it is not needed.
    pub fn save_memory(&mut self) {
        if self.ready().is_some() {
            self.cutout = None;
            self.searched = false;
        }
    }

    pub fn receive_cutout(&mut self, cutout: Result<Arc<Cutout>>) {
        match cutout {
            Ok(cutout) => self.cutout = Some(cutout),
            Err(error) => self.problem = Some(format!("{error:#}")),
        }
    }

    pub fn receive_sticker(&mut self, recipe: Recipe, sticker: Result<FinishedSticker>) {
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
                self.finished = Some((recipe, sticker));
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
    let texture = TEXTURES
        .iter()
        .position(|&texture| texture == style.texture);
    let shadow = SHADOWS.iter().position(|&shadow| shadow == style.shadow);
    Choices {
        remove_background: has_background && treatment.method.is_some(),
        method: method.unwrap_or(0) as i32,
        keep_outline: options.keep_outline,
        denoise: treatment.reduce_noise,
        clean_colors: treatment.clean_colors,
        enlarge: treatment.enlarge,
        line: style.line as f32,
        line_color: to_slint_color(style.line_color),
        outline: style.outline as f32,
        texture: texture.unwrap_or(0) as i32,
        shadow: shadow.unwrap_or(0) as i32,
    }
}

pub fn name_of(file: &Path) -> String {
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

pub fn to_slint_color([r, g, b]: Rgb) -> Color {
    Color::from_rgb_u8(r, g, b)
}

pub fn from_slint_color(color: Color) -> Rgb {
    [color.red(), color.green(), color.blue()]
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
    use image::{GrayImage, Luma};
    use std::io::Cursor;

    fn sticker() -> Sticker {
        let opened = Opened {
            image: "abc".to_string(),
            preview: RgbaImage::new(10, 10),
            file: "cat.gif".into(),
            length: 5000,
            has_background: true,
        };
        Sticker::new(1, "cat".to_string(), opened)
    }

    #[test]
    fn choices_survive_the_round_trip() {
        let mut sticker = sticker();
        let mut choices = to_choices(&sticker.recipe.options, &sticker.recipe.style, true);
        choices.method = 2;
        choices.outline = 20.0;
        choices.shadow = 2;
        choices.texture = 3;
        choices.line_color = Color::from_rgb_u8(1, 2, 3);
        sticker.apply(&choices);

        assert_eq!(sticker.recipe.options.treatment.method, Some(Method::Isnet));
        assert_eq!(sticker.recipe.style.shadow, Shadow::Hard);
        assert_eq!(sticker.recipe.style.texture, Texture::Vinyl);
        assert!(sticker.recipe.options.timing.find_loop); // was not touched
        assert_eq!(
            to_choices(&sticker.recipe.options, &sticker.recipe.style, true),
            choices
        );
    }

    #[test]
    fn copied_options_leave_the_timing_alone() {
        let mut sticker = sticker();
        let mut other = Options::default();
        other.treatment.reduce_noise = true;
        sticker.copy_options(&other);

        assert!(sticker.recipe.options.treatment.reduce_noise);
        assert!(sticker.recipe.options.timing.find_loop);
    }

    #[test]
    fn corrections_can_be_undone() {
        let correction = |color| {
            let image = GrayImage::from_pixel(1024, 10, Luma([color]));
            let mut file = Cursor::new(Vec::new());
            image.write_to(&mut file, ImageFormat::Png).unwrap();
            Some(Arc::new(Correction::from_png(file.get_ref()).unwrap()))
        };
        let mut sticker = sticker();
        sticker.correct(correction(255));
        sticker.correct(correction(0));
        sticker.correct(correction(0)); // changes nothing

        sticker.undo_correction();
        assert_eq!(sticker.recipe.correction, correction(255));
        sticker.undo_correction();
        assert_eq!(sticker.recipe.correction, None);
        assert!(!sticker.can_undo());
    }

    #[test]
    fn correcting_asks_for_the_cutout() {
        let mut sticker = sticker();
        let finished = FinishedSticker {
            file: Vec::new(),
            image: RgbaImage::new(10, 10),
            animation: None,
        };
        sticker.receive_sticker(sticker.recipe.clone(), Ok(finished));
        assert!(!sticker.needs_quick_task());

        sticker.set_editing(true);
        assert!(sticker.needs_quick_task()); // first, it looks in the cache
        sticker.receive_memory(Memory::Nothing);
        assert!(!sticker.needs_quick_task() && sticker.needs_cutout());
    }
}
