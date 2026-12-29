//! The window. What it shows is described in the `ui` folder; here is what
//! happens when the person uses it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt::Display;
use std::fs::{self, File};
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use rfd::AsyncFileDialog;
use slint::{CloseRequestResponse, ComponentHandle, Image, Model, Timer, TimerMode, VecModel};

use crate::color::{read_color, write_color};
use crate::correction::{Canvas, Correction, Stroke};
use crate::discord::file_names;
use crate::engine::{Processor, has_graphics_card};
use crate::entry::{Sticker, from_slint_color, name_of, to_choices, to_slint, to_slint_color};
use crate::language::{self, decimal, tr, tr_with};
use crate::maker::{Cutout, Options, Timing};
use crate::pack::{FinishedSticker, LOW_QUALITY, PackInfo, file_name, write_pack};
use crate::player::{PartPlayer, Player, StickerPlayer};
use crate::project::{
    self, Project, SavedSticker, correction_name, keep_correction, read_project, write_project,
};
use crate::session::{Session, Storage, write_whole};
use crate::settings;
use crate::sticker::Style;
use crate::strip::Strip;
use crate::timing::Side;
use crate::worker::{News, Opened, Workers};

slint::include_modules!(); // the code generated from ui/main.slint

const EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];
const FILM_THUMBNAILS: u32 = 12;
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// Opens the window with some images and waits until it is closed.
pub fn run(files: &[PathBuf]) -> Result<()> {
    let window = MainWindow::new()?;
    // how a Linux desktop connects the window to the entry in its menu
    slint::set_xdg_app_id("stickark")?;
    let settings_window = SettingsWindow::new()?;
    let about_window = AboutWindow::new()?;
    // nothing was chosen yet, so this is the language of the system
    let system_language = window.global::<Language>().get_code();
    let settings = settings::load();
    let apply = {
        let main = window.as_weak();
        let others = (settings_window.as_weak(), about_window.as_weak());
        move |settings: &Settings| -> Result<()> {
            language::use_language(match settings.language {
                LanguageChoice::System => &system_language,
                LanguageChoice::English => language::ENGLISH,
                LanguageChoice::Portuguese => language::PORTUGUESE,
            })?;
            // each window has its own `Theme`
            if let Some(main) = main.upgrade() {
                main.global::<Theme>().invoke_use(settings.look);
            }
            if let Some(window) = others.0.upgrade() {
                window.global::<Theme>().invoke_use(settings.look);
            }
            if let Some(window) = others.1.upgrade() {
                window.global::<Theme>().invoke_use(settings.look);
            }
            Ok(())
        }
    };
    apply(&settings)?;
    settings_window.set_settings(settings.clone());
    settings_window.set_has_graphics_card(has_graphics_card());
    about_window.set_version(env!("CARGO_PKG_VERSION").into());

    let app = Rc::new(RefCell::new(App::new(&window, settings)));
    let text = window.global::<ColorText>();
    text.on_write(|color| write_color(from_slint_color(color)).into());
    text.on_read(|text| {
        let color = read_color(&text);
        ReadColor {
            valid: color.is_some(),
            color: to_slint_color(color.unwrap_or_default()),
        }
    });
    app.borrow_mut().restore();
    let (projects, images): (Vec<_>, Vec<_>) =
        files.iter().cloned().partition(|file| is_project(file));
    app.borrow_mut().add(&images);
    if let Some(project) = projects.first() {
        // the session remembers it, and may be opened from another folder
        leave_project(&app, Next::File(std::path::absolute(project)?));
    }

    // every action does the same: changes the app and updates the window
    let action = |change: fn(&mut App)| {
        let app = app.clone();
        move || change(&mut app.borrow_mut())
    };
    window.on_paste(action(App::paste));
    window.on_remove(action(App::remove));
    window.on_edited(action(App::apply_choices));
    window.on_use_options_on_all(action(App::use_options_on_all));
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
    window.on_save_for_discord({
        let app = app.clone();
        move || save_for_discord(&app)
    });
    window.on_save_all_for_discord({
        let app = app.clone();
        move || save_all_for_discord(&app)
    });
    window.on_new_project({
        let app = app.clone();
        move || leave_project(&app, Next::New)
    });
    window.on_open_project({
        let app = app.clone();
        move || leave_project(&app, Next::Choose)
    });
    window.on_answered({
        let app = app.clone();
        move |answer| answer_question(&app, answer)
    });
    window.on_save_project({
        let app = app.clone();
        move || save_project(&app, None)
    });
    window.on_save_project_as({
        let app = app.clone();
        move || save_project_as(&app, None)
    });
    window.on_add({
        let app = app.clone();
        move || choose_images(app.clone())
    });
    window.on_part_grabbed(action(App::grab_part));
    window.on_part_released(action(App::release_part));
    window.on_extract_frame(action(App::extract_frame));
    window.on_use_loop(action(App::use_loop));
    window.on_use_whole_film(action(App::use_whole_film));

    window.on_stroke_ended(action(App::end_stroke));
    window.on_undo_correction(action(App::undo_correction));
    window.on_clear_corrections(action(App::clear_corrections));

    window.on_select(with(&app, App::select));
    window.on_edit(with(&app, App::edit));
    window.on_stroke_started(with(&app, App::start_stroke));
    window.on_stroke_moved(with(&app, App::move_stroke));
    window.on_part_start_moved(with(&app, |app, time| app.move_side(Side::Start, time)));
    window.on_part_end_moved(with(&app, |app, time| app.move_side(Side::End, time)));
    window.on_part_moved(with(&app, App::move_part));
    window.on_step_part_start(with(&app, |app, frames| app.step_side(Side::Start, frames)));
    window.on_step_part_end(with(&app, |app, frames| app.step_side(Side::End, frames)));
    window.on_step_part(with(&app, App::step_part));
    window.on_pause(with(&app, App::pause));
    window.on_save_session(action(App::save_session));

    settings_window.on_edited({
        let (app, window) = (app.clone(), settings_window.as_weak());
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let settings = window.get_settings();
            let applied = apply(&settings);
            app.borrow_mut().change_settings(settings, applied);
        }
    });
    settings_window.on_dismiss({
        let window = settings_window.as_weak();
        move || hide(&window)
    });
    about_window.on_dismiss({
        let window = about_window.as_weak();
        move || hide(&window)
    });
    window.on_open_settings({
        let (app, window) = (app.clone(), settings_window.as_weak());
        move || show(&window, &app)
    });
    window.on_open_about({
        let (app, window) = (app.clone(), about_window.as_weak());
        move || show(&window, &app)
    });
    // the program only ends when no window is left
    let hide_others = {
        let windows = (settings_window.as_weak(), about_window.as_weak());
        move || {
            hide(&windows.0);
            hide(&windows.1);
        }
    };
    window.on_quit({
        let (window, hide_others) = (window.as_weak(), hide_others.clone());
        move || {
            hide_others();
            hide(&window);
        }
    });
    window.window().on_close_requested(move || {
        hide_others();
        CloseRequestResponse::HideWindow
    });
    window.run()?;
    app.borrow_mut().save_session();
    Ok(())
}

