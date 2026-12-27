mod cleanup;
mod distance;
mod fringes;
mod grid;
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

use cleanup::clean_cutout;
use fringes::clean_fringes;
use sticker::{Style, make_sticker};

/// Turns a cutout image into a sticker.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Image with a transparent background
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
    /// Fix the specks, holes and rough edges left by background removal
    #[arg(long)]
    clean: bool,
    /// With --clean, keep a white outline that came with the image
    #[arg(long, requires = "clean")]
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

    let mut cutout = image::open(&args.input)
        .with_context(|| format!("could not open {}", args.input.display()))?
        .into_rgba8();
    if args.clean_colors {
        cutout = clean_fringes(&cutout);
    }
    if args.clean {
        cutout = clean_cutout(&cutout, !args.keep_outline)
            .context("there is nothing solid in the image")?;
    }
    let sticker = make_sticker(&cutout, &style).context("the image is completely transparent")?;
    sticker
        .save(&args.output)
        .with_context(|| format!("could not save {}", args.output.display()))?;

    println!("Saved to {}", args.output.display());
    Ok(())
}
