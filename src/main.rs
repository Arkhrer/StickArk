mod background;
mod cleanup;
mod distance;
mod edge_colors;
mod engine;
mod fringes;
mod grid;
mod models;
mod outline;
mod paint;
mod prepare;
mod regions;
mod shadow;
mod sticker;
mod white_outline;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;

use background::{Method, is_cutout, remove_background};
use cleanup::clean_cutout;
use edge_colors::recover_edge_colors;
use engine::{Engine, Processor};
use fringes::clean_fringes;
use sticker::{Style, make_sticker};

/// Turns an image into a sticker.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Image to use; its background is removed unless it is already transparent
    input: PathBuf,
    /// Where to save the sticker (.webp or .png)
    output: PathBuf,
    /// Width of the black line around the image, in pixels (0 for none)
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(0..=20))]
    line: u32,
    /// Width of the white outline, in pixels (0 for none)
    #[arg(long, default_value_t = 14, value_parser = clap::value_parser!(u32).range(0..=60))]
    outline: u32,
    /// Leave out the soft shadow
    #[arg(long)]
    no_shadow: bool,
    /// Leave the background of the image alone
    #[arg(long)]
    keep_background: bool,
    /// How to find the subject when removing the background
    #[arg(long, value_enum, default_value_t = Method::Vote)]
    method: Method,
    /// Remove the background without using the graphics card
    #[arg(long)]
    cpu: bool,
    /// Fix the specks, holes and rough edges of an image already cut out by
    /// another program (always done when the background is removed here)
    #[arg(long)]
    clean: bool,
    /// Keep a white outline that came with the image
    #[arg(long)]
    keep_outline: bool,
    /// Remove the colored fringes that JPEG and video leave around lines
    #[arg(long)]
    clean_colors: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let style = Style {
        line: args.line,
        outline: args.outline,
        shadow: !args.no_shadow,
    };

    let mut image = image::open(&args.input)
        .with_context(|| format!("could not open {}", args.input.display()))?
        .into_rgba8();
    if args.clean_colors {
        image = clean_fringes(&image);
    }
    let has_background = !args.keep_background && !is_cutout(&image);
    if has_background {
        let processor = if args.cpu {
            Processor::Cpu
        } else {
            Processor::GraphicsCard
        };
        image = Engine::start(processor)
            .and_then(|mut engine| remove_background(&mut engine, &image, args.method))
            .context("could not remove the background")?;
    }
    if has_background || args.clean {
        image = clean_cutout(&image, !args.keep_outline)
            .context("there is nothing solid in the image")?;
    }
    if has_background {
        image = recover_edge_colors(&image);
    }
    let sticker = make_sticker(&image, &style).context("the image is completely transparent")?;
    sticker
        .save(&args.output)
        .with_context(|| format!("could not save {}", args.output.display()))?;

    println!("Saved to {}", args.output.display());
    Ok(())
}
