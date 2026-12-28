//! Writes WebP files with a chosen quality.
//!
//! The `image` crate only writes WebP without losses, and those files are too
//! large for WhatsApp. This uses libwebp, the official library, written in C.

use std::ptr::{self, NonNull};

use image::RgbaImage;
use libwebp_sys::*;

const BEST_QUALITY: u32 = 95; // above this, files grow without looking better
const WORST_QUALITY: u32 = 10;
/// How well to keep the transparency of animations, from 0 to 100. Below
/// this, soft shadows turn into steps.
const ALPHA_QUALITY: i32 = 75;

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
pub fn encode(image: &RgbaImage, quality: f32) -> Option<Vec<u8>> {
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

/// Encodes an animation that repeats forever. `durations` has the time of each
/// frame, in milliseconds. Returns `None` if libwebp refuses something.
pub fn encode_animation(frames: &[&RgbaImage], durations: &[u32], quality: f32) -> Option<Vec<u8>> {
    let (width, height) = frames.first()?.dimensions();
    let same_size = frames
        .iter()
        .all(|frame| frame.dimensions() == (width, height));
    if !same_size || frames.len() != durations.len() {
        return None;
    }
    let mut config = WebPConfig::new().ok()?;
    config.quality = quality;
    config.alpha_quality = ALPHA_QUALITY;

    let mut encoder = AnimationEncoder::new(width, height)?;
    let mut time = 0;
    for (frame, duration) in frames.iter().zip(durations) {
        encoder.add(frame, time, &config)?;
        time += i32::try_from(*duration).ok()?;
    }
    encoder.finish(time)
}

/// Turns the file of a still image into an animation in which nothing moves: the
/// same image twice. It is not compressed again, so it looks exactly the same.
/// `duration` is the time of each frame, in milliseconds.
pub fn animate_still(file: &[u8], duration: u32) -> Option<Vec<u8>> {
    let mux = Mux::new()?;
    let frame = WebPMuxFrameInfo {
        bitstream: WebPData {
            bytes: file.as_ptr(),
            size: file.len(),
        },
        x_offset: 0,
        y_offset: 0,
        duration: i32::try_from(duration).ok()?,
        id: WebPChunkId::WEBP_CHUNK_ANMF,
        dispose_method: WebPMuxAnimDispose::WEBP_MUX_DISPOSE_NONE,
        // replaces the previous frame; blending would darken a soft shadow
        blend_method: WebPMuxAnimBlend::WEBP_MUX_NO_BLEND,
        pad: [0],
    };
    let forever = WebPMuxAnimParams {
        bgcolor: 0,
        loop_count: 0,
    };
    let mut data = WebPData::default();
    // SAFETY: `mux` is valid, and libwebp only reads the other arguments. It
    // copies the frame, because `copy_data` is 1. When assembling works, `data`
    // points to `size` bytes that are ours to free.
    unsafe {
        let copy_data = 1;
        for _ in 0..2 {
            done(WebPMuxPushFrame(mux.0.as_ptr(), &frame, copy_data))?;
        }
        done(WebPMuxSetAnimationParams(mux.0.as_ptr(), &forever))?;
        done(WebPMuxAssemble(mux.0.as_ptr(), &mut data))?;
        let animation = std::slice::from_raw_parts(data.bytes, data.size).to_vec();
        WebPDataClear(&mut data);
        Some(animation)
    }
}

fn done(result: WebPMuxError) -> Option<()> {
    (result == WebPMuxError::WEBP_MUX_OK).then_some(())
}

/// What puts the parts of a WebP file together, also freed automatically.
struct Mux(NonNull<WebPMux>);

impl Mux {
    fn new() -> Option<Self> {
        NonNull::new(WebPMuxNew()).map(Self)
    }
}

impl Drop for Mux {
    fn drop(&mut self) {
        // SAFETY: it is valid, and nobody can use it after this.
        unsafe { WebPMuxDelete(self.0.as_ptr()) }
    }
}

/// The encoder of libwebp, freed when this goes out of scope, even when an
/// error interrupts the work.
struct AnimationEncoder(NonNull<WebPAnimEncoder>);

impl AnimationEncoder {
    fn new(width: u32, height: u32) -> Option<Self> {
        let (width, height) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
        let version = WebPGetMuxABIVersion();
        // SAFETY: the options are plain numbers, for which zero is valid, and
        // libwebp fills them before they are used.
        let encoder = unsafe {
            let mut options: WebPAnimEncoderOptions = std::mem::zeroed();
            if WebPAnimEncoderOptionsInitInternal(&mut options, version) == 0 {
                return None;
            }
            // a complete frame every few ones, so that errors do not pile up
            options.kmin = 3;
            options.kmax = 5;
            WebPAnimEncoderNewInternal(width, height, &options, version)
        };
        NonNull::new(encoder).map(Self)
    }

    /// Adds a frame that appears at `time`, in milliseconds.
    fn add(&mut self, frame: &RgbaImage, time: i32, config: &WebPConfig) -> Option<()> {
        let mut picture = Picture::new(frame)?;
        // SAFETY: the encoder, the picture and the settings are all valid, and
        // libwebp does not keep the last two after this call.
        let added = unsafe { WebPAnimEncoderAdd(self.0.as_ptr(), &mut picture.0, time, config) };
        (added != 0).then_some(())
    }

    /// Ends the last frame at `time` and returns the file.
    fn finish(self, time: i32) -> Option<Vec<u8>> {
        let mut data = WebPData::default();
        // SAFETY: a null frame is how libwebp marks the end. When assembling
        // works, `data` points to `size` bytes that are ours to free.
        unsafe {
            let encoder = self.0.as_ptr();
            let done = WebPAnimEncoderAdd(encoder, ptr::null_mut(), time, ptr::null()) != 0
                && WebPAnimEncoderAssemble(encoder, &mut data) != 0;
            let file = (done && !data.bytes.is_null())
                .then(|| std::slice::from_raw_parts(data.bytes, data.size).to_vec());
            WebPDataClear(&mut data);
            file
        }
    }
}

impl Drop for AnimationEncoder {
    fn drop(&mut self) {
        // SAFETY: the encoder is valid, and nobody can use it after this.
        unsafe { WebPAnimEncoderDelete(self.0.as_ptr()) }
    }
}

/// An image in the format of libwebp, also freed automatically.
struct Picture(WebPPicture);

impl Picture {
    fn new(image: &RgbaImage) -> Option<Self> {
        let mut picture = Self(WebPPicture::new().ok()?);
        picture.0.width = i32::try_from(image.width()).ok()?;
        picture.0.height = i32::try_from(image.height()).ok()?;
        picture.0.use_argb = 1;
        let row_length = picture.0.width.checked_mul(4)?;
        // SAFETY: `image` has `height` rows of `row_length` bytes, and libwebp
        // copies them.
        let imported =
            unsafe { WebPPictureImportRGBA(&mut picture.0, image.as_raw().as_ptr(), row_length) };
        (imported != 0).then_some(picture)
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: the picture was initialized in `new`.
        unsafe { WebPPictureFree(&mut self.0) }
    }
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

    #[test]
    fn animation_keeps_frames_and_times() {
        use image::AnimationDecoder;
        use image::codecs::webp::WebPDecoder;

        let color = |red| RgbaImage::from_pixel(64, 64, Rgba([red, 40, 90, 255]));
        let (first, second) = (color(20), color(220));
        let file = encode_animation(&[&first, &second], &[120, 300], 80.0).unwrap();

        let decoder = WebPDecoder::new(std::io::Cursor::new(file)).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        let times: Vec<u32> = frames
            .iter()
            .map(|f| f.delay().numer_denom_ms().0)
            .collect();
        assert_eq!(times, [120, 300]);
        assert!(frames[1].buffer().get_pixel(30, 30)[0] > 200);
    }

    #[test]
    fn a_still_image_becomes_an_animation_that_looks_the_same() {
        use image::AnimationDecoder;
        use image::codecs::webp::WebPDecoder;

        // half transparent on one side, as a soft shadow
        let image = RgbaImage::from_fn(64, 64, |x, _| {
            Rgba([200, 40, 90, if x < 32 { 120 } else { 255 }])
        });
        let still = encode(&image, 90.0).unwrap();
        let before = image::load_from_memory(&still).unwrap().into_rgba8();

        let animation = animate_still(&still, 1000).unwrap();
        let decoder = WebPDecoder::new(std::io::Cursor::new(&animation)).unwrap();
        assert!(decoder.has_animation());
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        for frame in &frames {
            assert_eq!(frame.delay().numer_denom_ms(), (1000, 1));
            assert_eq!(frame.buffer(), &before);
        }
        assert!(animate_still(b"not an image", 1000).is_none());
    }

    #[test]
    fn animation_refuses_mixed_sizes() {
        let (small, large) = (RgbaImage::new(10, 10), RgbaImage::new(20, 20));
        assert!(encode_animation(&[&small, &large], &[100, 100], 80.0).is_none());
        assert!(encode_animation(&[], &[], 80.0).is_none());
    }
}
