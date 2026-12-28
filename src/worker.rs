//! Does the work away from the window, which would freeze if it had to wait.
//!
//! There are two threads. One runs the AI models, which take seconds; the other
//! opens files and draws the effects, so that a change in the outline does not
//! have to wait for the models. Each one does a single task at a time, and it
//! is the window that decides which one is next.
//!
//! Two things have a thread of their own: pasting, since what was copied comes
//! from another program, which may take long to answer, and saving for Discord,
//! which may take long with many animations.

use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::{Context, Result, anyhow, bail};
use image::RgbaImage;

use crate::cache::{self, Cache};
use crate::clipboard::{self, Copied};
use crate::discord;
use crate::engine::{Processor, Report};
use crate::entry::name_of;
use crate::film::Film;
use crate::language::tr;
use crate::maker::{Cutout, Maker, Recipe, Source};
use crate::pack::FinishedSticker;
use crate::project::{keep_image, keep_new_image};
use crate::strip::Strip;
use crate::timing::frame_index;

struct CutTask {
    id: i32,
    file: PathBuf,
    recipe: Recipe,
    processor: Processor,
}

enum QuickTask {
    Open {
        file: PathBuf,
        /// The folder that receives a copy of the image, if any.
        keep_in: Option<PathBuf>,
    },
    Recall {
        id: i32,
        recipe: Recipe,
        cutout_only: bool,
    },
    Unroll {
        id: i32,
        file: PathBuf,
    },
    Extract {
        file: PathBuf,
        moment: u32,
        folder: PathBuf,
        name: String,
    },
    Dress {
        id: i32,
        cutout: Arc<Cutout>,
        recipe: Recipe,
    },
}

/// What the threads have to say.
pub enum News {
    Opened(Result<Opened>),
    Recalled(i32, Recipe, Memory),
    Unrolled(i32, Result<Strip>),
    /// Where a frame was saved, and the name for its sticker.
    Extracted(String, Result<PathBuf>),
    /// The images that were copied, each with the name for its sticker.
    Pasted(Result<Vec<(String, PathBuf)>>),
    /// Where stickers for Discord were saved, and which files lost the end of
    /// the animation.
    SavedForDiscord(PathBuf, Result<Vec<PathBuf>>),
    Progress(String),
    CutOut(i32, Result<Arc<Cutout>>),
    Dressed {
        id: i32,
        cutout: Arc<Cutout>,
        recipe: Recipe,
        sticker: Result<FinishedSticker>,
    },
}

/// What the cache had about a sticker.
pub enum Memory {
    Sticker(FinishedSticker),
    Cutout(Arc<Cutout>),
    Nothing,
}

pub struct Opened {
    /// Where the image is: the copy, or the original without one.
    pub file: PathBuf,
    /// Identifies the image by its content.
    pub image: String,
    pub preview: RgbaImage,
    /// In milliseconds; 0 for a still image.
    pub length: u32,
    pub has_background: bool,
}

pub struct Workers {
    cut: Sender<CutTask>,
    quick: Sender<QuickTask>,
    cancel: Arc<AtomicBool>,
    cache: Option<Cache>,
    tell: Arc<dyn Fn(News) + Send + Sync>,
}

impl Workers {
    /// Starts the threads. They end when this goes away.
    ///
    /// `tell` is called from all of them, whenever there is news.
    pub fn start(tell: impl Fn(News) + Send + Sync + 'static) -> Self {
        let tell = Arc::new(tell);
        let cancel = Arc::new(AtomicBool::new(false));
        let (cut, cut_tasks) = mpsc::channel();
        let (quick, quick_tasks) = mpsc::channel();
        let cache = Cache::open();

        thread::spawn({
            let (tell, cancel, cache) = (tell.clone(), cancel.clone(), cache.clone());
            move || run_models(cut_tasks, cancel, cache, tell)
        });
        thread::spawn({
            let (tell, cache) = (tell.clone(), cache.clone());
            move || run_quick_tasks(quick_tasks, cache, tell)
        });
        Self {
            cut,
            quick,
            cancel,
            cache,
            tell,
        }
    }

