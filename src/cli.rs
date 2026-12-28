//! The command line.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use clap::Parser;

use crate::background::Method;
use crate::color::{Rgb, read_color};
use crate::discord::{convert, file_names};
use crate::engine::Processor;
use crate::entry::name_of;
use crate::maker::{Maker, Options, Source, Timing};
use crate::pack::{AnimationInfo, FinishedSticker, LOW_QUALITY, PackInfo, write_pack};
use crate::picture::Treatment;
use crate::shadow::Shadow;
use crate::sticker::Style;
use crate::texture::Texture;
use crate::window;

/// Turns images into stickers.
///
/// With one image or GIF, saves one sticker. To make a pack for the phone, give
/// several of them and an output that ends in .wastickers. For Discord, use
/// --discord and an output that ends in .png, or a folder.
#[derive(Parser)]
#[command(
    version,
    override_usage = "stickark [OPTIONS] <IMAGE>... <OUTPUT>\n       stickark [--window <IMAGE>...]"
)]
struct Args {
    /// Images or GIFs to use and, last, where to save: .webp or .png for a
    /// sticker, .wastickers for a pack. The background of the images is removed
    /// unless already transparent
    // a single list, because clap only accepts options in the middle this way
    files: Vec<PathBuf>,
    /// Open the window with these images. Without any file, it opens empty
    #[arg(long)]
    window: bool,
    /// Save for Discord: smaller images, always in .png, with at most 5 seconds.
    /// The output can be a folder, for one or more images
    #[arg(long)]
    discord: bool,
    /// Name of the pack [default: the name of the output file]
    #[arg(long)]
    title: Option<String>,
    /// Who made the pack (required for packs)
    #[arg(long)]
    author: Option<String>,
    /// Where to start in an animation, in seconds
    #[arg(long, default_value_t = 0.0, value_parser = seconds)]
    start: f64,
    /// Where to stop in an animation, in seconds [default: the end]
    #[arg(long, value_parser = seconds)]
    end: Option<f64>,
    /// Use the shortest part of an animation that repeats without a jump
    /// (always done if it is longer than the 10 seconds WhatsApp accepts)
    #[arg(long = "loop")]
    find_loop: bool,
    /// The most frames per second in an animation
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(2..=50))]
    fps: u32,
    /// Width of the line around the image, in pixels (0 for none)
    #[arg(long, default_value_t = Style::default().line, value_parser = clap::value_parser!(u32).range(0..=20))]
    line: u32,
    /// Color of the line, like #ff8800
    #[arg(long, default_value = "#000000", value_parser = color)]
    line_color: Rgb,
    /// Width of the white outline, in pixels (0 for none)
    #[arg(long, default_value_t = Style::default().outline, value_parser = clap::value_parser!(u32).range(0..=60))]
    outline: u32,
    /// What the outline is made of
    #[arg(long, value_enum, default_value_t = Style::default().texture)]
    texture: Texture,
    /// The shadow behind the sticker
    #[arg(long, value_enum, default_value_t = Style::default().shadow)]
    shadow: Shadow,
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

pub fn run() -> Result<()> {
    let args = Args::parse();
    let projects = args.files.iter().any(|file| window::is_project(file));
    if args.window || args.files.is_empty() || projects {
        return window::run(&args.files);
    }
    let Some((output, inputs @ [_, ..])) = args.files.split_last() else {
        bail!("give at least one image and, last, where to save");
    };
    match extension(output).as_str() {
        "png" | "" if args.discord => save_for_discord(&args, inputs, output),
        _ if args.discord => bail!("with --discord, the output must be a .png or a folder"),
        "wastickers" => save_pack(&args, inputs, output),
        "webp" | "png" => save_sticker(&args, inputs, output),
        _ => bail!("the output must end in .webp, .png or .wastickers"),
    }?;
    println!("Saved to {}", output.display());
    Ok(())
}

fn save_sticker(args: &Args, inputs: &[PathBuf], output: &Path) -> Result<()> {
    let [input] = inputs else {
        bail!("several images only fit in a pack; use an output that ends in .wastickers");
    };
    let source = Source::open(input)?;
    ensure!(
        extension(output) == "webp" || !source.is_animated(),
        "an animated sticker must be saved as .webp"
    );
    let sticker = make(args, vec![source])?.remove(0);
    let result = if extension(output) == "webp" {
        fs::write(output, sticker.file).map_err(anyhow::Error::from)
    } else {
        sticker.image.save(output).map_err(anyhow::Error::from)
    };
    result.with_context(|| format!("could not save {}", output.display()))
}

