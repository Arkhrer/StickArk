//! Puts stickers together in a `.wastickers` file, which sticker apps on the
//! phone can add to WhatsApp.
//!
//! It is a ZIP file with the title, the author, an icon and the stickers.
//!
//! In WhatsApp, either all the stickers of a pack are animated or none is. To
//! mix them, the still ones become animations in which nothing moves.

use std::borrow::Cow;
use std::io::{Cursor, Seek, Write};
use std::ops::RangeInclusive;

use anyhow::{Context, Result, ensure};
use image::imageops::{self, FilterType};
use image::{ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::cache::{Cached, Parts};
use crate::language::{tr, tr_with};
use crate::webp::{animate_still, encode_within};

/// WhatsApp only accepts packs with this many stickers.
const PACK_SIZE: RangeInclusive<usize> = 3..=30;
/// WhatsApp refuses files larger than these, in bytes.
const MAX_STICKER_BYTES: usize = 100_000;
const MAX_ICON_BYTES: usize = 50_000;
const ICON_SIZE: u32 = 96;
/// The time of each frame when a still sticker becomes animated, in
/// milliseconds.
const STILL_FRAME: u32 = 1000;

/// What appears on the phone about a pack.
pub struct PackInfo {
    title: String,
    author: String,
}

impl PackInfo {
    /// Checks everything that can go wrong before any slow work starts.
    pub fn new(title: &str, author: &str, stickers: usize) -> Result<Self> {
        let (title, author) = (title.trim(), author.trim());
        ensure!(!title.is_empty(), tr("the pack needs a title"));
        ensure!(!author.is_empty(), tr("the pack needs an author"));
        ensure!(
            PACK_SIZE.contains(&stickers),
            tr_with(
                "a pack takes from {} to {} stickers, not {}",
                &[PACK_SIZE.start(), PACK_SIZE.end(), &stickers]
            )
        );
        Ok(Self {
            title: title.to_string(),
            author: author.to_string(),
        })
    }

    pub fn file_name(&self) -> String {
        file_name(&self.title)
    }
}

/// A title without what file systems refuse.
pub fn file_name(title: &str) -> String {
    let forbidden = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
    title.trim().replace(forbidden, "-")
}

/// A sticker ready for WhatsApp.
#[derive(Clone)]
pub struct FinishedSticker {
    /// The contents of the .webp file.
    pub file: Vec<u8>,
    /// The image before being compressed; in animations, the first frame.
    pub image: RgbaImage,
    /// `None` in still stickers.
    pub animation: Option<AnimationInfo>,
}

const STICKER: &str = "sticker.webp";
const ANIMATION: &str = "animation.json";

impl Cached for FinishedSticker {
    fn to_parts(&self) -> Result<Parts> {
        Ok([
            (STICKER.to_string(), self.file.clone()),
            (ANIMATION.to_string(), serde_json::to_vec(&self.animation)?),
        ]
        .into())
    }

    fn from_parts(mut parts: Parts) -> Result<Self> {
        let file = parts.remove(STICKER).context("incomplete")?;
        let animation = parts.remove(ANIMATION).context("incomplete")?;
        Ok(Self {
            image: image::load_from_memory(&file)?.into_rgba8(),
            file,
            animation: serde_json::from_slice(&animation)?,
        })
    }
}

/// Below this quality, a person may prefer a shorter animation.
pub const LOW_QUALITY: usize = 40;

/// How an animation turned out.
#[derive(Clone, Deserialize, Serialize)]
pub struct AnimationInfo {
    /// The part of the original that was used, in milliseconds.
    pub start: u32,
    pub end: u32,
    /// Frames per second.
    pub rate: f64,
    /// From 0 to 100.
    pub quality: usize,
}

impl FinishedSticker {
    pub fn still(image: RgbaImage) -> Result<Self> {
        let file =
            encode_within(&image, MAX_STICKER_BYTES).context(tr("it does not fit in 100 KB"))?;
        Ok(Self {
            file,
            image,
            animation: None,
        })
    }

    /// The file for a pack of animated stickers. `Cow` is a borrow when there is
    /// nothing to change, and a new value when there is.
    fn animated_file(&self) -> Result<Cow<'_, [u8]>> {
        if self.animation.is_some() {
            return Ok(Cow::Borrowed(&self.file));
        }
        let file = animate_still(&self.file, STILL_FRAME)
            .context(tr("could not put a still sticker in an animated pack"))?;
        Ok(Cow::Owned(file))
    }
}