fn show(window: &slint::Weak<impl ComponentHandle>, app: &RefCell<App>) {
    let shown = window.upgrade().map_or(Ok(()), |window| window.show());
    if let Err(error) = shown {
        app.borrow_mut().say(error.to_string());
    }
}

fn hide(window: &slint::Weak<impl ComponentHandle>) {
    if let Some(window) = window.upgrade() {
        let _ = window.hide(); // it only fails if there is no window at all
    }
}

/// An action that takes a value from the window.
///
/// `use<T, F>` promises that the result does not keep the borrow of `app`.
fn with<T, F: Fn(&mut App, T)>(app: &Rc<RefCell<App>>, change: F) -> impl Fn(T) + use<T, F> {
    let app = app.clone();
    move |value| change(&mut app.borrow_mut(), value)
}

/// Shows the file dialog of the system, without freezing the window.
fn choose_images(app: Rc<RefCell<App>>) {
    let dialog = AsyncFileDialog::new().add_filter(tr("Images"), &EXTENSIONS);
    let task = async move {
        if let Some(files) = dialog.pick_files().await {
            let files: Vec<PathBuf> = files.iter().map(|file| file.path().into()).collect();
            let mut app = app.borrow_mut();
            app.notice.clear();
            app.add(&files);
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
                    Ok(()) => tr_with("Saved to {}", &[&path.display()]),
                    Err(error) => tr_with("Could not save {}: {}", &[&path.display(), &error]),
                });
        }
    };
    slint::spawn_local(task).expect("the window is running");
}

/// Asks where to save the selected sticker for Discord, and starts saving it.
fn save_for_discord(app: &Rc<RefCell<App>>) {
    let app = app.clone();
    let selected = app.borrow().selected_finished().map(|(name, sticker)| {
        (file_name(name), sticker.clone()) // it may change during the dialog
    });
    let (name, sticker) = match selected {
        Ok(selected) => selected,
        Err(error) => return app.borrow_mut().say(format!("{error:#}")),
    };
    let dialog = AsyncFileDialog::new()
        .add_filter("png", &["png"])
        .set_file_name(format!("{name}.png"));
    let task = async move {
        if let Some(file) = dialog.save_file().await {
            let file = with_extension(file.path(), "png");
            let stickers = vec![(file.clone(), sticker)];
            app.borrow_mut().start_saving_for_discord(file, stickers);
        }
    };
    slint::spawn_local(task).expect("the window is running");
}

/// Asks for a folder, and starts saving all the stickers in a new one inside it.
fn save_all_for_discord(app: &Rc<RefCell<App>>) {
    let app = app.clone();
    let finished = app
        .borrow()
        .all_finished()
        .map(|stickers| stickers.into_iter().cloned().collect::<Vec<_>>());
    let stickers = match finished {
        Ok(stickers) => stickers,
        Err(error) => return app.borrow_mut().say(format!("{error:#}")),
    };
    let names = app.borrow().names();
    let title = match file_name(&app.borrow().title) {
        title if title.is_empty() => "Discord".to_string(),
        title => format!("{title} (Discord)"),
    };
    let task = async move {
        if let Some(chosen) = AsyncFileDialog::new().pick_folder().await {
            let folder = new_folder(chosen.path(), &title);
            let files = names.iter().map(|name| folder.join(name));
            let stickers = files.zip(stickers).collect();
            app.borrow_mut().start_saving_for_discord(folder, stickers);
        }
    };
    slint::spawn_local(task).expect("the window is running");
}

/// A folder that does not exist yet, so that nothing is overwritten.
fn new_folder(parent: &Path, name: &str) -> PathBuf {
    let numbered = (2..).map(|number| parent.join(format!("{name} {number}")));
    std::iter::once(parent.join(name))
        .chain(numbered)
        .find(|folder| !folder.exists())
        .expect("the numbers do not end")
}

/// Where to go after leaving the current project.
enum Next {
    New,
    /// Another project, still to be chosen.
    Choose,
    File(PathBuf),
}

/// Goes to another project, unless there is something to save first. Then it
/// only asks; see `answer_question`.
fn leave_project(app: &Rc<RefCell<App>>, next: Next) {
    let project = app.borrow().project();
    if app.borrow().is_unsaved(&project) {
        app.borrow_mut().ask(Some(next));
    } else {
        go_to(app, next);
    }
}

fn answer_question(app: &Rc<RefCell<App>>, answer: Answer) {
    let next = app.borrow_mut().ask(None);
    match (answer, next) {
        (Answer::Save, next) => save_project(app, next),
        (Answer::Discard, Some(next)) => go_to(app, next),
        _ => {}
    }
}

fn go_to(app: &Rc<RefCell<App>>, next: Next) {
    match next {
        Next::New => app.borrow_mut().start_project(),
        Next::File(file) => app.borrow_mut().open_project(&file),
        Next::Choose => {
            let app = app.clone();
            let dialog =
                AsyncFileDialog::new().add_filter(tr("StickArk project"), &[project::EXTENSION]);
            let task = async move {
                if let Some(file) = dialog.pick_file().await {
                    app.borrow_mut().open_project(file.path());
                }
            };
            slint::spawn_local(task).expect("the window is running");
        }
    }
}

/// Saves the project where it was before, or asks where the first time. If it
/// works, goes to the next one.
fn save_project(app: &Rc<RefCell<App>>, next: Option<Next>) {
    let file = app.borrow().file.clone();
    match file {
        Some(file) => save_project_to(app, &file, next),
        None => save_project_as(app, next),
    }
}