    /// Whether to keep the results on disk, from the next task on.
    pub fn use_cache(&self, on: bool) {
        if let Some(cache) = &self.cache {
            cache.turn_on(on);
        }
    }

    /// Makes a cutout. Wait for its `News::CutOut` before asking for another.
    pub fn cut_out(&self, id: i32, file: PathBuf, recipe: Recipe, processor: Processor) {
        self.cancel.store(false, Ordering::Relaxed);
        // sending only fails if the thread is gone, and then nobody is waiting
        let _ = self.cut.send(CutTask {
            id,
            file,
            recipe,
            processor,
        });
    }

    /// Interrupts the current cutout as soon as possible.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn open(&self, file: PathBuf, keep_in: Option<PathBuf>) {
        let _ = self.quick.send(QuickTask::Open { file, keep_in });
    }

    /// Looks for the sticker, or at least its cutout, in the cache.
    pub fn recall(&self, id: i32, recipe: Recipe, cutout_only: bool) {
        let _ = self.quick.send(QuickTask::Recall {
            id,
            recipe,
            cutout_only,
        });
    }

    /// Reads the frames of an animation, to show them in the timeline.
    pub fn unroll(&self, id: i32, file: PathBuf) {
        let _ = self.quick.send(QuickTask::Unroll { id, file });
    }

    /// Saves the frame of a moment, in milliseconds, as an image in a folder.
    pub fn extract(&self, file: PathBuf, moment: u32, folder: PathBuf, name: String) {
        let _ = self.quick.send(QuickTask::Extract {
            file,
            moment,
            folder,
            name,
        });
    }

    /// Reads what was copied in another program. An image that is not a file yet
    /// is saved in the folder.
    pub fn paste(&self, folder: PathBuf) {
        let tell = self.tell.clone();
        thread::spawn(move || tell(News::Pasted(attempt(|| paste(&folder)))));
    }

    /// Converts stickers and writes each one in its file, all inside
    /// `destination`, or a single one that is `destination` itself.
    pub fn save_for_discord(
        &self,
        destination: PathBuf,
        stickers: Vec<(PathBuf, FinishedSticker)>,
    ) {
        let tell = self.tell.clone();
        thread::spawn(move || {
            let shortened = attempt(|| {
                let files = discord::save_all(&stickers)?;
                Ok(files.into_iter().map(Path::to_path_buf).collect())
            });
            tell(News::SavedForDiscord(destination, shortened));
        });
    }

    pub fn dress(&self, id: i32, cutout: Arc<Cutout>, recipe: Recipe) {
        let _ = self.quick.send(QuickTask::Dress { id, cutout, recipe });
    }
}

fn run_models(
    tasks: Receiver<CutTask>,
    cancel: Arc<AtomicBool>,
    cache: Option<Cache>,
    tell: Arc<impl Fn(News) + Send + Sync + 'static>,
) {
    let report: Report = Arc::new({
        let tell = tell.clone();
        move |task: &str, done, total| {
            if cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            let text = match total {
                0 | 1 => format!("{task}…"),
                _ => format!("{task}: {done}/{total}"),
            };
            tell(News::Progress(text));
            Ok(())
        }
    });
    let mut maker = Maker::new(Processor::GraphicsCard, report).with_cache(cache.clone());
    for CutTask {
        id,
        file,
        recipe,
        processor,
    } in tasks
    {
        maker.use_processor(processor);
        let cutout = attempt(|| maker.cut_out(Source::open(&file)?, &recipe));
        if let (Some(cache), Ok(cutout)) = (&cache, &cutout) {
            cache.store(&recipe.cutout_key(), cutout);
        }
        tell(News::CutOut(id, cutout.map(Arc::new)));
    }
}

