// on Windows, do not open a black terminal together with the window
#![cfg_attr(windows, windows_subsystem = "windows")]

mod apng;
mod background;
mod cache;
mod cleanup;
mod cli;
mod clipboard;
mod color;
mod correction;
mod discord;
mod distance;
mod edge_colors;
mod engine;
mod entry;
mod film;
mod fit;
mod flow;
mod fringes;
mod gaps;
mod grid;
mod language;
mod leftovers;
mod lookalikes;
mod maker;
mod models;
mod outline;
mod pack;
mod paint;
mod palette;
mod picture;
mod player;
mod prepare;
mod project;
mod regions;
mod rescue;
mod restore;
mod separate;
mod session;
mod settings;
mod shadow;
mod steady;
mod sticker;
mod strip;
mod texture;
mod timing;
mod webp;
mod white_outline;
mod window;
mod worker;

fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    use_terminal();
    cli::run()
}

/// Without a terminal of its own, the program would say nothing in the one where
/// it was started. This connects them, if there is one.
#[cfg(windows)]
fn use_terminal() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    const PARENT: u32 = u32::MAX;
    // SAFETY: it takes a number and returns another; without a terminal, it only
    // fails
    unsafe { AttachConsole(PARENT) };
}
