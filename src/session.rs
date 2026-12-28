//! Remembers what was in the window, to open it the same way next time.
//!
//! The images are copied, so the person can move or delete the originals. Unlike
//! the cache, nothing here can be made again.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use image::{ImageFormat, RgbaImage};
use serde::{Deserialize, Deserializer, Serialize};

use crate::cache::hash;
use crate::correction::Correction;
use crate::language::tr;
use crate::maker::Options;
use crate::sticker::Style;

const SESSION: &str = "session.json";
const BROKEN: &str = "session.broken.json";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)] // what is missing in a file of an older version
pub struct Session {
    /// The name of the pack.
    #[serde(alias = "titles", deserialize_with = "read_title")]
    pub title: String,
    pub author: String,
    pub stickers: Vec<SavedSticker>,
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

/// The folder where the session is kept.
pub struct Storage {
    folder: PathBuf,
    /// Two windows would erase the work of each other, so only one of them may
    /// have this file locked. The system unlocks it when the program ends.
    _lock: File,
}

impl Storage {
    pub fn open() -> Result<Self> {
        let folder = dirs::data_dir().context(tr("could not find the folder for user data"))?;
        Self::in_folder(folder.join("stickark"))
    }

    fn in_folder(folder: PathBuf) -> Result<Self> {
        fs::create_dir_all(folder.join("images"))?;
        let lock = File::create(folder.join("session.lock"))?;
        ensure!(
            lock.try_lock().is_ok(),
            tr("another window is already open; this one will not be remembered")
        );
        Ok(Self {
            folder,
            _lock: lock,
        })
    }

    pub fn images(&self) -> PathBuf {
        self.folder.join("images")
    }

    /// The last session, or an empty one the first time.
    pub fn load(&self) -> Result<Session> {
        let path = self.folder.join(SESSION);
        if !path.exists() {
            return Ok(Session::default());
        }
        let session = fs::read(&path)
            .map_err(anyhow::Error::from)
            .and_then(|text| Ok(serde_json::from_slice(&text)?));
        if session.is_err() {
            // it may still be possible to recover something by hand
            let _ = fs::rename(&path, self.folder.join(BROKEN));
        }
        session.context(tr("could not read the last session"))
    }

    pub fn save(&self, session: &Session) -> Result<()> {
        write_whole(
            &self.folder.join(SESSION),
            &serde_json::to_vec_pretty(session)?,
        )
    }

    /// Deletes the images that no sticker uses anymore.
    pub fn delete_unused(&self, session: &Session) -> Result<()> {
        if self.folder.join(BROKEN).exists() {
            return Ok(()); // someone may still want to recover that session
        }
        let used: HashSet<_> = session
            .stickers
            .iter()
            .flat_map(|sticker| [Some(&sticker.image), sticker.correction.as_ref()])
            .filter_map(|file| file?.file_name())
            .collect();
        for entry in fs::read_dir(self.images())? {
            let entry = entry?;
            if !used.contains(entry.file_name().as_os_str()) {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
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

/// Writes beside the file and then replaces it, so that it is never left
/// incomplete if the program or the computer stops in the middle.
pub fn write_whole(path: &Path, content: &[u8]) -> Result<()> {
    let partial = path.with_extension("part");
    fs::write(&partial, content)?;
    fs::rename(&partial, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shadow::Shadow;

    fn empty_storage(name: &str) -> Storage {
        let folder = std::env::temp_dir().join(format!("stickark-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        Storage::in_folder(folder).unwrap()
    }

    fn saved(image: PathBuf) -> SavedSticker {
        SavedSticker {
            image,
            name: "cat".to_string(),
            options: Options::default(),
            style: Style::default(),
            correction: None,
        }
    }

    #[test]
    fn comes_back_the_same() {
        let storage = empty_storage("same");
        assert_eq!(storage.load().unwrap(), Session::default());

        let mut session = Session {
            author: "Ark".to_string(),
            stickers: vec![saved("images/cat.png".into())],
            ..Session::default()
        };
        session.stickers[0].style.outline = 20;
        storage.save(&session).unwrap();
        assert_eq!(storage.load().unwrap(), session);
        fs::remove_dir_all(&storage.folder).unwrap();
    }

    #[test]
    fn a_broken_file_is_kept_aside() {
        let storage = empty_storage("broken");
        fs::write(storage.folder.join(SESSION), "{ not json").unwrap();

        assert!(storage.load().is_err());
        assert!(storage.folder.join(BROKEN).exists());
        assert_eq!(storage.load().unwrap(), Session::default());
        fs::remove_dir_all(&storage.folder).unwrap();
    }

    #[test]
    fn old_files_may_have_fewer_fields() {
        let text = r#"{"stickers": [{"image": "a.png", "name": "a", "style": {"line": 5}}]}"#;
        let session: Session = serde_json::from_str(text).unwrap();
        assert_eq!(session.stickers[0].style.line, 5);
        assert_eq!(session.stickers[0].style.outline, Style::default().outline);
        assert_eq!(session.stickers[0].options, Options::default());
    }

    #[test]
    fn there_used_to_be_two_titles() {
        let read = |titles: &str| {
            let text = format!(r#"{{"titles": {titles}}}"#);
            serde_json::from_str::<Session>(&text).unwrap().title
        };
        assert_eq!(read(r#"["Still", "Animated"]"#), "Still");
        assert_eq!(read(r#"["", "Animated"]"#), "Animated");
        let session: Session = serde_json::from_str(r#"{"title": "Oguri"}"#).unwrap();
        assert_eq!(session.title, "Oguri");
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

    #[test]
    fn only_unused_images_are_deleted() {
        let storage = empty_storage("images");
        let correction = storage.images().join("first.correction.png");
        fs::write(&correction, "").unwrap();
        let [first, second] = ["first.png", "second.png"].map(|name| {
            let original = storage.folder.join(name);
            fs::write(&original, name).unwrap();
            keep_image(&storage.images(), &original).unwrap()
        });
        let session = Session {
            stickers: vec![SavedSticker {
                correction: Some("first.correction.png".into()),
                ..saved(first.clone())
            }],
            ..Session::default()
        };
        storage.delete_unused(&session).unwrap();

        assert!(first.exists() && correction.exists());
        assert!(!second.exists());
        fs::remove_dir_all(&storage.folder).unwrap();
    }

    #[test]
    fn a_second_window_does_not_touch_the_session() {
        let storage = empty_storage("lock");
        assert!(Storage::in_folder(storage.folder.clone()).is_err());
        fs::remove_dir_all(&storage.folder).unwrap();
    }
}
