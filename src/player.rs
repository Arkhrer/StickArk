//! Plays what is in the preview, one frame at a time.

use std::io::Cursor;
use std::rc::Rc;
use std::time::Duration;

use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, Frames, RgbaImage};

use crate::strip::Strip;
use crate::timing::{Shot, cut};

/// A frame on the screen.
pub struct Showing {
    pub image: RgbaImage,
    pub start: Duration,
    pub duration: Duration,
}

pub trait Player {
    /// The next frame. After the last comes the first.
    fn next_frame(&mut self) -> Option<Showing>;
}

/// Plays a finished sticker. The frames are decoded only when they appear, since
/// keeping all of them would take a megabyte each.
pub struct StickerPlayer {
    file: Vec<u8>,
    frames: Frames<'static>,
    /// When the next frame starts.
    time: Duration,
}

impl StickerPlayer {
    pub fn new(file: Vec<u8>) -> Option<Self> {
        let frames = decode(&file)?;
        Some(Self {
            file,
            frames,
            time: Duration::ZERO,
        })
    }
}

impl Player for StickerPlayer {
    fn next_frame(&mut self) -> Option<Showing> {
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

/// Plays a part of the original animation.
pub struct PartPlayer {
    strip: Rc<Strip>,
    shots: Vec<Shot>,
    next: usize,
    /// When the next frame starts.
    time: Duration,
}

impl PartPlayer {
    pub fn new(strip: Rc<Strip>, (start, end): (u32, u32)) -> Self {
        Self {
            shots: cut(&strip.durations, start, end),
            strip,
            next: 0,
            time: Duration::ZERO,
        }
    }
}

impl Player for PartPlayer {
    fn next_frame(&mut self) -> Option<Showing> {
        if self.next == self.shots.len() {
            self.next = 0;
            self.time = Duration::ZERO;
        }
        let shot = self.shots.get(self.next)?;
        let start = self.time;
        let duration = Duration::from_millis(shot.duration.into());
        self.next += 1;
        self.time += duration;
        Some(Showing {
            image: self.strip.frames[shot.frame].clone(),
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
        let mut player = StickerPlayer::new(file).unwrap();

        let times = [(); 5].map(|()| {
            let showing = player.next_frame().unwrap();
            (showing.start.as_millis(), showing.duration.as_millis())
        });
        assert_eq!(times, [(0, 50), (50, 70), (0, 50), (50, 70), (0, 50)]);
    }

    #[test]
    fn plays_only_the_part() {
        let gray = |value| RgbaImage::from_pixel(1, 1, Rgba([value, value, value, 255]));
        let strip = Strip::new([10, 20, 30, 40].map(gray).into(), vec![50; 4], (0, 200));
        let mut player = PartPlayer::new(Rc::new(strip), (50, 150));

        let frames = [(); 3].map(|()| {
            let showing = player.next_frame().unwrap();
            (showing.image.get_pixel(0, 0)[0], showing.start.as_millis())
        });
        assert_eq!(frames, [(20, 0), (30, 50), (20, 0)]);
    }
}