fn save_project_as(app: &Rc<RefCell<App>>, next: Option<Next>) {
    let name = match app.borrow().title.trim() {
        "" => tr("Untitled").to_string(),
        title => file_name(title),
    };
    let mut dialog = AsyncFileDialog::new()
        .add_filter(tr("StickArk project"), &[project::EXTENSION])
        .set_file_name(format!("{name}.{}", project::EXTENSION));
    if let Some(folder) = app.borrow().file.as_deref().and_then(Path::parent) {
        dialog = dialog.set_directory(folder);
    }
    let app = app.clone();
    let task = async move {
        if let Some(file) = dialog.save_file().await {
            let file = with_extension(file.path(), project::EXTENSION);
            save_project_to(&app, &file, next);
        }
    };
    slint::spawn_local(task).expect("the window is running");
}

fn save_project_to(app: &Rc<RefCell<App>>, file: &Path, next: Option<Next>) {
    let saved = app.borrow_mut().save_project(file);
    if let (true, Some(next)) = (saved, next) {
        go_to(app, next);
    }
}

/// Tells how saving for Discord went.
fn describe_saved(destination: &Path, shortened: Result<Vec<PathBuf>>) -> String {
    let place = destination.display();
    match shortened {
        Ok(files) if files.is_empty() => tr_with("Saved to {}", &[&place]),
        Ok(files) => {
            let names: Vec<String> = files.iter().map(|file| name_of(file)).collect();
            tr_with(
                "Saved to {}. Discord takes at most 5 seconds, so only the start was used in: {}",
                &[&place, &names.join(", ")],
            )
        }
        Err(error) => tr_with("Could not save {}: {}", &[&place, &format!("{error:#}")]),
    }
}

/// Whether a file is a project, by its name.
pub fn is_project(file: &Path) -> bool {
    file.extension()
        .is_some_and(|end| end.eq_ignore_ascii_case(project::EXTENSION))
}

/// An image waiting to be opened.
struct Pending {
    image: PendingImage,
    /// Whether to show it as soon as it is ready.
    select: bool,
}

enum PendingImage {
    New { file: PathBuf, name: String },
    Saved(SavedSticker),
}

/// What to play for a sticker.
#[derive(Clone, Copy, PartialEq)]
enum Scene {
    /// A part of the original, while there is no sticker to show.
    Original((u32, u32)),
    /// The finished sticker, by its version.
    Sticker(u32),
}

/// The animation in the preview.
struct Playing {
    id: i32,
    scene: Scene,
    player: Box<dyn Player>,
    /// Where the sticker starts in the original animation.
    start: u32,
    /// The moment on the screen, in the original animation.
    position: u32,
}

/// The animation in the timeline.
struct Unrolled {
    id: i32,
    /// `None` if it could not be read.
    strip: Option<Rc<Strip>>,
}

/// A change in the part that is still under the mouse.
struct Drag {
    before: (u32, u32),
    now: (u32, u32),
}

/// What the person paints on to correct a cutout.
struct Easel {
    canvas: Canvas,
    /// Where the canvas came from.
    cutout: Arc<Cutout>,
    /// The correction on the screen.
    correction: Option<Arc<Correction>>,
}

/// Everything the window knows.
struct App {
    window: slint::Weak<MainWindow>,
    items: Rc<VecModel<Item>>,
    stickers: Vec<Sticker>,
    next_id: i32,
    selected: Option<i32>,
    /// The name of the pack.
    title: String,
    author: String,
    settings: Settings,
    notice: String,
    playing: Option<Playing>,
    paused: bool,
    timer: Timer,
    unrolled: Option<Unrolled>,
    drag: Option<Drag>,
    editing: bool,
    easel: Option<Easel>,
    /// What is being painted, before the button is released.
    stroke: Option<Stroke>,

    workers: Workers,
    news: Receiver<News>,
    to_open: VecDeque<Pending>,
    opening: Option<Pending>,

    /// The file of the project, if it has one.
    file: Option<PathBuf>,
    /// The project as it is in that file; `None` if not known.
    saved: Option<Project>,
    /// Where to go once the person answers about what was not saved.
    next: Option<Next>,
    /// Where the images and the corrections are kept.
    images: PathBuf,
    /// `None` if this window is not to be remembered.
    storage: Option<Storage>,
    last_saved: Session,
    save_timer: Timer,

    /// Whose cutout is being made, and how it is going.
    cutting: Option<i32>,
    progress: String,
    /// Whether the thread of the quick tasks is working.
    quick_busy: bool,
}

impl App {
    fn new(window: &MainWindow, settings: Settings) -> Self {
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
        workers.use_cache(!settings.no_cache);
        Self {
            window: window.as_weak(),
            items,
            stickers: Vec::new(),
            next_id: 0,
            selected: None,
            title: String::new(),
            author: String::new(),
            settings,
            notice: String::new(),
            playing: None,
            paused: false,
            unrolled: None,
            drag: None,
            editing: false,
            easel: None,
            stroke: None,
            timer: Timer::default(),
            workers,
            news,
            to_open: VecDeque::new(),
            opening: None,
            file: None,
            saved: None,
            next: None,
            images: std::env::temp_dir().join("stickark-images"),
            storage: None,
            last_saved: Session::default(),
            save_timer: Timer::default(),
            cutting: None,
            progress: String::new(),
            quick_busy: false,
        }
    }

    fn add(&mut self, files: &[PathBuf]) {
        self.open_soon(files.iter().map(|file| (name_of(file), file.clone())));
        self.give_work();
        self.show_selected();
    }

    /// Puts new images in the queue, each with the name for its sticker.
    fn open_soon(&mut self, images: impl IntoIterator<Item = (String, PathBuf)>) {
        let images = images.into_iter().enumerate();
        self.to_open
            .extend(images.map(|(index, (name, file))| Pending {
                image: PendingImage::New { file, name },
                select: index == 0,
            }));
    }

    /// Adds what was copied in another program.
    fn paste(&mut self) {
        self.workers.paste(self.images.clone());
    }

    /// Brings back the last session.
    fn restore(&mut self) {
        let loaded = Storage::open().and_then(|storage| {
            let storage = self.storage.insert(storage);
            self.images = storage.images();
            let session = storage.load()?;
            storage.delete_unused(&session)?;
            Ok(session)
        });
        let session = match loaded {
            Ok(session) => session,
            Err(error) => {
                // without a session, the folder may not be there either
                let _ = fs::create_dir_all(&self.images);
                return self.say(format!("{error:#}"));
            }
        };
        self.file = session.file.clone();
        self.saved = (!session.unsaved).then(|| session.project.clone());
        self.show_project_of(&session.project);
        self.last_saved = session;
    }

    /// Puts a project in the window, which must be empty.
    fn show_project_of(&mut self, project: &Project) {
        self.title = project.title.clone();
        self.author = project.author.clone();
        let stickers = project.stickers.iter().enumerate();
        self.to_open
            .extend(stickers.map(|(index, sticker)| Pending {
                image: PendingImage::Saved(sticker.clone()),
                select: index == 0,
            }));
        self.give_work();
        self.show_all();
    }

