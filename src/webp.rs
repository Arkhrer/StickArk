//! Writes WebP files with a chosen quality.
//!
//! The `image` crate only writes WebP without losses, and those files are too
//! large for WhatsApp. This uses libwebp, the official library, written in C.

use std::ptr;

use image::RgbaImage;
use libwebp_sys::{WebPEncodeRGBA, WebPFree};

const BEST_QUALITY: u32 = 95; // above this, files grow without looking better
const WORST_QUALITY: u32 = 10;

/// Encodes with the best quality that takes at most `limit` bytes, or returns
/// `None` if not even the worst one fits.
pub fn encode_within(image: &RgbaImage, limit: usize) -> Option<Vec<u8>> {
    (WORST_QUALITY..=BEST_QUALITY)
        .rev()
        .step_by(5)
        .filter_map(|quality| encode(image, quality as f32))
        .find(|file| file.len() <= limit)
}

/// `quality` goes from 0 to 100. Returns `None` if libwebp refuses the image.
fn encode(image: &RgbaImage, quality: f32) -> Option<Vec<u8>> {
    let width = i32::try_from(image.width()).ok()?;
    let height = i32::try_from(image.height()).ok()?;
    let row_length = width.checked_mul(4)?; // bytes: red, green, blue, alpha

    let mut output = ptr::null_mut();
    // SAFETY: `image` has exactly `height` rows of `row_length` bytes, and
    // libwebp only reads them. `output` is a valid place for it to write to.
    let length = unsafe {
        let pixels = image.as_raw().as_ptr();
        WebPEncodeRGBA(pixels, width, height, row_length, quality, &mut output)
    };
    if output.is_null() {
        return None;
    }
    // SAFETY: libwebp allocated `length` bytes at `output`, and nobody else
    // uses them. They are copied to a `Vec` and then returned to libwebp.
    let file = unsafe {
        let file = std::slice::from_raw_parts(output, length).to_vec();
        WebPFree(output.cast());
        file
    };
    (!file.is_empty()).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba};

    /// An image with a lot of detail, which takes many bytes.
    fn detailed() -> RgbaImage {
        RgbaImage::from_fn(200, 200, |x, y| {
            let value = (x * 7919 + y * 104_729) % 251;
            Rgba([value as u8, (value * 3) as u8, (value * 7) as u8, 255])
        })
    }

    #[test]
    fn the_file_can_be_read_back() {
        let image = RgbaImage::from_pixel(30, 20, Rgba([200, 60, 60, 255]));
        let file = encode_within(&image, 100_000).unwrap();
        let read = image::load_from_memory_with_format(&file, ImageFormat::WebP)
            .unwrap()
            .into_rgba8();

        assert_eq!(read.dimensions(), (30, 20));
        let (before, after) = (image.get_pixel(15, 10), read.get_pixel(15, 10));
        assert!((0..4).all(|i| before[i].abs_diff(after[i]) <= 8));
    }

    #[test]
    fn respects_the_limit() {
        let best = encode(&detailed(), 95.0).unwrap().len();
        let limit = best / 2;

        assert!(encode_within(&detailed(), limit).unwrap().len() <= limit);
        assert!(encode_within(&detailed(), 10).is_none());
    }

    #[test]
    fn an_empty_image_is_refused() {
        assert!(encode(&RgbaImage::new(0, 0), 80.0).is_none());
    }
}
