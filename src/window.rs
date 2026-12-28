//! The window. What it shows is described in the `ui` folder; here is what
//! happens when the person uses it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use image::{ImageFormat, RgbaImage, imageops};
use rfd::AsyncFileDialog;
use slint::{
    ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel,
};

use crate::background::Method;
use crate::maker::{Cutout, Options};
use crate::pack::{FinishedSticker, PackInfo, write_pack};
use crate::picture::Treatment;
use crate::player::Player;
use crate::sticker::Style;
use crate::worker::{News, Opened, Workers};

slint::include_modules!(); // the code generated from ui/main.slint

const EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];
/// In the order of the list in ui/options.slint.
const METHODS: [Method; 4] = [Method::Ben3, Method::Birefnet, Method::Isnet, Method::Vote];
const THUMBNAIL_SIZE: u32 = 128;
/// Longer animations start with their best loop, in milliseconds.
const SHORT_ANIMATION: u32 = 3000;

/// Opens the window with some images and waits until it is closed.
pub fn run(files: &[PathBuf]) -> Result<()> {
    let window = MainWindow::new()?;
    let app = Rc::new(RefCell::new(App::new(&window)));
    app.borrow_mut().add(files);

    // every action does the same: changes the app and updates the window
    let action = |change: fn(&mut App)| {
        let app = app.clone();
        move || change(&mut app.borrow_mut())
    };
    window.on_remove(action(App::remove));
    window.on_edited(action(App::apply_choices));
    window.on_use_style_on_all(action(App::use_style_on_all));
    window.on_reset_style(action(App::reset_style));
    window.on_pack_edited(action(App::read_pack_names));
    window.on_news_arrived(action(App::read_news));
    window.on_next_frame(action(App::play_next_frame));
    window.on_save_sticker({
        let app = app.clone();
        move || save(app.clone(), App::sticker_to_save)
    });
    window.on_save_pack({
        let app = app.clone();
        move || save(app.clone(), App::pack_to_save)
    });
    window.on_add({
        let app = app.clone();
        move || choose_images(app.clone())
    });
    window.on_select({
        let app = app.clone();
        move |id| app.borrow_mut().select(id)
    });
    window.on_show_tab({
        let app = app.clone();
        move |animated| app.borrow_mut().show_tab(animated)
    });
    window.run()?;
    Ok(())
}

/// Shows the file dialog of the system, without freezing the window.
fn choose_images(app: Rc<RefCell<App>>) {
    let dialog = AsyncFileDialog::new().add_filter("Images", &EXTENSIONS);
    let task = async move {
        if let Some(files) = dialog.pick_files().await {
            let files: Vec<PathBuf> = files.iter().map(|file| file.path().into()).collect();
            app.borrow_mut().add(&files);
        }
    };
    slint::spawn_local(task).expect("the window is running");
}

/// A file ready to be saved, wherever the person chooses.
struct Document {
    name: String,
    extension: &'static str,
    content: Vec<u8>,
}

/// Asks where to save what `prepare` returns, and saves it.
fn save(app: Rc<RefCell<App>>, prepare: fn(&App) -> Result<Document>) {
    let prepared = prepare(&app.borrow());
    let document = match prepared {
        Ok(document) => document,
        Err(error) => {
            app.borrow_mut().say(format!("{error:#}"));
            return;
        }
    };
    let extension = document.extension;
    let dialog = AsyncFileDialog::new()
        .add_filter(extension, &[extension])
        .set_file_name(format!("{}.{extension}", document.name));
    let task = async move {
        if let Some(file) = dialog.save_file().await {
            let path = with_extension(file.path(), extension);
            app.borrow_mut()
                .say(match fs::write(&path, &document.content) {
                    Ok(()) => format!("Saved to {}", path.display()),
                    Err(error) => format!("Could not save {}: {error}", path.display()),
                });
        }
    };
    slint::spawn_local(task).expect("the window is running");
}

struct Sticker {
    id: i32,
    file: PathBuf,
    name: String,
    animated: bool,
    /// What the window shows: the original image until the sticker is ready.
    picture: Image,
    thumbnail: Image,
    has_background: bool,
    options: Options,
    style: Style,
    /// Made with the current options.
    cutout: Option<Arc<Cutout>>,
    /// The style may already be another one; see `ready`.
    finished: Option<(Style, FinishedSticker)>,
    /// How many times it was finished.
    version: u32,
    problem: Option<String>,
}