fn run_quick_tasks(tasks: Receiver<QuickTask>, cache: Option<Cache>, tell: Arc<impl Fn(News)>) {
    for task in tasks {
        tell(match task {
            QuickTask::Open { file, keep_in } => {
                News::Opened(attempt(|| open(file, keep_in.as_deref())))
            }
            QuickTask::Recall {
                id,
                recipe,
                cutout_only,
            } => {
                let memory = cache.as_ref();
                let memory = memory.map(|cache| recall(cache, &recipe, cutout_only));
                News::Recalled(id, recipe, memory.unwrap_or(Memory::Nothing))
            }
            QuickTask::Unroll { id, file } => News::Unrolled(id, attempt(|| Strip::open(&file))),
            QuickTask::Extract {
                file,
                moment,
                folder,
                name,
            } => News::Extracted(name, attempt(|| extract(&file, moment, &folder))),
            QuickTask::Dress { id, cutout, recipe } => {
                let sticker = attempt(|| cutout.dress(&recipe.style, recipe.correction.as_deref()));
                if let (Some(cache), Ok(sticker)) = (&cache, &sticker) {
                    cache.store(&recipe.sticker_key(), sticker);
                }
                News::Dressed {
                    id,
                    cutout,
                    recipe,
                    sticker,
                }
            }
        });
    }
}

fn recall(cache: &Cache, recipe: &Recipe, cutout_only: bool) -> Memory {
    if !cutout_only && let Some(sticker) = cache.load(&recipe.sticker_key()) {
        return Memory::Sticker(sticker);
    }
    match cache.load(&recipe.cutout_key()) {
        Some(cutout) => Memory::Cutout(Arc::new(cutout)),
        None => Memory::Nothing,
    }
}

fn extract(file: &Path, moment: u32, folder: &Path) -> Result<PathBuf> {
    let film = Film::open(file)?.context(tr("the image is not animated"))?;
    let frame = &film.frames[frame_index(&film.durations(), moment)];
    keep_new_image(folder, &frame.image)
}

fn paste(folder: &Path) -> Result<Vec<(String, PathBuf)>> {
    Ok(match clipboard::read()? {
        Copied::Files(files) => files
            .into_iter()
            .map(|file| (name_of(&file), file))
            .collect(),
        Copied::Image(image) => {
            let file = keep_new_image(folder, &image).context(tr("could not keep the image"))?;
            vec![(tr("Pasted image").to_string(), file)]
        }
    })
}

fn open(file: PathBuf, keep_in: Option<&Path>) -> Result<Opened> {
    let source = Source::open(&file)?;
    let file = match keep_in {
        Some(folder) => keep_image(folder, &file).context(tr("could not copy the image"))?,
        None => file,
    };
    Ok(Opened {
        image: cache::hash(&fs::read(&file)?),
        file,
        preview: source.preview(),
        length: source.length(),
        has_background: source.has_background(),
    })
}

/// Turns a crash into an ordinary error. Otherwise the thread would end and the
/// window would wait for its answer forever.
fn attempt<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    panic::catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| {
        Err(anyhow!(tr(
            "something went wrong; the terminal has the details"
        )))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maker::Options;
    use crate::sticker::Style;
    use std::time::Duration;

    #[test]
    fn a_crash_becomes_an_error() {
        assert!(attempt(|| -> Result<()> { panic!("on purpose") }).is_err());
        assert_eq!(attempt(|| Ok(5)).unwrap(), 5);
    }

    #[test]
    fn problems_come_back_as_news() {
        let (sender, news) = mpsc::channel();
        let workers = Workers::start(move |item| sender.send(item).unwrap());
        workers.open("missing.png".into(), None);
        let recipe = Recipe {
            image: "missing".to_string(),
            options: Options::default(),
            style: Style::default(),
            correction: None,
        };
        workers.cut_out(7, "missing.png".into(), recipe, Processor::Cpu);

        let wait = || news.recv_timeout(Duration::from_secs(10)).unwrap();
        for item in [wait(), wait()] {
            match item {
                News::Opened(result) => assert!(result.is_err()),
                News::CutOut(id, result) => assert!(id == 7 && result.is_err()),
                _ => panic!("unexpected news"),
            }
        }
    }
}