    /// Shows the question about what was not saved, or hides it. Returns where
    /// the previous one was going.
    fn ask(&mut self, next: Option<Next>) -> Option<Next> {
        if let Some(window) = self.window.upgrade() {
            window.set_asking(next.is_some());
        }
        std::mem::replace(&mut self.next, next)
    }

    /// An empty project. The author is probably the same.
    fn start_project(&mut self) {
        let project = Project {
            author: self.author.clone(),
            ..Project::default()
        };
        self.replace_project(project, None);
    }

    fn open_project(&mut self, file: &Path) {
        let opened = File::open(file)
            .map_err(anyhow::Error::from)
            .and_then(|content| read_project(BufReader::new(content), &self.images));
        match opened {
            Ok(project) => self.replace_project(project, Some(file.to_path_buf())),
            Err(error) => {
                let error = format!("{error:#}");
                self.say(tr_with("Could not open {}: {}", &[&file.display(), &error]));
            }
        }
    }

    fn replace_project(&mut self, project: Project, file: Option<PathBuf>) {
        if self.cutting.is_some() {
            self.workers.cancel();
        }
        self.stop_editing();
        self.stop_playing();
        self.drag = None;
        self.unrolled = None;
        self.selected = None;
        self.stickers.clear();
        self.to_open.clear();
        self.opening = None; // when that image arrives, nobody will want it
        self.notice.clear();
        self.file = file;
        self.show_project_of(&project);
        self.saved = Some(project);
    }

    /// The project as it is now, with what is still being opened.
    fn project(&self) -> Project {
        let opened = self.stickers.iter().map(|sticker| SavedSticker {
            image: sticker.file.file_name().unwrap_or_default().into(),
            name: sticker.name.clone(),
            options: sticker.recipe.options.clone(),
            style: sticker.recipe.style.clone(),
            correction: sticker.recipe.correction.as_deref().map(correction_name),
        });
        let pending = self.opening.iter().chain(&self.to_open);
        let pending = pending.filter_map(|pending| match &pending.image {
            PendingImage::Saved(sticker) => Some(sticker.clone()),
            PendingImage::New { .. } => None,
        });
        Project {
            title: self.title.clone(),
            author: self.author.clone(),
            stickers: opened.chain(pending).collect(),
        }
    }

    /// Whether the project would lose something without its file.
    fn is_unsaved(&self, project: &Project) -> bool {
        match self.file {
            Some(_) => self.saved.as_ref() != Some(project),
            None => !project.stickers.is_empty(),
        }
    }

    /// Returns whether it worked.
    fn save_project(&mut self, file: &Path) -> bool {
        let saved = self.write_project(file);
        let worked = saved.is_ok();
        self.say(match saved {
            Ok(()) => tr_with("Saved to {}", &[&file.display()]),
            Err(error) => {
                let error = format!("{error:#}");
                tr_with("Could not save {}: {}", &[&file.display(), &error])
            }
        });
        worked
    }

    fn write_project(&mut self, file: &Path) -> Result<()> {
        let mut pending = self.opening.iter().chain(&self.to_open);
        ensure!(
            !pending.any(|pending| matches!(pending.image, PendingImage::New { .. })),
            tr("wait until all the images are open")
        );
        self.keep_corrections()?;
        let project = self.project();
        let mut content = Cursor::new(Vec::new());
        write_project(&mut content, &project, &self.images)?;
        write_whole(file, content.get_ref())?;
        self.file = Some(file.to_path_buf());
        self.saved = Some(project);
        Ok(())
    }

    /// The name of the project, in the title of the window.
    fn show_project(&self, unsaved: bool) {
        if let Some(window) = self.window.upgrade() {
            let name = self.file.as_deref().map(name_of).unwrap_or_default();
            window.set_project_name(name.into());
            window.set_unsaved(unsaved);
        }
    }

    fn save_session(&mut self) {
        let project = self.project();
        let session = Session {
            file: self.file.clone(),
            unsaved: self.is_unsaved(&project),
            project,
        };
        self.show_project(session.unsaved);
        let Some(storage) = &self.storage else {
            return;
        };
        if session == self.last_saved {
            return;
        }
        let kept = self.keep_corrections();
        match kept.and_then(|()| storage.save(&session)) {
            Ok(()) => self.last_saved = session,
            Err(error) => self.notice = format!("{}: {error:#}", tr("could not save the session")),
        }
    }

    fn keep_corrections(&self) -> Result<()> {
        self.stickers
            .iter()
            .filter_map(|sticker| sticker.recipe.correction.as_deref())
            .try_for_each(|correction| keep_correction(&self.images, correction))
    }

    /// Saves the session in a moment, together with what else changes until then.
    fn save_session_soon(&self) {
        if self.save_timer.running() {
            return;
        }
        let weak = self.window.clone();
        self.save_timer
            .start(TimerMode::SingleShot, SAVE_DELAY, move || {
                if let Some(window) = weak.upgrade() {
                    window.invoke_save_session();
                }
            });
    }

    /// Removes the selected sticker and selects the one that takes its place.
    fn remove(&mut self) {
        let Some(position) = self
            .stickers
            .iter()
            .position(|sticker| Some(sticker.id) == self.selected)
        else {
            return;
        };
        if self.cutting == self.selected {
            self.workers.cancel();
        }
        self.stop_editing();
        self.stickers
            .retain(|sticker| Some(sticker.id) != self.selected);
        let ids: Vec<i32> = self.stickers.iter().map(|sticker| sticker.id).collect();
        self.selected = ids.get(position).or(ids.last()).copied();
        self.show_all();
    }

    fn select(&mut self, id: i32) {
        self.stop_editing();
        self.selected = Some(id);
        self.notice.clear();
        self.save_memory();
        self.give_work();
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
        let before = sticker.recipe.options.clone();
        sticker.apply(&choices);
        if sticker.recipe.options != before && self.cutting == self.selected {
            self.workers.cancel();
        }
        self.give_work();
        self.show_all();
    }

    /// Copies how the selected image is treated to the others.
    fn use_options_on_all(&mut self) {
        let Some(options) = self
            .selected
            .and_then(|id| self.find(id))
            .map(|sticker| sticker.recipe.options.clone())
        else {
            return;
        };
        for sticker in &mut self.stickers {
            let before = sticker.recipe.options.clone();
            sticker.copy_options(&options);
            if sticker.recipe.options != before && self.cutting == Some(sticker.id) {
                self.workers.cancel();
            }
        }
        self.give_work();
        self.show_all();
    }

