//! Keeps on disk what takes long to make, so that the same image with the same
//! options never goes through the AI models twice.
//!
//! Everything here can be made again, so the person can delete the folder at
//! any time, and a problem while reading or writing is never an error: it only
//! means doing the work again.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use anyhow::{Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Change this when the same options start to give another result, so that the
/// old files are ignored.
const VERSION: u32 = 2;
/// When the folder gets larger than this, the files unused for the longest time
/// are deleted. In bytes.
const LIMIT: u64 = 1_000_000_000;

/// The contents of a cache file: the name and the content of each part.
pub type Parts = HashMap<String, Vec<u8>>;

/// Something that can be kept in the cache.
pub trait Cached: Sized {
    fn to_parts(&self) -> Result<Parts>;
    fn from_parts(parts: Parts) -> Result<Self>;
}

/// Copies of it share the same folder and the same switch.
#[derive(Clone)]
pub struct Cache {
    folder: PathBuf,
    limit: u64,
    /// When off, nothing is read or written, but what is there stays.
    on: Arc<AtomicBool>,
}

impl Cache {
    /// The cache of the current person, or `None` if the system has no place
    /// for it.
    pub fn open() -> Option<Self> {
        let folder = dirs::cache_dir()?.join("stickark");
        Some(Self {
            folder,
            limit: LIMIT,
            on: Arc::new(AtomicBool::new(true)),
        })
    }

    pub fn turn_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    pub fn load<T: Cached>(&self, key: &str) -> Option<T> {
        if !self.on.load(Ordering::Relaxed) {
            return None;
        }
        let path = self.path(key);
        let parts = read(&path).ok()?;
        let value = T::from_parts(parts).ok()?;
        // marks it as recently used
        if let Ok(file) = File::options().append(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(value)
    }

    pub fn store<T: Cached>(&self, key: &str, value: &T) {
        if !self.on.load(Ordering::Relaxed) {
            return;
        }
        let stored = value
            .to_parts()
            .and_then(|parts| write(&self.path(key), &parts))
            .and_then(|()| self.delete_oldest());
        if let Err(error) = stored {
            eprintln!("Could not write to the cache: {error:#}");
        }
    }

    fn path(&self, key: &str) -> PathBuf {
        self.folder.join(key).with_extension("zip")
    }

    /// Makes room if the folder went over the limit.
    fn delete_oldest(&self) -> Result<()> {
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            let data = entry.metadata()?;
            files.push((data.modified()?, data.len(), entry.path()));
        }
        files.sort();
        let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
        files.pop(); // the newest is the one just written
        for (_, size, path) in files {
            if total <= self.limit {
                break;
            }
            let _ = fs::remove_file(path); // another thread may have done it
            total -= size;
        }
        Ok(())
    }
}

/// A short name that is different for each different input.
pub fn key(input: &impl Serialize) -> String {
    let text = serde_json::to_string(&(VERSION, input)).expect("options are always valid JSON");
    hash(text.as_bytes())
}

/// The start of the SHA-256, which is more than enough to tell files apart.
pub fn hash(content: &[u8]) -> String {
    let digest = Sha256::digest(content);
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

fn read(path: &Path) -> Result<Parts> {
    let mut archive = ZipArchive::new(File::open(path)?)?;
    let mut parts = Parts::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        let mut content = Vec::new();
        file.read_to_end(&mut content)?;
        parts.insert(file.name()?.into_owned(), content);
    }
    Ok(parts)
}

fn write(path: &Path, parts: &Parts) -> Result<()> {
    fs::create_dir_all(path.parent().context("no folder")?)?;
    // an interrupted write must never look like a finished one
    let partial = path.with_extension("part");
    let mut zip = ZipWriter::new(File::create(&partial)?);
    // the images inside are already compressed
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, content) in parts {
        zip.start_file(name.as_str(), options)?;
        zip.write_all(content)?;
    }
    zip.finish()?;
    fs::rename(partial, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Cached for String {
        fn to_parts(&self) -> Result<Parts> {
            Ok([("text".to_string(), self.clone().into_bytes())].into())
        }

        fn from_parts(mut parts: Parts) -> Result<Self> {
            let text = parts.remove("text").context("no text")?;
            Ok(String::from_utf8(text)?)
        }
    }

    fn empty_cache(name: &str, limit: u64) -> Cache {
        let folder = std::env::temp_dir().join(format!("stickark-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        Cache {
            folder,
            limit,
            on: Arc::new(AtomicBool::new(true)),
        }
    }

    #[test]
    fn gives_back_what_was_stored() {
        let cache = empty_cache("store", LIMIT);
        cache.store("one", &"first".to_string());

        assert_eq!(cache.load::<String>("one").as_deref(), Some("first"));
        assert_eq!(cache.load::<String>("two"), None);

        // a damaged file is the same as no file
        fs::write(cache.path("one"), "not a zip").unwrap();
        assert_eq!(cache.load::<String>("one"), None);
        fs::remove_dir_all(cache.folder).unwrap();
    }

    #[test]
    fn turned_off_it_keeps_what_it_has_to_itself() {
        let cache = empty_cache("off", LIMIT);
        cache.store("one", &"first".to_string());
        let copy = cache.clone(); // as in another thread
        cache.turn_on(false);
        assert_eq!(copy.load::<String>("one"), None);
        copy.store("two", &"second".to_string());

        cache.turn_on(true);
        assert!(copy.load::<String>("one").is_some());
        assert_eq!(copy.load::<String>("two"), None);
        fs::remove_dir_all(cache.folder).unwrap();
    }

    #[test]
    fn deletes_what_was_not_used_for_the_longest_time() {
        let cache = empty_cache("limit", 2500);
        let long = "a".repeat(1000);
        for (key, age) in [("old", 100), ("used", 90)] {
            cache.store(key, &long);
            let file = File::options().append(true).open(cache.path(key)).unwrap();
            let time = SystemTime::now() - std::time::Duration::from_secs(age);
            file.set_modified(time).unwrap();
        }
        cache.store("new", &long);

        assert_eq!(cache.load::<String>("old"), None);
        assert!(cache.load::<String>("used").is_some());
        assert!(cache.load::<String>("new").is_some());
        fs::remove_dir_all(cache.folder).unwrap();
    }

    #[test]
    fn keys_depend_on_everything() {
        assert_eq!(key(&("a", 1)), key(&("a", 1)));
        assert_ne!(key(&("a", 1)), key(&("a", 2)));
        assert_eq!(key(&"a").len(), 32);
    }
}
