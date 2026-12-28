//! Plays an animated sticker, one frame at a time.
//!
//! The frames are decoded only when they appear, since keeping all of them
//! would take a megabyte each.

use std::io::Cursor;
use std::time::Duration;

use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, Frames, RgbaImage};

/// A frame on the screen.
pub struct Showing {
    pub image: RgbaImage,
    pub start: Duration,
    pub duration: Duration,
}

pub struct Player {
    file: Vec<u8>,
    frames: Frames<'static>,
    /// When the next frame starts.
    time: Duration,
}

impl Player {
    pub fn new(file: Vec<u8>) -> Option<Self> {
        let frames = decode(&file)?;
        Some(Self {
            file,
            frames,
            time: Duration::ZERO,
        })
    }

    /// The next frame. After the last comes the first.
    pub fn next_frame(&mut self) -> Option<Showing> {
        let frame = match self.frames.next() {
            Some(frame) => frame,
            None => {
                self.frames = decode(&self.file)?;
                self.time = Duration::ZERO;
                self.frames.next()?
            }
        }
        .ok()?;
        let start = self.time;
        let duration = frame.delay().into();
        self.time += duration;
        Some(Showing {
            image: frame.into_buffer(),
            start,
            duration,
        })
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

        let times = [(); 5].map(|()| {
            let showing = player.next_frame().unwrap();
            (showing.start.as_millis(), showing.duration.as_millis())
        });
        assert_eq!(times, [(0, 50), (50, 70), (0, 50), (50, 70), (0, 50)]);
    }
}