    /// Copies the style of the selected sticker to the others.
    fn use_style_on_all(&mut self) {
        let Some(style) = self
            .selected
            .and_then(|id| self.find(id))
            .map(|s| s.recipe.style.clone())
        else {
            return;
        };
        for sticker in &mut self.stickers {
            sticker.set_style(style.clone());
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
            self.title = window.get_pack_title().into();
            self.author = window.get_author().into();
        }
        self.notice.clear();
        self.show_pack();
    }

    /// Remembers the new settings, which the windows are already following.
    fn change_settings(&mut self, settings: Settings, applied: Result<()>) {
        self.notice.clear(); // it may be in the other language
        if let Err(error) = applied.and_then(|()| settings::save(&settings)) {
            self.notice = format!("{}: {error:#}", tr("could not save the settings"));
        }
        self.workers.use_cache(!settings.no_cache);
        self.settings = settings;
        self.show_all(); // to write the messages again
    }

    fn say(&mut self, notice: String) {
        self.notice = notice;
        self.show_pack();
    }

    /// The selected sticker and its name, if it is ready.
    fn selected_finished(&self) -> Result<(&str, &FinishedSticker)> {
        let sticker = self
            .selected_sticker()
            .context(tr("no sticker is selected"))?;
        let finished = sticker
            .ready()
            .context(tr("the sticker is not ready yet"))?;
        Ok((&sticker.name, finished))
    }

    fn sticker_to_save(&self) -> Result<Document> {
        let (name, finished) = self.selected_finished()?;
        Ok(Document {
            name: name.to_string(),
            extension: "webp",
            content: finished.file.clone(),
        })
    }

    /// What keeps the stickers from becoming a pack, if anything.
    fn missing_for_pack(&self) -> Option<String> {
        if self.stickers.is_empty() {
            return Some(String::new());
        }
        self.check_pack().err().map(|error| format!("{error:#}"))
    }

    /// The information and the stickers of the pack, if it is complete.
    fn check_pack(&self) -> Result<(PackInfo, Vec<&FinishedSticker>)> {
        let info = PackInfo::new(&self.title, &self.author, self.stickers.len())?;
        Ok((info, self.all_finished()?))
    }

    fn all_finished(&self) -> Result<Vec<&FinishedSticker>> {
        ensure!(
            self.stickers
                .iter()
                .all(|sticker| sticker.problem.is_none()),
            tr("fix or remove the sticker that failed")
        );
        let stickers: Option<Vec<_>> = self.stickers.iter().map(Sticker::ready).collect();
        stickers.context(tr("some stickers are not ready yet"))
    }

    /// The name of the file of each sticker, for Discord.
    fn names(&self) -> Vec<String> {
        file_names(self.stickers.iter().map(|sticker| sticker.name.as_str()))
    }

    /// The end comes as `News::SavedForDiscord`.
    fn start_saving_for_discord(
        &mut self,
        destination: PathBuf,
        stickers: Vec<(PathBuf, FinishedSticker)>,
    ) {
        self.workers.save_for_discord(destination, stickers);
        self.say(tr("Saving for Discord…").to_string());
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

    /// The selected sticker and its frames, if they were already read.
    fn selected_strip(&self) -> Option<(&Sticker, &Rc<Strip>)> {
        let sticker = self.selected_sticker()?;
        let unrolled = self.unrolled.as_ref()?;
        let strip = unrolled.strip.as_ref()?;
        (unrolled.id == sticker.id).then_some((sticker, strip))
    }

    fn selected_sticker(&self) -> Option<&Sticker> {
        self.stickers
            .iter()
            .find(|sticker| Some(sticker.id) == self.selected)
    }

    fn grab_part(&mut self) {
        let part = self
            .selected_strip()
            .map(|(sticker, strip)| strip.part(&sticker.recipe.options.timing));
        self.drag = part.map(|part| Drag {
            before: part,
            now: part,
        });
        self.stop_playing();
    }

    fn move_side(&mut self, side: Side, time: f32) {
        self.drag_part(|strip, drag| {
            let time = time as u32;
            let part = match side {
                Side::Start => (time, drag.before.1),
                Side::End => (drag.before.0, time),
            };
            let part = strip.snap(part, side);
            // the first frame of the part, or the last
            let moment = if side == Side::Start {
                part.0
            } else {
                part.1 - 1
            };
            (part, moment)
        });
    }

    fn move_part(&mut self, distance: f32) {
        self.drag_part(|strip, drag| {
            let part = strip.slide(drag.before, distance as i32);
            (part, part.0)
        });
    }

    /// `change` returns the new part and the moment to show.
    fn drag_part(&mut self, change: impl FnOnce(&Strip, &Drag) -> ((u32, u32), u32)) {
        let Some(drag) = &self.drag else {
            return;
        };
        let Some((_, strip)) = self.selected_strip() else {
            return;
        };
        let (part, moment) = change(strip, drag);
        if let Some(window) = self.window.upgrade() {
            window.set_picture(to_slint(&strip.frames[strip.frame_at(moment)]));
            window.set_message("".into());
            show_part(&window, strip, part);
        }
        if let Some(drag) = &mut self.drag {
            drag.now = part;
        }
    }

    fn release_part(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.now == drag.before {
            self.show_all();
        } else {
            self.choose_part(drag.now);
        }
    }

    fn step_side(&mut self, side: Side, frames: i32) {
        if let Some((sticker, strip)) = self.selected_strip() {
            let part = strip.part(&sticker.recipe.options.timing);
            let part = strip.step(part, side, frames);
            self.choose_part(part);
            if side == Side::End {
                self.look_at(part.1 - 1);
            }
        }
    }

    fn step_part(&mut self, frames: i32) {
        if let Some((sticker, strip)) = self.selected_strip() {
            let part = strip.part(&sticker.recipe.options.timing);
            self.choose_part(strip.step_part(part, frames));
        }
    }

    /// With the preview paused, shows the frame of a given moment.
    fn look_at(&mut self, moment: u32) {
        let Some((_, strip)) = self.selected_strip() else {
            return;
        };
        let strip = strip.clone();
        if self.paused
            && let Some(playing) = &mut self.playing
            && let Some(window) = self.window.upgrade()
        {
            playing.position = moment;
            window.set_position(moment as f32);
            window.set_picture(to_slint(&strip.frames[strip.frame_at(moment)]));
        }
    }

    fn choose_part(&mut self, (start, end): (u32, u32)) {
        self.set_timing(start, Some(end), false);
    }

    fn use_loop(&mut self) {
        self.set_timing(0, None, true);
    }

    /// Or as much as WhatsApp accepts.
    fn use_whole_film(&mut self) {
        if let Some((_, strip)) = self.selected_strip() {
            self.choose_part(strip.snap((0, strip.length()), Side::Start));
        }
    }

    fn set_timing(&mut self, start: u32, end: Option<u32>, find_loop: bool) {
        let Some(sticker) = self.selected.and_then(|id| self.find(id)) else {
            return;
        };
        let before = sticker.recipe.options.timing.clone();
        let timing = Timing {
            start,
            end,
            find_loop,
            ..before.clone()
        };
        if timing != before {
            sticker.set_timing(timing);
            if self.cutting == self.selected {
                self.workers.cancel();
            }
        }
        self.give_work();
        self.show_all();
    }

    /// Makes a still sticker of the frame on the screen.
    fn extract_frame(&mut self) {
        let Some((sticker, strip)) = self.selected_strip() else {
            return;
        };
        let moment = match &self.playing {
            Some(playing) => playing.position,
            None => strip.part(&sticker.recipe.options.timing).0,
        };
        let name = format!("{} {}", sticker.name, strip.frame_at(moment) + 1);
        self.workers
            .extract(sticker.file.clone(), moment, self.images.clone(), name);
    }

    fn pause(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.timer.stop();
        } else if self.playing.is_some() {
            self.play_next_frame();
        }
        self.show_all();
    }

