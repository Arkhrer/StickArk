mod background;
mod cache;
mod cleanup;
mod cli;
mod distance;
mod edge_colors;
mod engine;
mod entry;
mod film;
mod fit;
#[cfg_attr(not(test), expect(dead_code))] // until the brush uses it
mod flow;
mod fringes;
mod grid;
mod maker;
mod models;
mod outline;
mod pack;
mod paint;
mod picture;
mod player;
mod prepare;
mod regions;
mod restore;
mod session;
mod shadow;
mod steady;
mod sticker;
mod strip;
mod timing;
mod webp;
mod white_outline;
mod window;
mod worker;

fn main() -> anyhow::Result<()> {
    cli::run()
}
