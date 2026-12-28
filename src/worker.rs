//! Does the work away from the window, which would freeze if it had to wait.
//!
//! There are two threads. One runs the AI models, which take seconds; the other
//! opens files and draws the effects, so that a change in the outline does not
//! have to wait for the models. Each one does a single task at a time, and it
//! is the window that decides which one is next.

use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::{Result, anyhow, bail};
use image::RgbaImage;

use crate::engine::{Processor, Report};
use crate::maker::{Cutout, Maker, Options, Source};
use crate::pack::FinishedSticker;
use crate::sticker::Style;

struct CutTask {
    id: i32,
    file: PathBuf,
    options: Options,
}

enum QuickTask {
    Open(PathBuf),
    Dress {
        id: i32,
        cutout: Arc<Cutout>,
        style: Style,
    },
}

/// What the threads have to say.
pub enum News {
    Opened(PathBuf, Result<Opened>),
    Progress(String),
    CutOut(i32, Result<Arc<Cutout>>),
    Dressed {
        id: i32,
        cutout: Arc<Cutout>,
        style: Style,
        sticker: Result<FinishedSticker>,
    },
}

pub struct Opened {
    pub preview: RgbaImage,
    /// In milliseconds; 0 for a still image.
    pub length: u32,
    pub has_background: bool,
}

pub struct Workers {
    cut: Sender<CutTask>,
    quick: Sender<QuickTask>,
    cancel: Arc<AtomicBool>,
}

impl Workers {
    /// Starts the threads. They end when this goes away.
    ///
    /// `tell` is called from both of them, whenever there is news.
    pub fn start(tell: impl Fn(News) + Send + Sync + 'static) -> Self {
        let tell = Arc::new(tell);
        let cancel = Arc::new(AtomicBool::new(false));
        let (cut, cut_tasks) = mpsc::channel();
        let (quick, quick_tasks) = mpsc::channel();

        thread::spawn({
            let (tell, cancel) = (tell.clone(), cancel.clone());
            move || run_models(cut_tasks, cancel, tell)
        });
        thread::spawn(move || run_quick_tasks(quick_tasks, tell));
        Self { cut, quick, cancel }
    }

    /// Makes a cutout. Wait for its `News::CutOut` before asking for another.
    pub fn cut_out(&self, id: i32, file: PathBuf, options: Options) {
        self.cancel.store(false, Ordering::Relaxed);
        // sending only fails if the thread is gone, and then nobody is waiting
        let _ = self.cut.send(CutTask { id, file, options });
    }

    /// Interrupts the current cutout as soon as possible.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn open(&self, file: PathBuf) {
        let _ = self.quick.send(QuickTask::Open(file));
    }

    pub fn dress(&self, id: i32, cutout: Arc<Cutout>, style: Style) {
        let _ = self.quick.send(QuickTask::Dress { id, cutout, style });
    }
}

fn run_models(
    tasks: Receiver<CutTask>,
    cancel: Arc<AtomicBool>,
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
    let mut maker = Maker::new(Processor::GraphicsCard, report);
    for CutTask { id, file, options } in tasks {
        let cutout = attempt(|| maker.cut_out(Source::open(&file)?, &options));
        tell(News::CutOut(id, cutout.map(Arc::new)));
    }
}

fn run_quick_tasks(tasks: Receiver<QuickTask>, tell: Arc<impl Fn(News)>) {
    for task in tasks {
        tell(match task {
            QuickTask::Open(file) => {
                let opened = attempt(|| open(&file));
                News::Opened(file, opened)
            }
            QuickTask::Dress { id, cutout, style } => {
                let sticker = attempt(|| cutout.dress(&style));
                News::Dressed {
                    id,
                    cutout,
                    style,
                    sticker,
                }
            }
        });
    }
}

fn open(file: &Path) -> Result<Opened> {
    let source = Source::open(file)?;
    Ok(Opened {
        preview: source.preview(),
        length: source.length(),
        has_background: source.has_background(),
    })
}

/// Turns a crash into an ordinary error. Otherwise the thread would end and the
/// window would wait for its answer forever.
fn attempt<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    panic::catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| {
        Err(anyhow!(
            "something went wrong; the terminal has the details"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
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
        workers.open("missing.png".into());
        workers.cut_out(7, "missing.png".into(), Options::default());

        let wait = || news.recv_timeout(Duration::from_secs(10)).unwrap();
        for item in [wait(), wait()] {
            match item {
                News::Opened(_, result) => assert!(result.is_err()),
                News::CutOut(id, result) => assert!(id == 7 && result.is_err()),
                _ => panic!("unexpected news"),
            }
        }
    }
}