/// Writes the pack. The first sticker becomes its icon.
pub fn write_pack(
    destination: impl Write + Seek,
    info: &PackInfo,
    stickers: &[&FinishedSticker],
) -> Result<()> {
    let first = stickers.first().context(tr("the pack is empty"))?;
    let icon = encode_icon(&first.image)?;
    let animated = stickers.iter().any(|sticker| sticker.animation.is_some());

    let mut zip = ZipWriter::new(destination);
    let mut add = |name: &str, content: &[u8]| -> Result<()> {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(content)?;
        Ok(())
    };
    add("title.txt", info.title.as_bytes())?;
    add("author.txt", info.author.as_bytes())?;
    add("cover.png", &icon)?;
    for (number, sticker) in (1..).zip(stickers) {
        let file = if animated {
            sticker.animated_file()?
        } else {
            Cow::Borrowed(&sticker.file[..])
        };
        add(&format!("{number:02}.webp"), &file)?;
    }
    zip.finish()?;
    Ok(())
}

fn encode_icon(sticker: &RgbaImage) -> Result<Vec<u8>> {
    let icon = imageops::resize(sticker, ICON_SIZE, ICON_SIZE, FilterType::Lanczos3);
    let mut file = Vec::new();
    icon.write_to(&mut Cursor::new(&mut file), ImageFormat::Png)?;
    ensure!(
        file.len() <= MAX_ICON_BYTES,
        tr("the icon does not fit in 50 KB")
    );
    Ok(file)
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::webp::encode_animation;
    use image::Rgba;
    use image::codecs::webp::WebPDecoder;
    use zip::ZipArchive;

    #[test]
    fn pack_has_everything_the_apps_expect() {
        let sticker = |red| {
            let image = RgbaImage::from_pixel(512, 512, Rgba([red, 60, 60, 255]));
            FinishedSticker::still(image).unwrap()
        };
        let info = PackInfo::new(" Oguri ", "Ark", 3).unwrap();
        let mut file = Cursor::new(Vec::new());
        let stickers = [sticker(10), sticker(20), sticker(30)];
        write_pack(&mut file, &info, &stickers.each_ref()).unwrap();

        let mut zip = ZipArchive::new(file).unwrap();
        let names: Vec<String> = zip
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        assert_eq!(
            names,
            [
                "title.txt",
                "author.txt",
                "cover.png",
                "01.webp",
                "02.webp",
                "03.webp"
            ]
        );

        let mut title = String::new();
        zip.by_name("title.txt")
            .unwrap()
            .read_to_string(&mut title)
            .unwrap();
        assert_eq!(title, "Oguri");

        let mut icon = Vec::new();
        zip.by_name("cover.png")
            .unwrap()
            .read_to_end(&mut icon)
            .unwrap();
        let icon = image::load_from_memory(&icon).unwrap();
        assert_eq!((icon.width(), icon.height()), (96, 96));
    }

    #[test]
    fn still_stickers_only_change_beside_an_animated_one() {
        let image = |red| RgbaImage::from_pixel(512, 512, Rgba([red, 60, 60, 255]));
        let still = FinishedSticker::still(image(10)).unwrap();
        let animated = FinishedSticker {
            file: encode_animation(&[&image(10), &image(200)], &[100, 100], 80.0).unwrap(),
            image: image(10),
            animation: Some(AnimationInfo {
                start: 0,
                end: 200,
                rate: 10.0,
                quality: 80,
            }),
        };
        let first_file = |stickers: &[&FinishedSticker]| {
            let mut file = Cursor::new(Vec::new());
            let info = PackInfo::new("Oguri", "Ark", 3).unwrap();
            write_pack(&mut file, &info, stickers).unwrap();
            let mut content = Vec::new();
            let mut zip = ZipArchive::new(file).unwrap();
            let mut sticker = zip.by_name("01.webp").unwrap();
            sticker.read_to_end(&mut content).unwrap();
            content
        };
        let moves = |file: &[u8]| {
            let decoder = WebPDecoder::new(Cursor::new(file)).unwrap();
            decoder.has_animation()
        };

        assert_eq!(first_file(&[&still, &still, &still]), still.file);
        assert!(moves(&first_file(&[&still, &animated, &still])));
        assert_eq!(first_file(&[&animated, &still, &still]), animated.file);
    }

    #[test]
    fn refuses_what_whatsapp_would_refuse() {
        assert!(PackInfo::new("Title", "Author", 2).is_err());
        assert!(PackInfo::new("Title", "Author", 31).is_err());
        assert!(PackInfo::new("  ", "Author", 5).is_err());
        assert!(PackInfo::new("Title", "", 5).is_err());
        assert!(PackInfo::new("Title", "Author", 30).is_ok());
    }
}
