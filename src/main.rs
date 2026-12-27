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
mod picture;
mod prepare;
mod regions;
mod restore;
mod shadow;
mod sticker;
mod webp;
mod white_outline;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Parser;
use image::RgbaImage;

use background::Method;
use cleanup::clean_cutout;
use engine::{Engine, Processor};
use fringes::clean_fringes;
use picture::{Treatment, is_cutout, treat};
use sticker::{Style, make_sticker};
use webp::encode_within;

/// WhatsApp refuses stickers larger than this, in bytes.
const MAX_STICKER_BYTES: usize = 100_000;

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
    #[arg(long, value_enum, default_value_t = Method::Ben3)]
    method: Method,
    /// Remove grain and JPEG artifacts
    #[arg(long)]
    denoise: bool,
    /// Do not use AI to enlarge small images
    #[arg(long)]
    no_enlarge: bool,
    /// Run the AI models without the graphics card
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
    if is_cutout(&image) {
        if args.clean_colors {
            image = clean_fringes(&image);
        }
        if args.clean {
            image = clean_cutout(&image, !args.keep_outline)
                .context("there is nothing solid in the image")?;
        }
    } else {
        let treatment = Treatment {
            method: (!args.keep_background).then_some(args.method),
            reduce_noise: args.denoise,
            enlarge: !args.no_enlarge,
            clean_colors: args.clean_colors,
            keep_outline: args.keep_outline,
        };
        let processor = if args.cpu {
            Processor::Cpu
        } else {
            Processor::GraphicsCard
        };
        image = treat(&mut Engine::start(processor)?, image, &treatment)?;
    }
    let sticker = make_sticker(&image, &style).context("the image is completely transparent")?;
    save(&sticker, &args.output)
        .with_context(|| format!("could not save {}", args.output.display()))?;

    println!("Saved to {}", args.output.display());
    Ok(())
}

/// WebP files are made to fit in WhatsApp; the other formats keep everything.
fn save(sticker: &RgbaImage, path: &Path) -> Result<()> {
    if path
        .extension()
        .is_some_and(|extension| extension == "webp")
    {
        let file =
            encode_within(sticker, MAX_STICKER_BYTES).context("it does not fit in 100 KB")?;
        fs::write(path, file)?;
    } else {
        sticker.save(path)?;
    }
    Ok(())
}