    fn is_playing(&self, sticker: &Sticker) -> bool {
        self.playing.as_ref().is_some_and(|playing| {
            playing.id == sticker.id && Some(playing.scene) == self.scene_of(sticker)
        })
    }

    /// `None` if the sticker is still, or if its frames were not read yet.
    fn scene_of(&self, sticker: &Sticker) -> Option<Scene> {
        if let Some((_, finished)) = &sticker.finished {
            return finished
                .animation
                .as_ref()
                .map(|_| Scene::Sticker(sticker.version));
        }
        let (selected, strip) = self.selected_strip()?;
        let part = strip.part(&selected.recipe.options.timing);
        (selected.id == sticker.id).then_some(Scene::Original(part))
    }

    /// Starts a scene, and tells where it is in the original animation.
    fn player_for(&self, sticker: &Sticker, scene: Scene) -> Option<(Box<dyn Player>, u32)> {
        match scene {
            Scene::Original(part) => {
                let (_, strip) = self.selected_strip()?;
                Some((Box::new(PartPlayer::new(strip.clone(), part)), part.0))
            }
            Scene::Sticker(_) => {
                let (_, finished) = sticker.finished.as_ref()?;
                let start = finished.animation.as_ref()?.start;
                let player = StickerPlayer::new(finished.file.clone())?;
                Some((Box::new(player), start))
            }
        }
    }

    /// Plays the selected sticker, if it is animated and not playing already.
    fn update_player(&mut self) {
        if self.drag.is_some() {
            return; // the preview is showing the frame under the mouse
        }
        let Some(sticker) = self.selected_sticker() else {
            return self.stop_playing();
        };
        let Some(scene) = self.scene_of(sticker) else {
            return self.stop_playing();
        };
        if !self.is_playing(sticker) {
            let player = self.player_for(sticker, scene);
            self.playing = player.map(|(player, start)| Playing {
                id: sticker.id,
                scene,
                player,
                start,
                position: start,
            });
            self.play_next_frame();
        }
    }

    fn stop_playing(&mut self) {
        self.playing = None;
        self.timer.stop();
        if let Some(window) = self.window.upgrade() {
            window.set_position(-1.0);
        }
    }

