//! Plays an animated sticker, one frame at a time.
//!
//! The frames are decoded only when they appear, since keeping all of them
//! would take a megabyte each.

use std::io::Cursor;
use std::time::Duration;

use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, Frames, RgbaImage};

pub struct Player {
    file: Vec<u8>,
    frames: Frames<'static>,
}

impl Player {
    pub fn new(file: Vec<u8>) -> Option<Self> {
        let frames = decode(&file)?;
        Some(Self { file, frames })
    }

    /// The next frame and how long it stays. After the last comes the first.
    pub fn next_frame(&mut self) -> Option<(RgbaImage, Duration)> {
        let frame = match self.frames.next() {
            Some(frame) => frame,
            None => {
                self.frames = decode(&self.file)?;
                self.frames.next()?
            }
        }
        .ok()?;
        let duration = frame.delay().into();
        Some((frame.into_buffer(), duration))
    }
}

fn decode(file: &[u8]) -> Option<Frames<'static>> {
    let decoder = WebPDecoder::new(Cursor::new(file.to_vec())).ok()?;
    Some(decoder.into_frames())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webp::encode_animation;
    use image::Rgba;

    #[test]
    fn starts_again_after_the_end() {
        let gray = |value| RgbaImage::from_pixel(32, 32, Rgba([value, value, value, 255]));
        let file = encode_animation(&[&gray(20), &gray(220)], &[50, 70], 90.0).unwrap();
        let mut player = Player::new(file).unwrap();

        let times: Vec<u128> = (0..5)
            .map(|_| player.next_frame().unwrap().1.as_millis())
            .collect();
        assert_eq!(times, [50, 70, 50, 70, 50]);
    }
}
