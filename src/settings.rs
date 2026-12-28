//! Remembers what the person chose about the program itself. The session is
//! another file, about the stickers.
//!
//! `Settings` is defined in ui/settings.slint, together with its window.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::language::tr;
use crate::session::write_whole;
use crate::window::Settings;

/// The settings of last time, or the standard ones.
pub fn load() -> Settings {
    path()
        .and_then(|path| Ok(fs::read(path)?))
        .map(|text| parse(&text))
        .unwrap_or_default()
}

pub fn save(settings: &Settings) -> Result<()> {
    let path = path()?;
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    write_whole(&path, &serde_json::to_vec_pretty(settings)?)
}

fn path() -> Result<PathBuf> {
    let folder = dirs::data_dir().context(tr("could not find the folder for user data"))?;
    Ok(folder.join("stickark/settings.json"))
}

/// A damaged file is not worth an error: there is little to choose again.
fn parse(text: &[u8]) -> Settings {
    serde_json::from_slice(text).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::{LanguageChoice, Look};

    #[test]
    fn comes_back_the_same() {
        let settings = Settings {
            look: Look::NothingNeutro,
            language: LanguageChoice::Portuguese,
            cpu_only: true,
            no_cache: true,
        };
        let text = serde_json::to_vec(&settings).unwrap();
        assert_eq!(parse(&text), settings);
    }

    #[test]
    fn what_is_missing_is_standard() {
        let settings = parse(br#"{"look": "nothing-neutro"}"#);
        assert_eq!(settings.look, Look::NothingNeutro);
        assert_eq!(settings.language, LanguageChoice::System);
        assert!(!settings.cpu_only && !settings.no_cache);
        assert_eq!(parse(b"{ damaged"), Settings::default());
    }
}