fn save_for_discord(args: &Args, inputs: &[PathBuf], output: &Path) -> Result<()> {
    let to_folder = extension(output).is_empty();
    ensure!(
        to_folder || inputs.len() == 1,
        "several images need a folder as the output"
    );
    let sources: Vec<Source> = inputs
        .iter()
        .map(|input| Source::open(input))
        .collect::<Result<_>>()?;
    let stickers = make(args, sources)?;
    let files: Vec<PathBuf> = if to_folder {
        fs::create_dir_all(output)
            .with_context(|| format!("could not create {}", output.display()))?;
        let names: Vec<String> = inputs.iter().map(|input| name_of(input)).collect();
        let names = file_names(names.iter().map(String::as_str));
        names.iter().map(|name| output.join(name)).collect()
    } else {
        vec![output.to_path_buf()]
    };
    for (sticker, file) in stickers.iter().zip(files) {
        let converted = convert(sticker)?;
        if converted.shortened {
            println!(
                "{}: only the first 5 seconds, the most Discord accepts",
                file.display()
            );
        }
        fs::write(&file, converted.file)
            .with_context(|| format!("could not save {}", file.display()))?;
    }
    Ok(())
}

fn save_pack(args: &Args, inputs: &[PathBuf], output: &Path) -> Result<()> {
    let file_name = output.file_stem().unwrap_or_default().to_string_lossy();
    let title = args.title.as_deref().unwrap_or(&file_name);
    let author = args.author.as_deref().context("a pack needs --author")?;
    let info = PackInfo::new(title, author, inputs.len())?;

    let sources: Vec<Source> = inputs
        .iter()
        .map(|input| Source::open(input))
        .collect::<Result<_>>()?;
    let stickers = make(args, sources)?;
    let stickers: Vec<&FinishedSticker> = stickers.iter().collect();
    File::create(output)
        .map_err(Into::into)
        .and_then(|file| write_pack(file, &info, &stickers))
        .with_context(|| format!("could not save {}", output.display()))
}

fn make(args: &Args, sources: Vec<Source>) -> Result<Vec<FinishedSticker>> {
    let processor = if args.cpu {
        Processor::Cpu
    } else {
        Processor::GraphicsCard
    };
    let style = Style {
        line: args.line,
        line_color: args.line_color,
        outline: args.outline,
        texture: args.texture,
        shadow: args.shadow,
    };
    let mut maker = Maker::new(processor, Arc::new(show_progress));
    let stickers = maker.make(sources, &options(args), &style)?;
    for (sticker, input) in stickers.iter().zip(&args.files) {
        if let Some(animation) = &sticker.animation {
            describe(input, sticker, animation);
        }
    }
    Ok(stickers)
}

fn options(args: &Args) -> Options {
    let milliseconds = |seconds: f64| (seconds * 1000.0).round() as u32;
    Options {
        treatment: Treatment {
            method: (!args.keep_background).then_some(args.method),
            reduce_noise: args.denoise,
            enlarge: !args.no_enlarge,
            clean_colors: args.clean_colors,
        },
        keep_outline: args.keep_outline,
        clean: args.clean,
        timing: Timing {
            start: milliseconds(args.start),
            end: args.end.map(milliseconds),
            find_loop: args.find_loop,
            rate: args.fps.into(),
        },
    }
}

/// Keeps a single line up to date while a slow task goes on.
fn show_progress(task: &str, done: usize, total: usize) -> Result<()> {
    eprint!("\r{task}: {done}/{total}");
    if done == total {
        eprintln!();
    }
    Ok(())
}

fn describe(input: &Path, sticker: &FinishedSticker, animation: &AnimationInfo) {
    println!(
        "{}: from {:.2} s to {:.2} s, {:.0} frames per second, quality {}, {} KB",
        input.file_name().unwrap_or_default().display(),
        animation.start as f64 / 1000.0,
        animation.end as f64 / 1000.0,
        animation.rate,
        animation.quality,
        sticker.file.len() / 1000
    );
    if animation.quality < LOW_QUALITY {
        println!("  It was compressed a lot; a shorter part would look better.");
    }
}

/// Reads a time given by the person.
fn seconds(text: &str) -> Result<f64, String> {
    match text.replace(',', ".").parse() {
        Ok(value) if (0.0..=3600.0).contains(&value) => Ok(value),
        _ => Err("expected a number of seconds, such as 1.5".to_string()),
    }
}

fn color(text: &str) -> Result<Rgb, String> {
    read_color(text).ok_or_else(|| "expected a color such as #ff8800".to_string())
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
        let text =
            "stickark --line 3 --line-color #f80 one.png --outline 8 two.png pack.wastickers --cpu";
        let args = Args::parse_from(text.split(' '));

        assert_eq!(args.files.len(), 3);
        assert_eq!((args.line, args.outline, args.cpu), (3, 8, true));
        assert_eq!(args.line_color, [255, 136, 0]);
    }

    #[test]
    fn seconds_accept_a_comma() {
        assert_eq!(seconds("1,5"), Ok(1.5));
        assert!(seconds("-1").is_err());
        assert!(seconds("a lot").is_err());
    }
}