    fn play_next_frame(&mut self) {
        let start = Instant::now();
        let Some(playing) = &mut self.playing else {
            return;
        };
        let Some(showing) = playing.player.next_frame() else {
            return self.stop_playing();
        };
        let position = playing.start + showing.start.as_millis() as u32;
        playing.position = position;
        if let Some(window) = self.window.upgrade() {
            window.set_picture(to_slint(&showing.image));
            window.set_position(position as f32);
        }
        if self.paused {
            return;
        }
        // decoding also takes time, and it cannot make the animation slower
        let wait = showing.duration.saturating_sub(start.elapsed());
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
                News::Opened(opened) => {
                    self.quick_busy = false;
                    self.receive_image(opened);
                }
                News::Recalled(id, recipe, memory) => {
                    self.quick_busy = false;
                    // otherwise the choices changed, and it will search again
                    if let Some(sticker) = self.find(id)
                        && sticker.recipe == recipe
                    {
                        sticker.receive_memory(memory);
                    }
                }
                News::Unrolled(id, strip) => {
                    self.quick_busy = false;
                    if let Err(error) = &strip {
                        self.notice = format!("{error:#}");
                    }
                    let strip = strip.ok().map(Rc::new);
                    self.show_film(strip.as_deref());
                    self.unrolled = Some(Unrolled { id, strip });
                }
                News::Extracted(name, Ok(file)) => self.open_soon([(name, file)]),
                News::Extracted(_, Err(error)) => self.notice = format!("{error:#}"),
                News::Pasted(Ok(images)) => {
                    self.notice.clear();
                    self.open_soon(images);
                }
                News::Pasted(Err(error)) => self.notice = format!("{error:#}"),
                News::SavedForDiscord(destination, shortened) => {
                    self.notice = describe_saved(&destination, shortened);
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
                    recipe,
                    sticker: finished,
                } => {
                    self.quick_busy = false;
                    // the cutout may have been replaced in the meantime
                    if let Some(sticker) = self.find(id)
                        && let Some(current) = &sticker.cutout
                        && Arc::ptr_eq(current, &cutout)
                    {
                        sticker.receive_sticker(recipe, finished);
                    }
                }
            }
        }
        self.save_memory();
        self.give_work();
        self.show_all();
    }

    /// Only the selected sticker keeps its cutout, since a change there must be
    /// seen at once. The others read theirs from the cache if needed. Without
    /// it, still ones also stay; animations are too large for that.
    fn save_memory(&mut self) {
        for sticker in &mut self.stickers {
            let kept = self.settings.no_cache && !sticker.animated;
            if Some(sticker.id) != self.selected && !kept {
                sticker.save_memory();
            }
        }
    }

    fn receive_image(&mut self, opened: Result<Opened>) {
        let Some(pending) = self.opening.take() else {
            return;
        };
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) => {
                self.notice = format!("{error:#}");
                return;
            }
        };
        let sticker = match pending.image {
            PendingImage::New { name, .. } => Sticker::new(self.next_id, name, opened),
            PendingImage::Saved(saved) => {
                let mut sticker = Sticker::new(self.next_id, saved.name, opened);
                sticker.recipe.options = saved.options;
                sticker.recipe.style = saved.style;
                if let Some(file) = saved.correction {
                    match self.read_correction(&file) {
                        Ok(correction) => sticker.recipe.correction = Some(Arc::new(correction)),
                        Err(error) => self.notice = format!("{error:#}"),
                    }
                }
                sticker
            }
        };
        self.next_id += 1;
        if pending.select {
            self.stop_editing();
            self.selected = Some(sticker.id);
        }
        self.stickers.push(sticker);
    }

    fn read_correction(&self, file: &Path) -> Result<Correction> {
        fs::read(self.images.join(file))
            .map_err(anyhow::Error::from)
            .and_then(|file| Correction::from_png(&file))
            .context(tr("could not read a correction"))
    }

    /// Opens or closes the brush.
    fn edit(&mut self, editing: bool) {
        self.stop_editing();
        if editing && let Some(sticker) = self.selected.and_then(|id| self.find(id)) {
            sticker.set_editing(true);
            self.editing = true;
        }
        self.give_work();
        self.show_all();
    }

    fn stop_editing(&mut self) {
        self.editing = false;
        self.easel = None;
        self.stroke = None;
        if let Some(sticker) = self.selected.and_then(|id| self.find(id)) {
            sticker.set_editing(false);
        }
    }

    fn start_stroke(&mut self, brush: Brush) {
        self.stroke = Some(Stroke {
            points: vec![(brush.x, brush.y)],
            size: brush.size,
            keep: brush.keep,
            follow_edges: brush.follow_edges,
        });
        self.show_stroke();
    }

    fn move_stroke(&mut self, spot: Spot) {
        if let Some(stroke) = &mut self.stroke {
            stroke.points.push((spot.x, spot.y));
            self.show_stroke();
        }
    }

    fn end_stroke(&mut self) {
        let stroke = self.stroke.take();
        self.show_stroke();
        let (Some(stroke), Some(easel)) = (stroke, &self.easel) else {
            return;
        };
        let painted = easel.canvas.paint(easel.correction.as_deref(), &stroke);
        if let Some(correction) = painted {
            self.change_correction(|sticker| sticker.correct(Some(Arc::new(correction))));
        }
    }

    fn undo_correction(&mut self) {
        self.change_correction(Sticker::undo_correction);
    }

    fn clear_corrections(&mut self) {
        self.change_correction(|sticker| sticker.correct(None));
    }

    fn change_correction(&mut self, change: impl FnOnce(&mut Sticker)) {
        if let Some(sticker) = self.selected.and_then(|id| self.find(id)) {
            change(sticker);
        }
        self.give_work();
        self.show_all();
    }

    /// The path under the brush, in the format of SVG.
    fn show_stroke(&self) {
        let mut path = String::new();
        if let Some(stroke) = &self.stroke {
            for (index, (x, y)) in stroke.points.iter().enumerate() {
                let command = if index == 0 { 'M' } else { 'L' };
                path += &format!("{command} {x} {y} ");
            }
            if let [(x, y)] = stroke.points[..] {
                path += &format!("L {} {y}", x + 0.01); // or a single dot would not appear
            }
        }
        if let Some(window) = self.window.upgrade() {
            window.set_stroke(path.into());
        }
    }

    /// The image under the brush, made again only when something changes.
    fn show_canvas(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        window.set_editing(self.editing);
        let sticker = self.selected_sticker();
        window.set_thumbnail(
            sticker.map_or_else(Image::default, |sticker| sticker.thumbnail.clone()),
        );
        window.set_can_undo(sticker.is_some_and(Sticker::can_undo));
        window.set_corrected(sticker.is_some_and(|sticker| sticker.recipe.correction.is_some()));
        let cutout = sticker.and_then(|sticker| sticker.cutout.clone());
        let Some(cutout) = cutout.filter(|_| self.editing) else {
            self.easel = None;
            window.set_canvas(Image::default());
            return;
        };
        let correction = sticker.and_then(|sticker| sticker.recipe.correction.clone());
        let same_cutout = |easel: &Easel| Arc::ptr_eq(&easel.cutout, &cutout);
        let easel = match self.easel.take().filter(same_cutout) {
            Some(easel) if easel.correction == correction => return self.easel = Some(easel),
            Some(easel) => Easel {
                correction,
                ..easel
            },
            None => {
                let Some(canvas) = cutout.canvas() else {
                    return;
                };
                Easel {
                    canvas,
                    cutout,
                    correction,
                }
            }
        };
        let view = easel.canvas.view(easel.correction.as_deref());
        window.set_canvas(to_slint(&view));
        self.easel = Some(easel);
    }

    /// Chooses the next task of each thread that is free.
    fn give_work(&mut self) {
        if self.cutting.is_none()
            && let Some(sticker) = self.first_that(Sticker::needs_cutout)
        {
            let (id, file, recipe) = (sticker.id, sticker.file.clone(), sticker.recipe.clone());
            let processor = if self.settings.cpu_only {
                Processor::Cpu
            } else {
                Processor::GraphicsCard
            };
            self.workers.cut_out(id, file, recipe, processor);
            self.cutting = Some(id);
            self.progress = tr("Starting…").to_string();
        }
        if self.quick_busy {
            return;
        }
        if let Some(pending) = self.to_open.pop_front() {
            match &pending.image {
                PendingImage::New { file, .. } => {
                    self.workers.open(file.clone(), Some(self.images.clone()));
                }
                // it is already there
                PendingImage::Saved(sticker) => {
                    self.workers.open(self.images.join(&sticker.image), None);
                }
            }
            self.opening = Some(pending);
            self.quick_busy = true;
        } else if let Some(sticker) = self.to_unroll() {
            self.workers.unroll(sticker.id, sticker.file.clone());
            self.quick_busy = true;
        } else if let Some(sticker) = self.first_that(Sticker::needs_quick_task) {
            let recipe = sticker.recipe.clone();
            match &sticker.cutout {
                Some(cutout) => self.workers.dress(sticker.id, cutout.clone(), recipe),
                None => {
                    let cutout_only = sticker.ready().is_some();
                    self.workers.recall(sticker.id, recipe, cutout_only);
                }
            }
            self.quick_busy = true;
        }
    }

    /// The selected animation, if its frames are still to be read. Only the
    /// search in the cache, which is faster, comes before.
    fn to_unroll(&self) -> Option<&Sticker> {
        let sticker = self.selected_sticker()?;
        let done = self.unrolled.as_ref().map(|unrolled| unrolled.id) == Some(sticker.id);
        let searching = sticker.cutout.is_none() && sticker.needs_quick_task();
        (sticker.animated && !done && !searching).then_some(sticker)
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

    fn show_all(&mut self) {
        self.update_player();
        self.show_list();
        self.show_selected();
        self.show_canvas();
        self.show_pack();
    }

    /// The bar at the bottom, which also tells what is missing for a pack.
    fn show_pack(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        window.set_pack_title(self.title.as_str().into());
        window.set_author(self.author.as_str().into());

        let missing = self.missing_for_pack();
        window.set_pack_ready(missing.is_none());
        let all_ready = !self.stickers.is_empty() && self.all_finished().is_ok();
        window.set_all_ready(all_ready);
        let notice = if self.notice.is_empty() {
            missing.unwrap_or_default()
        } else {
            self.notice.clone()
        };
        window.set_notice(capitalize(&notice).into());
        self.save_session_soon(); // everything that changes something ends here
    }

    /// Puts the frames of an animation in the timeline.
    fn show_film(&self, strip: Option<&Strip>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let thumbnails: Vec<Image> = strip.map_or_else(Vec::new, |strip| {
            let frames = strip.spread(FILM_THUMBNAILS);
            let image = |frame: usize| to_slint(&strip.frames[frame]);
            frames.into_iter().map(image).collect()
        });
        window.set_film_thumbnails(Rc::new(VecModel::from(thumbnails)).into());
        let marks = strip.map_or_else(Vec::new, Strip::marks);
        let marks: Vec<f32> = marks.into_iter().map(|mark| mark as f32).collect();
        window.set_film_marks(Rc::new(VecModel::from(marks)).into());
    }

    fn show_timeline(&self, window: &MainWindow) {
        window.set_paused(self.paused);
        match self.selected_strip() {
            Some((sticker, strip)) => {
                window.set_film_length(strip.length() as f32);
                show_part(window, strip, strip.part(&sticker.recipe.options.timing));
            }
            None => {
                window.set_film_length(0.0);
                window.set_part_start(0.0);
                window.set_part_end(0.0);
            }
        }
    }

    fn show_list(&self) {
        let items = self.stickers.iter().map(|sticker| self.item_of(sticker));
        let items: Vec<Item> = items.collect();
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
    }

    fn item_of(&self, sticker: &Sticker) -> Item {
        let status = if sticker.problem.is_some() {
            Status::Failed
        } else if sticker.ready().is_some() {
            Status::Ready
        } else if self.cutting == Some(sticker.id) || sticker.needs_quick_task() {
            Status::Working
        } else {
            Status::Waiting
        };
        Item {
            id: sticker.id,
            name: sticker.name.as_str().into(),
            thumbnail: sticker.thumbnail.clone(),
            animated: sticker.animated,
            status,
        }
    }

    fn show_selected(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if self.drag.is_some() {
            return; // the preview is showing the frame under the mouse
        }
        self.show_timeline(&window);
        let selected = self.selected_sticker();
        window.set_animated(selected.is_some_and(|sticker| sticker.animated));
        window.set_selected(selected.map_or(-1, |sticker| sticker.id));
        let ready = selected.is_some_and(|sticker| sticker.ready().is_some());
        window.set_sticker_ready(ready);
        let Some(sticker) = selected else {
            let opening = self.opening.is_some();
            window.set_picture(Image::default());
            window.set_message(if opening { tr("Opening…") } else { "" }.into());
            window.set_details("".into());
            return;
        };

        let message = if let Some(problem) = &sticker.problem {
            problem
        } else if sticker.ready().is_some() {
            ""
        } else if self.cutting == Some(sticker.id) {
            &self.progress
        } else if sticker.needs_cutout() {
            tr("Waiting…")
        } else if sticker.finished.is_none() {
            tr("Almost there…")
        } else {
            "" // the previous version stays there while the next one is made
        };
        let playing = self.is_playing(sticker);
        if !playing {
            window.set_picture(sticker.picture.clone());
        }
        window.set_playing(playing);
        window.set_has_background(sticker.has_background);
        let choices = to_choices(
            &sticker.recipe.options,
            &sticker.recipe.style,
            sticker.has_background,
        );
        window.set_choices(choices);
        window.set_message(capitalize(message).into());
        window.set_details(sticker.ready().map(describe).unwrap_or_default().into());
    }
}