impl Sticker {
    fn new(id: i32, file: PathBuf, opened: &Opened) -> Self {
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

    fn apply(&mut self, choices: &Choices) {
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

    fn set_style(&mut self, style: Style) {
        if style != self.style {
            self.style = style;
            if self.cutout.is_some() {
                self.problem = None; // it may work with the new style
            }
        }
    }

    fn needs_cutout(&self) -> bool {
        self.cutout.is_none() && self.problem.is_none()
    }

    fn needs_effects(&self) -> bool {
        self.cutout.is_some() && self.problem.is_none() && self.ready().is_none()
    }

    /// The finished sticker, unless something changed since then.
    fn ready(&self) -> Option<&FinishedSticker> {
        let (style, sticker) = self.finished.as_ref()?;
        (*style == self.style).then_some(sticker)
    }

    fn receive_cutout(&mut self, cutout: Result<Arc<Cutout>>) {
        match cutout {
            Ok(cutout) => self.cutout = Some(cutout),
            Err(error) => self.problem = Some(format!("{error:#}")),
        }
    }

    fn receive_sticker(&mut self, style: Style, sticker: Result<FinishedSticker>) {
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

fn to_choices(options: &Options, style: &Style, has_background: bool) -> Choices {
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

/// The animation in the preview.
struct Playing {
    id: i32,
    version: u32,
    player: Player,
}

/// Everything the window knows.
struct App {
    window: slint::Weak<MainWindow>,
    items: Rc<VecModel<Item>>,
    stickers: Vec<Sticker>,
    next_id: i32,
    animated_tab: bool,
    selected: Option<i32>,
    /// One title for the still pack and another for the animated one.
    titles: [String; 2],
    author: String,
    notice: String,
    playing: Option<Playing>,
    timer: Timer,

    workers: Workers,
    news: Receiver<News>,
    to_open: VecDeque<PathBuf>,
    /// The first image of each group added becomes the selected one.
    select_next: bool,
    /// Whose cutout is being made, and how it is going.
    cutting: Option<i32>,
    progress: String,
    /// Whether the thread of the quick tasks is working.
    quick_busy: bool,
}

impl App {
    fn new(window: &MainWindow) -> Self {
        let items = Rc::new(VecModel::default());
        window.set_items(items.clone().into());
        // without images, the panel shows the standard choices
        let choices = to_choices(&Options::default(), &Style::default(), true);
        window.set_choices(choices);

        let (sender, news) = mpsc::channel();
        let weak = window.as_weak();
        let workers = Workers::start(move |item| {
            // only the thread of the window can touch it, so this leaves the news
            // in a queue and asks the window to read it
            if sender.send(item).is_ok() {
                let _ = weak.upgrade_in_event_loop(|window| window.invoke_news_arrived());
            }
        });
        Self {
            window: window.as_weak(),
            items,
            stickers: Vec::new(),
            next_id: 0,
            animated_tab: false,
            selected: None,
            titles: Default::default(),
            author: String::new(),
            notice: String::new(),
            playing: None,
            timer: Timer::default(),
            workers,
            news,
            to_open: VecDeque::new(),
            select_next: false,
            cutting: None,
            progress: String::new(),
            quick_busy: false,
        }
    }

    fn add(&mut self, files: &[PathBuf]) {
        self.notice.clear();
        self.to_open.extend(files.iter().cloned());
        self.select_next = true;
        self.give_work();
        self.show_selected();
    }

    /// Removes the selected sticker and selects the one that takes its place.
    fn remove(&mut self) {
        let Some(position) = self
            .in_tab()
            .position(|sticker| Some(sticker.id) == self.selected)
        else {
            return;
        };
        if self.cutting == self.selected {
            self.workers.cancel();
        }
        self.stickers
            .retain(|sticker| Some(sticker.id) != self.selected);
        let ids: Vec<i32> = self.in_tab().map(|sticker| sticker.id).collect();
        self.selected = ids.get(position).or(ids.last()).copied();
        self.show_all();
    }

    fn select(&mut self, id: i32) {
        self.selected = Some(id);
        self.notice.clear();
        self.show_all();
    }

    fn show_tab(&mut self, animated: bool) {
        self.animated_tab = animated;
        let first = self.in_tab().next().map(|sticker| sticker.id);
        self.selected = first;
        self.notice.clear();
        self.show_all();
    }

    /// Takes what the person has just changed in the panel.
    fn apply_choices(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let choices = window.get_choices();
        let Some(sticker) = self.selected.and_then(|id| self.find(id)) else {
            return;
        };
        sticker.apply(&choices);
        if sticker.cutout.is_none() && self.cutting == self.selected {
            self.workers.cancel();
        }
        self.give_work();
        self.show_all();
    }

    /// Copies the style of the selected sticker to the others of the same tab.
    fn use_style_on_all(&mut self) {
        let Some(style) = self
            .selected
            .and_then(|id| self.find(id))
            .map(|s| s.style.clone())
        else {
            return;
        };
        for sticker in &mut self.stickers {
            if sticker.animated == self.animated_tab {
                sticker.set_style(style.clone());
            }
        }
        self.give_work();
        self.show_all();
    }

    fn reset_style(&mut self) {
        if let Some(sticker) = self.selected.and_then(|id| self.find(id)) {
            sticker.set_style(Style::default());
        }
        self.give_work();
        self.show_all();
    }

    fn read_pack_names(&mut self) {
        if let Some(window) = self.window.upgrade() {
            self.titles[usize::from(self.animated_tab)] = window.get_pack_title().into();
            self.author = window.get_author().into();
        }
        self.notice.clear();
        self.show_pack();
    }

    fn say(&mut self, notice: String) {
        self.notice = notice;
        self.show_pack();
    }

    fn sticker_to_save(&self) -> Result<Document> {
        let selected = self
            .in_tab()
            .find(|sticker| Some(sticker.id) == self.selected);
        let sticker = selected.context("no sticker is selected")?;
        let finished = sticker.ready().context("the sticker is not ready yet")?;
        Ok(Document {
            name: sticker.name.clone(),
            extension: "webp",
            content: finished.file.clone(),
        })
    }

    /// What keeps the current tab from becoming a pack, if anything.
    fn missing_for_pack(&self) -> Option<String> {
        if self.in_tab().next().is_none() {
            return Some(String::new());
        }
        self.check_pack().err().map(|error| format!("{error:#}"))
    }

    /// The information and the stickers of the pack, if it is complete.
    fn check_pack(&self) -> Result<(PackInfo, Vec<&FinishedSticker>)> {
        let title = &self.titles[usize::from(self.animated_tab)];
        let info = PackInfo::new(title, &self.author, self.in_tab().count())?;
        ensure!(
            self.in_tab().all(|sticker| sticker.problem.is_none()),
            "fix or remove the sticker that failed"
        );
        let stickers: Option<Vec<_>> = self.in_tab().map(Sticker::ready).collect();
        Ok((info, stickers.context("some stickers are not ready yet")?))
    }

    fn pack_to_save(&self) -> Result<Document> {
        let (info, stickers) = self.check_pack()?;
        let mut file = Cursor::new(Vec::new());
        write_pack(&mut file, &info, &stickers)?;
        Ok(Document {
            name: info.file_name(),
            extension: "wastickers",
            content: file.into_inner(),
        })
    }

    fn is_playing(&self, sticker: &Sticker) -> bool {
        self.playing
            .as_ref()
            .is_some_and(|playing| (playing.id, playing.version) == (sticker.id, sticker.version))
    }

    /// Plays the selected sticker, if it is animated and not playing already.
    fn update_player(&mut self) {
        let selected = self
            .in_tab()
            .find(|sticker| Some(sticker.id) == self.selected);
        let Some(sticker) = selected else {
            return self.stop_playing();
        };
        let Some((_, finished)) = &sticker.finished else {
            return self.stop_playing();
        };
        if finished.animation.is_none() {
            return self.stop_playing();
        }
        if !self.is_playing(sticker) {
            let playing = Player::new(finished.file.clone()).map(|player| Playing {
                id: sticker.id,
                version: sticker.version,
                player,
            });
            self.playing = playing;
            self.play_next_frame();
        }
    }

    fn stop_playing(&mut self) {
        self.playing = None;
        self.timer.stop();
    }

    fn play_next_frame(&mut self) {
        let start = Instant::now();
        let Some((image, duration)) = self.playing.as_mut().and_then(|p| p.player.next_frame())
        else {
            return self.stop_playing();
        };
        if let Some(window) = self.window.upgrade() {
            window.set_picture(to_slint(&image));
        }
        // decoding also takes time, and it cannot make the animation slower
        let wait = duration.saturating_sub(start.elapsed());
        let weak = self.window.clone();
        self.timer.start(TimerMode::SingleShot, wait, move || {
            if let Some(window) = weak.upgrade() {
                window.invoke_next_frame();
            }
        });
    }

    /// Reads what the threads left in the queue.
    fn read_news(&mut self) {
        while let Ok(item) = self.news.try_recv() {
            match item {
                News::Progress(progress) => self.progress = progress,
                News::Opened(file, opened) => {
                    self.quick_busy = false;
                    self.receive_image(file, opened);
                }
                News::CutOut(id, cutout) => {
                    let cancelled = self.workers.is_cancelled();
                    self.cutting = None;
                    if !cancelled && let Some(sticker) = self.find(id) {
                        sticker.receive_cutout(cutout);
                    }
                }
                News::Dressed {
                    id,
                    cutout,
                    style,
                    sticker: finished,
                } => {
                    self.quick_busy = false;
                    // the cutout may have been replaced in the meantime
                    if let Some(sticker) = self.find(id)
                        && let Some(current) = &sticker.cutout
                        && Arc::ptr_eq(current, &cutout)
                    {
                        sticker.receive_sticker(style, finished);
                    }
                }
            }
        }
        self.give_work();
        self.show_all();
    }

    fn receive_image(&mut self, file: PathBuf, opened: Result<Opened>) {
        match opened {
            Ok(opened) => {
                let sticker = Sticker::new(self.next_id, file, &opened);
                self.next_id += 1;
                if std::mem::take(&mut self.select_next) {
                    self.animated_tab = sticker.animated;
                    self.selected = Some(sticker.id);
                }
                self.stickers.push(sticker);
            }
            Err(error) => self.notice = format!("{error:#}"),
        }
    }

    /// Chooses the next task of each thread that is free.
    fn give_work(&mut self) {
        if self.cutting.is_none()
            && let Some(sticker) = self.first_that(Sticker::needs_cutout)
        {
            let (id, file, options) = (sticker.id, sticker.file.clone(), sticker.options.clone());
            self.workers.cut_out(id, file, options);
            self.cutting = Some(id);
            self.progress = "Starting…".to_string();
        }
        if self.quick_busy {
            return;
        }
        if let Some(file) = self.to_open.pop_front() {
            self.workers.open(file);
            self.quick_busy = true;
        } else if let Some(sticker) = self.first_that(Sticker::needs_effects)
            && let Some(cutout) = &sticker.cutout
        {
            let style = sticker.style.clone();
            self.workers.dress(sticker.id, cutout.clone(), style);
            self.quick_busy = true;
        }
    }

    /// The first sticker that meets a condition, or the selected one if it does
    /// too, since that is where the person is looking.
    fn first_that(&self, condition: fn(&Sticker) -> bool) -> Option<&Sticker> {
        self.stickers
            .iter()
            .filter(|sticker| condition(sticker))
            .min_by_key(|sticker| Some(sticker.id) != self.selected)
    }

    fn find(&mut self, id: i32) -> Option<&mut Sticker> {
        self.stickers.iter_mut().find(|sticker| sticker.id == id)
    }

    fn in_tab(&self) -> impl Iterator<Item = &Sticker> {
        self.stickers
            .iter()
            .filter(|sticker| sticker.animated == self.animated_tab)
    }

    fn show_all(&mut self) {
        self.update_player();
        self.show_list();
        self.show_selected();
        self.show_pack();
    }

    /// The bar at the bottom, which also tells what is missing for a pack.
    fn show_pack(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        window.set_pack_title(self.titles[usize::from(self.animated_tab)].as_str().into());
        window.set_author(self.author.as_str().into());

        let missing = self.missing_for_pack();
        window.set_pack_ready(missing.is_none());
        let notice = if self.notice.is_empty() {
            missing.unwrap_or_default()
        } else {
            self.notice.clone()
        };
        window.set_notice(capitalize(&notice).into());
    }

    fn show_list(&self) {
        let Some(window) = self.window.upgrade() else {
            return; // already closed
        };
        let items: Vec<Item> = self.in_tab().map(|sticker| self.item_of(sticker)).collect();
        let same_stickers = items.len() == self.items.row_count()
            && items
                .iter()
                .zip(self.items.iter())
                .all(|(new, old)| new.id == old.id);
        if same_stickers {
            for (row, item) in items.into_iter().enumerate() {
                self.items.set_row_data(row, item); // keeps the list where it was scrolled
            }
        } else {
            self.items.set_vec(items);
        }

        let animated = self.stickers.iter().filter(|sticker| sticker.animated);
        let animated = animated.count();
        window.set_animated_count(animated as i32);
        window.set_still_count((self.stickers.len() - animated) as i32);
        window.set_animated_tab(self.animated_tab);
    }

    fn item_of(&self, sticker: &Sticker) -> Item {
        let status = if sticker.problem.is_some() {
            Status::Failed
        } else if sticker.ready().is_some() {
            Status::Ready
        } else if self.cutting == Some(sticker.id) || sticker.cutout.is_some() {
            Status::Working
        } else {
            Status::Waiting
        };
        Item {
            id: sticker.id,
            name: sticker.name.as_str().into(),
            thumbnail: sticker.thumbnail.clone(),
            status,
        }
    }

    fn show_selected(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let selected = self
            .in_tab()
            .find(|sticker| Some(sticker.id) == self.selected);
        window.set_selected(selected.map_or(-1, |sticker| sticker.id));
        let ready = selected.is_some_and(|sticker| sticker.ready().is_some());
        window.set_sticker_ready(ready);
        let Some(sticker) = selected else {
            window.set_picture(Image::default());
            window.set_message("".into());
            window.set_details("".into());
            return;
        };

        let message = if let Some(problem) = &sticker.problem {
            problem
        } else if self.cutting == Some(sticker.id) {
            &self.progress
        } else if sticker.cutout.is_none() {
            "Waiting…"
        } else if sticker.finished.is_none() {
            "Drawing the effects…"
        } else {
            "" // the previous version stays there while the next one is made
        };
        if !self.is_playing(sticker) {
            window.set_picture(sticker.picture.clone());
        }
        window.set_has_background(sticker.has_background);
        let choices = to_choices(&sticker.options, &sticker.style, sticker.has_background);
        window.set_choices(choices);
        window.set_message(capitalize(message).into());
        window.set_details(sticker.ready().map(describe).unwrap_or_default().into());
    }
}

/// The numbers that matter to WhatsApp.
fn describe(sticker: &FinishedSticker) -> String {
    let size = sticker.file.len().div_ceil(1000);
    match &sticker.animation {
        None => format!("{size} KB of 100"),
        Some(animation) => format!(
            "{size} KB of 500 · {:.1} s · {:.0} frames per second · quality {}",
            (animation.end - animation.start) as f64 / 1000.0,
            animation.rate,
            animation.quality
        ),
    }
}

/// Errors start in lower case, since they usually come after something else.
fn capitalize(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// Some dialogs return the name exactly as typed, without the extension.
fn with_extension(path: &Path, extension: &str) -> PathBuf {
    if path
        .extension()
        .is_some_and(|end| end.eq_ignore_ascii_case(extension))
    {
        return path.to_path_buf();
    }
    let mut name = path.as_os_str().to_os_string();
    name.push(".");
    name.push(extension);
    name.into()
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

fn to_slint(image: &RgbaImage) -> Image {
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
    fn extension_is_added_only_when_missing() {
        let complete = |name: &str| with_extension(Path::new(name), "webp");
        assert_eq!(complete("a/cat.webp"), Path::new("a/cat.webp"));
        assert_eq!(complete("a/cat.WEBP"), Path::new("a/cat.WEBP"));
        assert_eq!(complete("a/cat v1.5"), Path::new("a/cat v1.5.webp"));
    }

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
