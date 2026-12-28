//! Reads what was copied in another program: files, from a file manager, or an
//! image, from a browser or a screenshot.

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use arboard::{Clipboard, Error, ImageData};
use image::RgbaImage;

use crate::language::tr;

pub enum Copied {
    Files(Vec<PathBuf>),
    Image(RgbaImage),
}

/// Waits for the program that has the content, so do not call it in the thread
/// of the window.
pub fn read() -> Result<Copied> {
    let mut clipboard = Clipboard::new().context(tr("could not reach the clipboard"))?;
    // files come first: some programs also offer a picture of them, and the
    // file itself may be an animation
    if let Ok(files) = clipboard.get().file_list()
        && !files.is_empty()
    {
        return Ok(Copied::Files(files));
    }
    match clipboard.get_image() {
        Ok(image) => to_image(image).map(Copied::Image),
        Err(Error::ContentNotAvailable) => Err(anyhow!(tr("there is no image to paste"))),
        Err(error) => Err(error).context(tr("could not paste")),
    }
}

fn to_image(image: ImageData) -> Result<RgbaImage> {
    let (width, height) = (image.width.try_into()?, image.height.try_into()?);
    RgbaImage::from_raw(width, height, image.bytes.into_owned())
        .context(tr("the copied image is incomplete"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pixels_stay_in_place() {
        let copied = |bytes: Vec<u8>| ImageData {
            width: 2,
            height: 1,
            bytes: bytes.into(),
        };
        let image = to_image(copied(vec![1, 2, 3, 4, 5, 6, 7, 8])).unwrap();
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(image.get_pixel(1, 0).0, [5, 6, 7, 8]);
        assert!(to_image(copied(vec![1, 2, 3])).is_err());
    }
}