/// The handles of the timeline.
fn show_part(window: &MainWindow, strip: &Strip, (start, end): (u32, u32)) {
    window.set_part_start(start as f32);
    window.set_part_end(end as f32);
    window.set_part_first_frame(strip.frame_at(start) as i32 + 1);
    window.set_part_last_frame(strip.frame_at(end.saturating_sub(1)) as i32 + 1);
}

/// The numbers that matter to WhatsApp.
fn describe(sticker: &FinishedSticker) -> String {
    let size = sticker.file.len().div_ceil(1000);
    match &sticker.animation {
        None => tr_with("{} KB of 100", &[&size]),
        Some(animation) => {
            let seconds = decimal((animation.end - animation.start) as f64 / 1000.0);
            let numbers: [&dyn Display; 4] =
                [&size, &seconds, &animation.rate.round(), &animation.quality];
            tr_with(
                "{} KB of 500 · {} s · {} frames per second · quality {}",
                &numbers,
            ) + if animation.quality < LOW_QUALITY {
                tr(" · a shorter part would look better")
            } else {
                ""
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_folder_never_exists() {
        let parent = std::env::temp_dir().join("stickark-new-folder");
        fs::create_dir_all(parent.join("Oguri")).unwrap();
        assert_eq!(new_folder(&parent, "Oguri"), parent.join("Oguri 2"));
        assert_eq!(new_folder(&parent, "Tamamo"), parent.join("Tamamo"));
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn extension_is_added_only_when_missing() {
        let complete = |name: &str| with_extension(Path::new(name), "webp");
        assert_eq!(complete("a/cat.webp"), Path::new("a/cat.webp"));
        assert_eq!(complete("a/cat.WEBP"), Path::new("a/cat.WEBP"));
        assert_eq!(complete("a/cat v1.5"), Path::new("a/cat v1.5.webp"));
    }
}
