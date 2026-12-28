mod background;
mod cache;
mod cleanup;
mod cli;
mod clipboard;
mod color;
mod correction;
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
mod regions;
mod rescue;
mod restore;
mod separate;
mod session;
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
    cli::run()
}
