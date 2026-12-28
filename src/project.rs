//! A pack as the person left it: the images, and how to make a sticker of each.
//!
//! In the program, the images and the corrections are files in a folder, where
//! the name of each one comes from its content. To keep the pack or take it to
//! another computer, everything goes together in a `.stickark` file, which is a
//! ZIP. The cutouts are not there, since they are large and can be made again.

use std::collections::BTreeSet;
use std::fs;
use std::io::{Cursor, Seek, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::{ImageFormat, RgbaImage};
use serde::{Deserialize, Deserializer, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::cache::hash;
use crate::correction::Correction;
use crate::language::tr;
use crate::maker::Options;
use crate::session::write_whole;
use crate::sticker::Style;

/// The end of the name of a project file.
pub const EXTENSION: &str = "stickark";
/// Change this when older versions of the program would misread the file.
const VERSION: u32 = 1;
const CONTENTS: &str = "project.json";

/// A pack: the images and what to do with them.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)] // what is missing in a file of an older version
pub struct Project {
    /// The name of the pack.
    #[serde(alias = "titles", deserialize_with = "read_title")]
    pub title: String,
    pub author: String,
    pub stickers: Vec<SavedSticker>,
}

impl Project {
    /// The images and the corrections, by their names in the folder.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.stickers
            .iter()
            .flat_map(|sticker| [Some(&sticker.image), sticker.correction.as_ref()])
            .filter_map(|file| Some(file?.as_path()))
    }
}

/// The first versions had one pack of still stickers and another of animated
/// ones, each with its title.
fn read_title<'de, D: Deserializer<'de>>(file: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Now(String),
        Before([String; 2]),
    }
    Ok(match Saved::deserialize(file)? {
        Saved::Now(title) => title,
        Saved::Before([still, animated]) if still.is_empty() => animated,
        Saved::Before([still, _]) => still,
    })
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedSticker {
    /// The name of the file in the folder of images.
    pub image: PathBuf,
    pub name: String,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub style: Style,
    /// The file with what was corrected by hand, in the same folder.
    #[serde(default)]
    pub correction: Option<PathBuf>,
}

/// What is written in the project file. `P` is a borrowed project when writing.
#[derive(Serialize)]
struct Contents<P> {
    version: u32,
    #[serde(flatten)]
    project: P,
}

/// Writes a project file, with the images and the corrections of the folder.
pub fn write_project(
    destination: impl Write + Seek,
    project: &Project,
    images: &Path,
) -> Result<()> {
    let mut zip = ZipWriter::new(destination);
    let contents = Contents {
        version: VERSION,
        project,
    };
    zip.start_file(CONTENTS, SimpleFileOptions::default())?;
    zip.write_all(&serde_json::to_vec_pretty(&contents)?)?;

    // images are already compressed
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let files: BTreeSet<&Path> = project.files().collect(); // each one only once
    for name in files {
        let content = fs::read(images.join(name)).context(tr("could not read an image"))?;
        zip.start_file(name.to_string_lossy(), options)?;
        zip.write_all(&content)?;
    }
    zip.finish()?;
    Ok(())
}

/// Copies an image to the folder and returns where it went. The name comes from
/// the content, so the same image is never copied twice.
pub fn keep_image(images: &Path, original: &Path) -> Result<PathBuf> {
    let content = fs::read(original)?;
    let extension = original.extension().unwrap_or_default();
    let copy = images.join(hash(&content)).with_extension(extension);
    if !copy.exists() {
        write_whole(&copy, &content)?;
    }
    Ok(copy)
}

/// The same for an image that is not a file yet.
pub fn keep_new_image(images: &Path, image: &RgbaImage) -> Result<PathBuf> {
    let mut file = Cursor::new(Vec::new());
    image.write_to(&mut file, ImageFormat::Png)?;
    let path = images.join(hash(file.get_ref())).with_extension("png");
    write_whole(&path, file.get_ref())?;
    Ok(path)
}

/// Where a correction is kept.
pub fn correction_name(correction: &Correction) -> PathBuf {
    format!("{}.correction.png", correction.id()).into()
}

pub fn keep_correction(images: &Path, correction: &Correction) -> Result<()> {
    let path = images.join(correction_name(correction));
    if !path.exists() {
        write_whole(&path, &correction.to_png()?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shadow::Shadow;

    #[test]
    fn old_files_may_have_fewer_fields() {
        let text = r#"{"stickers": [{"image": "a.png", "name": "a", "style": {"line": 5}}]}"#;
        let project: Project = serde_json::from_str(text).unwrap();
        assert_eq!(project.stickers[0].style.line, 5);
        assert_eq!(project.stickers[0].style.outline, Style::default().outline);
        assert_eq!(project.stickers[0].options, Options::default());
    }

    #[test]
    fn there_used_to_be_two_titles() {
        let read = |titles: &str| {
            let text = format!(r#"{{"titles": {titles}}}"#);
            serde_json::from_str::<Project>(&text).unwrap().title
        };
        assert_eq!(read(r#"["Still", "Animated"]"#), "Still");
        assert_eq!(read(r#"["", "Animated"]"#), "Animated");
        let project: Project = serde_json::from_str(r#"{"title": "Oguri"}"#).unwrap();
        assert_eq!(project.title, "Oguri");
    }

    #[test]
    fn the_shadow_used_to_be_on_or_off() {
        let read = |shadow: &str| {
            let style: Style = serde_json::from_str(&format!(r#"{{"shadow": {shadow}}}"#)).unwrap();
            style.shadow
        };
        assert_eq!(read("true"), Shadow::Soft);
        assert_eq!(read("false"), Shadow::None);
        assert_eq!(read(r#""hard""#), Shadow::Hard);
    }

    /// A folder of images for one test.
    fn empty_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("stickark-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn saved(image: &str) -> SavedSticker {
        SavedSticker {
            image: image.into(),
            name: "cat".to_string(),
            options: Options::default(),
            style: Style::default(),
            correction: None,
        }
    }

    #[test]
    fn the_file_has_each_image_once() {
        let folder = empty_folder("write");
        fs::write(folder.join("a.png"), "first").unwrap();
        fs::write(folder.join("b.gif"), "second").unwrap();
        let project = Project {
            stickers: vec![saved("a.png"), saved("b.gif"), saved("a.png")],
            ..Project::default()
        };
        let mut file = Cursor::new(Vec::new());
        write_project(&mut file, &project, &folder).unwrap();

        let zip = zip::ZipArchive::new(file).unwrap();
        let names: Vec<String> = zip
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        assert_eq!(names, ["project.json", "a.png", "b.gif"]);
        fs::remove_dir_all(&folder).unwrap();
        assert!(write_project(Cursor::new(Vec::new()), &project, &folder).is_err());
    }
}
