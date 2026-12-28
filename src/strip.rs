//! What the window needs to choose a part of an animation: a small version of
//! every frame, and when each one appears.

use std::path::Path;

use anyhow::{Context, Result};
use image::{RgbImage, RgbaImage, imageops};
use rayon::prelude::*;

use crate::film::Film;
use crate::language::tr;
use crate::maker::Timing;
use crate::timing::{LONGEST_PART, Side, find_loop, frame_index, marks, snap};

const FRAME_SIZE: u32 = 256;

pub struct Strip {
    pub frames: Vec<RgbaImage>,
    pub durations: Vec<u32>,
    best_loop: (u32, u32),
}

impl Strip {
    pub fn open(file: &Path) -> Result<Self> {
        let film = Film::open(file)?.context(tr("the image is not animated"))?;
        let durations = film.durations();
        let samples: Vec<&RgbImage> = film.frames.iter().map(|frame| &frame.sample).collect();
        let best_loop = find_loop(&samples, &durations, LONGEST_PART);
        let frames = film.frames.par_iter();
        let frames = frames.map(|frame| shrink(&frame.image)).collect();
        Ok(Self::new(frames, durations, best_loop))
    }

    pub fn new(frames: Vec<RgbaImage>, durations: Vec<u32>, best_loop: (u32, u32)) -> Self {
        Self {
            frames,
            durations,
            best_loop,
        }
    }

    pub fn length(&self) -> u32 {
        self.durations.iter().sum()
    }

    /// The part that a sticker with this timing uses.
    pub fn part(&self, timing: &Timing) -> (u32, u32) {
        let end = timing.end.unwrap_or(u32::MAX).min(self.length());
        let start = timing.start.min(end);
        if timing.find_loop || end - start > LONGEST_PART {
            self.best_loop
        } else {
            (start, end)
        }
    }

    pub fn snap(&self, part: (u32, u32), moving: Side) -> (u32, u32) {
        snap(&self.durations, part, moving, LONGEST_PART)
    }

    /// The same part starting somewhere else, but still inside the film.
    pub fn slide(&self, (start, end): (u32, u32), distance: i32) -> (u32, u32) {
        let room = (self.length() - end) as i32;
        let distance = distance.clamp(-(start as i32), room);
        let moved = |time: u32| time.saturating_add_signed(distance);
        self.snap((moved(start), moved(end)), Side::Start)
    }

    /// Where the handles can stop.
    pub fn marks(&self) -> Vec<u32> {
        marks(&self.durations)
    }

    /// Moves one side by whole frames, forwards or backwards.
    pub fn step(&self, (start, end): (u32, u32), moving: Side, frames: i32) -> (u32, u32) {
        match moving {
            Side::Start => self.snap((self.after(start, frames), end), moving),
            Side::End => self.snap((start, self.after(end, frames)), moving),
        }
    }

    /// Moves the whole part so that it starts some frames later, or earlier.
    pub fn step_part(&self, part: (u32, u32), frames: i32) -> (u32, u32) {
        let distance = self.after(part.0, frames) as i32 - part.0 as i32;
        self.slide(part, distance)
    }

    /// The mark that is some frames away from another one.
    fn after(&self, time: u32, frames: i32) -> u32 {
        let marks = self.marks();
        let mark = marks.partition_point(|&mark| mark < time);
        let mark = mark.saturating_add_signed(frames as isize);
        marks[mark.min(marks.len() - 1)]
    }

    pub fn frame_at(&self, moment: u32) -> usize {
        frame_index(&self.durations, moment)
    }

    /// Frames spread evenly over the time, by their positions.
    pub fn spread(&self, count: u32) -> Vec<usize> {
        let moment = |index: u32| (index * 2 + 1) * self.length() / (count * 2);
        (0..count)
            .map(|index| self.frame_at(moment(index)))
            .collect()
    }
}

fn shrink(image: &RgbaImage) -> RgbaImage {
    let longest = image.width().max(image.height());
    if longest <= FRAME_SIZE {
        return image.clone();
    }
    let resize = |side: u32| (side * FRAME_SIZE / longest).max(1);
    imageops::thumbnail(image, resize(image.width()), resize(image.height()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip() -> Strip {
        Strip::new(Vec::new(), vec![100; 20], (300, 1300))
    }

    #[test]
    fn part_follows_the_timing() {
        let timing = |start, end, find_loop| Timing {
            start,
            end,
            find_loop,
            ..Timing::default()
        };
        assert_eq!(strip().part(&timing(0, None, false)), (0, 2000));
        assert_eq!(strip().part(&timing(500, Some(900), false)), (500, 900));
        assert_eq!(strip().part(&timing(0, None, true)), (300, 1300));
    }

    #[test]
    fn sliding_stops_at_the_ends() {
        assert_eq!(strip().slide((500, 900), 210), (700, 1100));
        assert_eq!(strip().slide((500, 900), -9999), (0, 400));
        assert_eq!(strip().slide((500, 900), 9999), (1600, 2000));
    }

    #[test]
    fn steps_move_one_frame() {
        assert_eq!(strip().step((500, 900), Side::Start, 1), (600, 900));
        assert_eq!(strip().step((500, 900), Side::End, -1), (500, 800));
        assert_eq!(strip().step((0, 900), Side::Start, -1), (0, 900));
        assert_eq!(strip().step_part((500, 900), 1), (600, 1000));
        assert_eq!(strip().step_part((1600, 2000), 1), (1600, 2000));
        assert_eq!(strip().spread(4), [2, 7, 12, 17]);
    }
}
