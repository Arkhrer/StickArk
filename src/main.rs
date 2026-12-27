mod background;
mod cleanup;
mod distance;
mod edge_colors;
mod engine;
mod fringes;
mod grid;
mod maker;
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

use anyhow::{Context, Result, bail};
use clap::Parser;

use background::Method;
use engine::Processor;
use maker::{Maker, Options, Source};
use pack::{PackInfo, write_pack};
use picture::Treatment;
use sticker::Style;

/// Turns images into stickers.
///
/// With one image, saves one sticker. To make a pack for the phone, give
/// several images and an output that ends in .wastickers.
#[derive(Parser)]
#[command(version, override_usage = "stickark [OPTIONS] <IMAGE>... <OUTPUT>")]
struct Args {
    /// Images to use and, last, where to save: .webp or .png for a sticker,
    /// .wastickers for a pack. The background of the images is removed unless
    /// already transparent
    // a single list, because clap only accepts options in the middle this way
    #[arg(required = true)]
    files: Vec<PathBuf>,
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
    let Some((output, inputs @ [_, ..])) = args.files.split_last() else {
        bail!("give at least one image and, last, where to save");
    };
    match extension(output).as_str() {
        "wastickers" => save_pack(&args, inputs, output),
        "webp" | "png" => save_sticker(&args, inputs, output),
        _ => bail!("the output must end in .webp, .png or .wastickers"),
    }?;
    println!("Saved to {}", output.display());
    Ok(())
}

fn save_sticker(args: &Args, inputs: &[PathBuf], output: &Path) -> Result<()> {
    let [_] = inputs else {
        bail!("several images only fit in a pack; use an output that ends in .wastickers");
    };
    let sticker = Maker::new(options(args)).make(open(inputs)?)?.remove(0);
    let result = if extension(output) == "webp" {
        fs::write(output, sticker.file).map_err(anyhow::Error::from)
    } else {
        sticker.image.save(output).map_err(anyhow::Error::from)
    };
    result.with_context(|| format!("could not save {}", output.display()))
}

fn save_pack(args: &Args, inputs: &[PathBuf], output: &Path) -> Result<()> {
    let file_name = output.file_stem().unwrap_or_default().to_string_lossy();
    let title = args.title.as_deref().unwrap_or(&file_name);
    let author = args.author.as_deref().context("a pack needs --author")?;
    let info = PackInfo::new(title, author, inputs.len())?;

    let stickers = Maker::new(options(args)).make(open(inputs)?)?;
    File::create(output)
        .map_err(Into::into)
        .and_then(|file| write_pack(file, &info, &stickers))
        .with_context(|| format!("could not save {}", output.display()))
}

fn open(inputs: &[PathBuf]) -> Result<Vec<Source>> {
    inputs.iter().map(|input| Source::open(input)).collect()
}

fn options(args: &Args) -> Options {
    Options {
        style: Style {
            line: args.line,
            outline: args.outline,
            shadow: !args.no_shadow,
        },
        treatment: Treatment {
            method: (!args.keep_background).then_some(args.method),
            reduce_noise: args.denoise,
            enlarge: !args.no_enlarge,
            clean_colors: args.clean_colors,
        },
        keep_outline: args.keep_outline,
        clean: args.clean,
        processor: if args.cpu {
            Processor::Cpu
        } else {
            Processor::GraphicsCard
        },
    }
}

/// The end of the file name, in lower case and without the dot.
fn extension(path: &Path) -> String {
    let extension = path.extension().unwrap_or_default();
    extension.to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_can_go_anywhere() {
        let text = "stickark --line 3 one.png --outline 8 two.png pack.wastickers --cpu";
        let args = Args::parse_from(text.split(' '));

        assert_eq!(args.files.len(), 3);
        assert_eq!((args.line, args.outline, args.cpu), (3, 8, true));
    }
}
