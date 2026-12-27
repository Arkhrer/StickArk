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

use anyhow::{Context, Result, bail};
use clap::Parser;
use image::RgbaImage;

use background::Method;
use cleanup::clean_cutout;
use engine::{Engine, Processor};
use fringes::clean_fringes;
use pack::{PackInfo, encode_sticker, write_pack};
use picture::{Treatment, cut_out, finish_cutout, is_cutout};
use sticker::{Style, make_sticker};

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
    let sticker = create_stickers(args, inputs)?.remove(0);
    let result = if extension(output) == "webp" {
        encode_sticker(&sticker).and_then(|file| Ok(fs::write(output, file)?))
    } else {
        sticker.save(output).map_err(Into::into)
    };
    result.with_context(|| format!("could not save {}", output.display()))
}

fn save_pack(args: &Args, inputs: &[PathBuf], output: &Path) -> Result<()> {
    let file_name = output.file_stem().unwrap_or_default().to_string_lossy();
    let title = args.title.as_deref().unwrap_or(&file_name);
    let author = args.author.as_deref().context("a pack needs --author")?;
    let info = PackInfo::new(title, author, inputs.len())?;

    let stickers = create_stickers(args, inputs)?;
    File::create(output)
        .map_err(Into::into)
        .and_then(|file| write_pack(file, &info, &stickers))
        .with_context(|| format!("could not save {}", output.display()))
}

/// Makes one sticker from each input, in the same order.
fn create_stickers(args: &Args, inputs: &[PathBuf]) -> Result<Vec<RgbaImage>> {
    let mut images = Vec::new();
    for input in inputs {
        let image =
            image::open(input).with_context(|| format!("could not open {}", input.display()))?;
        images.push(image.into_rgba8());
    }

    let has_background: Vec<bool> = images.iter().map(|image| !is_cutout(image)).collect();
    remove_backgrounds(args, &mut images, &has_background)?;

    let style = Style {
        line: args.line,
        outline: args.outline,
        shadow: !args.no_shadow,
    };
    images
        .iter()
        .zip(inputs)
        .zip(has_background)
        .map(|((image, input), had_background)| {
            let cutout = finish(args, image, had_background)
                .with_context(|| format!("there is nothing solid in {}", input.display()))?;
            make_sticker(&cutout, &style)
                .with_context(|| format!("{} is completely transparent", input.display()))
        })
        .collect()
}

/// Cuts out all the images marked in `has_background`, in place.
fn remove_backgrounds(
    args: &Args,
    images: &mut [RgbaImage],
    has_background: &[bool],
) -> Result<()> {
    let marked = images
        .iter_mut()
        .zip(has_background)
        .filter(|(_, marked)| **marked);
    let (places, pictures): (Vec<_>, Vec<_>) = marked
        .map(|(image, _)| {
            let picture = std::mem::take(image); // leaves an empty image there
            (image, picture)
        })
        .unzip();
    if pictures.is_empty() {
        return Ok(()); // no need to start the engine
    }

    let processor = if args.cpu {
        Processor::Cpu
    } else {
        Processor::GraphicsCard
    };
    let treatment = Treatment {
        method: (!args.keep_background).then_some(args.method),
        reduce_noise: args.denoise,
        enlarge: !args.no_enlarge,
        clean_colors: args.clean_colors,
    };
    let mut engine = Engine::start(processor, Box::new(show_progress))?;
    let cutouts = cut_out(&mut engine, pictures, &treatment)?;
    for (place, cutout) in places.into_iter().zip(cutouts) {
        *place = cutout;
    }
    Ok(())
}

/// The last fixes before drawing the effects.
fn finish(args: &Args, image: &RgbaImage, had_background: bool) -> Option<RgbaImage> {
    if had_background {
        if args.keep_background {
            return Some(image.clone());
        }
        return finish_cutout(image, args.keep_outline);
    }
    let mut image = image.clone();
    if args.clean_colors {
        image = clean_fringes(&image);
    }
    if args.clean {
        image = clean_cutout(&image, !args.keep_outline)?;
    }
    Some(image)
}

/// Keeps a single line up to date while a slow task goes on.
fn show_progress(task: &str, done: usize, total: usize) {
    eprint!("\r{task}: {done}/{total}");
    if done == total {
        eprintln!();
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
