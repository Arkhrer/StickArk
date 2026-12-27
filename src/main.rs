mod background;
mod cleanup;
mod distance;
mod edge_colors;
mod engine;
mod fringes;
mod grid;
mod models;
mod outline;
mod pack;
mod paint;
mod picture;
mod prepare;
mod regions;
mod restore;
mod shadow;
mod sticker;
mod webp;
mod white_outline;

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use image::RgbaImage;

use background::Method;
use cleanup::clean_cutout;
use engine::{Engine, Processor};
use fringes::clean_fringes;
use pack::{PackInfo, encode_sticker, write_pack};
use picture::{Treatment, is_cutout, treat};
use sticker::{Style, make_sticker};

/// Turns images into stickers.
///
/// With one image, saves one sticker. To make a pack for the phone, give
/// several images and an output that ends in .wastickers.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Images to use; their background is removed unless already transparent
    #[arg(required = true)]
    inputs: Vec<PathBuf>,
    /// Where to save: .webp or .png for a sticker, .wastickers for a pack
    output: PathBuf,
    /// Name of the pack [default: the name of the output file]
    #[arg(long)]
    title: Option<String>,
    /// Who made the pack (required for packs)
    #[arg(long)]
    author: Option<String>,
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
    match extension(&args.output).as_str() {
        "wastickers" => save_pack(&args),
        "webp" | "png" => save_sticker(&args),
        _ => bail!("the output must end in .webp, .png or .wastickers"),
    }?;
    println!("Saved to {}", args.output.display());
    Ok(())
}

fn save_sticker(args: &Args) -> Result<()> {
    let [input] = args.inputs.as_slice() else {
        bail!("several images only fit in a pack; use an output that ends in .wastickers");
    };
    let sticker = create_sticker(input, args, &mut None)?;
    let result = if extension(&args.output) == "webp" {
        encode_sticker(&sticker).and_then(|file| Ok(fs::write(&args.output, file)?))
    } else {
        sticker.save(&args.output).map_err(Into::into)
    };
    result.with_context(|| format!("could not save {}", args.output.display()))
}

fn save_pack(args: &Args) -> Result<()> {
    let file_name = args
        .output
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let title = args.title.as_deref().unwrap_or(&file_name);
    let author = args.author.as_deref().context("a pack needs --author")?;
    let info = PackInfo::new(title, author, args.inputs.len())?;
    for input in &args.inputs {
        ensure!(input.is_file(), "could not find {}", input.display());
    }

    let mut engine = None;
    let mut stickers = Vec::new();
    for (number, input) in (1..).zip(&args.inputs) {
        println!("{number}/{}: {}", args.inputs.len(), input.display());
        let sticker = create_sticker(input, args, &mut engine)
            .with_context(|| format!("could not make a sticker from {}", input.display()))?;
        stickers.push(sticker);
    }
    File::create(&args.output)
        .map_err(Into::into)
        .and_then(|file| write_pack(file, &info, &stickers))
        .with_context(|| format!("could not save {}", args.output.display()))
}

/// Does everything from the image file to the finished sticker. `engine` is
/// started only if an image needs it, and then kept for the next ones.
fn create_sticker(input: &Path, args: &Args, engine: &mut Option<Engine>) -> Result<RgbaImage> {
    let mut image = image::open(input)
        .with_context(|| format!("could not open {}", input.display()))?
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
        let engine = match engine {
            Some(engine) => engine,
            None => {
                let processor = if args.cpu {
                    Processor::Cpu
                } else {
                    Processor::GraphicsCard
                };
                engine.insert(Engine::start(processor)?)
            }
        };
        image = treat(engine, image, &treatment)?;
    }

    let style = Style {
        line: args.line,
        outline: args.outline,
        shadow: !args.no_shadow,
    };
    make_sticker(&image, &style).context("the image is completely transparent")
}

/// The end of the file name, in lower case and without the dot.
fn extension(path: &Path) -> String {
    let extension = path.extension().unwrap_or_default();
    extension.to_string_lossy().to_lowercase()
}
