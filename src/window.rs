//! The window. What it shows is described in the `ui` folder; here is what
//! happens when the person uses it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::Result;
use image::RgbaImage;
use rfd::AsyncFileDialog;
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::maker::Source;

slint::include_modules!(); // the code generated from ui/main.slint

const EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];

/// Opens the window with some images and waits until it is closed.
pub fn run(files: &[PathBuf]) -> Result<()> {
    let window = MainWindow::new()?;
    let app = Rc::new(RefCell::new(App::new(&window)));
    app.borrow_mut().add(files);

    window.on_add({
        let app = app.clone();
        move || choose_images(app.clone())
    });
    window.on_remove({
        let app = app.clone();
        move || app.borrow_mut().remove()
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

struct Sticker {
    id: i32,
    name: String,
    animated: bool,
    original: Image,
}

/// Everything the window knows.
struct App {
    window: slint::Weak<MainWindow>,
    items: Rc<VecModel<Item>>,
    stickers: Vec<Sticker>,
    next_id: i32,
    animated_tab: bool,
    selected: Option<i32>,
    problem: String,
}

impl App {
    fn new(window: &MainWindow) -> Self {
        let items = Rc::new(VecModel::default());
        window.set_items(items.clone().into());
        Self {
            window: window.as_weak(),
            items,
            stickers: Vec::new(),
            next_id: 0,
            animated_tab: false,
            selected: None,
            problem: String::new(),
        }
    }

    fn add(&mut self, files: &[PathBuf]) {
        self.problem.clear();
        for file in files {
            match Source::open(file) {
                Ok(source) => {
                    self.stickers.push(Sticker {
                        id: self.next_id,
                        name: name_of(file),
                        animated: source.is_animated(),
                        original: to_slint(&source.preview()),
                    });
                    self.animated_tab = source.is_animated();
                    self.selected = Some(self.next_id);
                    self.next_id += 1;
                }
                Err(error) => self.problem = format!("{error:#}"),
            }
        }
        self.refresh();
    }

    /// Removes the selected sticker and selects the one that takes its place.
    fn remove(&mut self) {
        let Some(position) = self
            .in_tab()
            .position(|sticker| Some(sticker.id) == self.selected)
        else {
            return;
        };
        self.stickers
            .retain(|sticker| Some(sticker.id) != self.selected);
        let ids: Vec<i32> = self.in_tab().map(|sticker| sticker.id).collect();
        self.selected = ids.get(position).or(ids.last()).copied();
        self.refresh();
    }

    fn select(&mut self, id: i32) {
        self.selected = Some(id);
        self.problem.clear();
        self.refresh();
    }

    fn show_tab(&mut self, animated: bool) {
        self.animated_tab = animated;
        let first = self.in_tab().next().map(|sticker| sticker.id);
        self.selected = first;
        self.problem.clear();
        self.refresh();
    }

    fn in_tab(&self) -> impl Iterator<Item = &Sticker> {
        self.stickers
            .iter()
            .filter(|sticker| sticker.animated == self.animated_tab)
    }

    /// Makes the window show the current situation.
    fn refresh(&self) {
        let Some(window) = self.window.upgrade() else {
            return; // already closed
        };
        let items: Vec<Item> = self
            .in_tab()
            .map(|sticker| Item {
                id: sticker.id,
                name: sticker.name.as_str().into(),
                thumbnail: sticker.original.clone(),
            })
            .collect();
        self.items.set_vec(items);

        let animated = self.stickers.iter().filter(|sticker| sticker.animated);
        let animated = animated.count();
        window.set_animated_count(animated as i32);
        window.set_still_count((self.stickers.len() - animated) as i32);
        window.set_animated_tab(self.animated_tab);

        let selected = self
            .in_tab()
            .find(|sticker| Some(sticker.id) == self.selected);
        window.set_selected(selected.map_or(-1, |sticker| sticker.id));
        window.set_picture(selected.map_or_else(Image::default, |s| s.original.clone()));
        window.set_message(self.problem.as_str().into());
    }
}

fn name_of(file: &Path) -> String {
    file.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn to_slint(image: &RgbaImage) -> Image {
    let (width, height) = image.dimensions();
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        image.as_raw(),
        width,
        height,
    ))
}
