//! Chooses which frames of an animation appear in the sticker, and for how long.
//!
//! All times are in milliseconds.

use image::RgbImage;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// A frame, by its position in the film, and how long to show it.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Shot {
    pub frame: usize,
    pub duration: u32,
}

/// The part of a film between two moments.
pub fn cut(durations: &[u32], start: u32, end: u32) -> Vec<Shot> {
    let mut shots = Vec::new();
    let mut time = 0;
    for (frame, &duration) in durations.iter().enumerate() {
        let from = time.max(start);
        time += duration;
        let to = time.min(end);
        if to > from {
            shots.push(Shot {
                frame,
                duration: to - from,
            });
        }
    }
    shots
}

/// The same shots with at most `rate` frames per second.
pub fn resample(shots: &[Shot], rate: f64) -> Vec<Shot> {
    let total: u32 = shots.iter().map(|shot| shot.duration).sum();
    let steps = ((total as f64 * rate / 1000.0).round() as u64).max(1);
    let mark = |step: u64| (step as f64 * total as f64 / steps as f64).round() as u32;

    let mut result: Vec<Shot> = Vec::new();
    for step in 0..steps {
        let (from, to) = (mark(step), mark(step + 1));
        let Some(frame) = frame_at(shots, (from + to) as f64 / 2.0) else {
            continue;
        };
        match result.last_mut() {
            Some(last) if last.frame == frame => last.duration += to - from,
            _ => result.push(Shot {
                frame,
                duration: to - from,
            }),
        }
    }
    result
}

/// The frame on the screen at a given moment.
fn frame_at(shots: &[Shot], moment: f64) -> Option<usize> {
    let mut end = 0;
    shots
        .iter()
        .find(|shot| {
            end += shot.duration;
            moment < end as f64
        })
        .map(|shot| shot.frame)
}

/// WhatsApp refuses animations longer than this.
pub const LONGEST_PART: u32 = 10_000;

/// Which end of a part the person is moving.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Start,
    End,
}

/// A sticker must have at least two frames and this time.
const SHORTEST_PART: u32 = 100;

/// Moves a part to the nearest moments where the frame changes, within what
/// WhatsApp accepts. When it cannot be so, the side that is not being moved gives
/// way.
pub fn snap(durations: &[u32], part: (u32, u32), moving: Side, longest: u32) -> (u32, u32) {
    let marks = marks(durations);
    let last = marks.len() - 1;
    if last < 2 {
        return (0, marks[last]);
    }
    let nearest = |time: u32| {
        let distance = |&mark: &usize| marks[mark].abs_diff(time);
        (0..=last).min_by_key(distance).unwrap_or(0)
    };
    let (mut start, mut end) = (nearest(part.0), nearest(part.1));
    match moving {
        Side::Start => {
            start = start.min(last - 2);
            end = end.max(start + 2);
        }
        Side::End => {
            end = end.max(2);
            start = start.min(end - 2);
        }
    }
    while marks[end] - marks[start] < SHORTEST_PART && (start > 0 || end < last) {
        if end < last && (moving == Side::Start || start == 0) {
            end += 1;
        } else {
            start -= 1;
        }
    }
    while marks[end] - marks[start] > longest && end - start > 2 {
        match moving {
            Side::Start => end -= 1,
            Side::End => start += 1,
        }
    }
    (marks[start], marks[end])
}

/// The moment when each frame starts, and the end of the last one.
pub fn marks(durations: &[u32]) -> Vec<u32> {
    let mut time = 0;
    let ends = durations.iter().map(|duration| {
        time += duration;
        time
    });
    std::iter::once(0).chain(ends).collect()
}

/// The frame on the screen at a given moment.
pub fn frame_index(durations: &[u32], moment: u32) -> usize {
    let started = marks(durations).partition_point(|&mark| mark <= moment);
    started
        .saturating_sub(1)
        .min(durations.len().saturating_sub(1))
}

/// A shorter loop looks like a glitch.
const SHORTEST_LOOP: u32 = 1000;

/// Finds the shortest part that repeats without a visible jump, and returns
/// when it starts and ends.
///
/// `samples` has a small version of each frame. Without a good loop, the start
/// of the animation is used, up to `longest`.
pub fn find_loop(samples: &[&RgbImage], durations: &[u32], longest: u32) -> (u32, u32) {
    let mut starts = Vec::with_capacity(durations.len());
    let mut total = 0;
    for duration in durations {
        starts.push(total);
        total += duration;
    }

    // a loop from `first` to `last` goes back to `first` instead of showing
    // `last`, so the more alike those two are, the smaller the jump
    let candidates: Vec<Loop> = (0..samples.len())
        .into_par_iter()
        .flat_map_iter(|first| {
            let starts = &starts;
            // an animation needs two frames
            (first + 2..samples.len()).filter_map(move |last| {
                let length = starts[last] - starts[first];
                (SHORTEST_LOOP..=longest).contains(&length).then(|| Loop {
                    start: starts[first],
                    length,
                    jump: difference(samples[first], samples[last]),
                })
            })
        })
        .collect();

    let smallest = candidates.iter().map(|candidate| candidate.jump);
    let Some(smallest) = smallest.min_by(f32::total_cmp) else {
        return (0, total.min(longest));
    };
    // a jump like the usual change between two frames goes unnoticed
    let acceptable = usual_change(samples).max(smallest * 1.2);
    candidates
        .iter()
        .filter(|candidate| candidate.jump <= acceptable)
        .min_by(|a, b| {
            let by_jump = || a.jump.total_cmp(&b.jump);
            a.length.cmp(&b.length).then_with(by_jump)
        })
        .map_or((0, total.min(longest)), |best| {
            (best.start, best.start + best.length)
        })
}

struct Loop {
    start: u32,
    length: u32,
    jump: f32,
}

/// The median of the differences between each frame and the next.
fn usual_change(samples: &[&RgbImage]) -> f32 {
    let mut changes: Vec<f32> = samples
        .windows(2)
        .map(|pair| difference(pair[0], pair[1]))
        .collect();
    changes.sort_by(f32::total_cmp);
    changes.get(changes.len() / 2).copied().unwrap_or(0.0)
}

/// How different two images are: the root mean square of the differences.
fn difference(a: &RgbImage, b: &RgbImage) -> f32 {
    let squares = a.iter().zip(b.iter()).map(|(a, b)| {
        let difference = a.abs_diff(*b) as u32;
        difference * difference
    });
    (squares.sum::<u32>() as f32 / a.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shots(list: &[(usize, u32)]) -> Vec<Shot> {
        let shot = |&(frame, duration)| Shot { frame, duration };
        list.iter().map(shot).collect()
    }

    #[test]
    fn cut_shortens_the_frames_at_the_ends() {
        let film = [100, 100, 100, 100];
        assert_eq!(cut(&film, 150, 320), shots(&[(1, 50), (2, 100), (3, 20)]));
        assert_eq!(cut(&film, 0, 9999).len(), 4);
    }

    #[test]
    fn resample_keeps_the_total_time() {
        let film = cut(&[30; 40], 0, 1200); // 33 frames per second
        let slower = resample(&film, 10.0);

        assert_eq!(slower.len(), 12);
        assert_eq!(slower.iter().map(|shot| shot.duration).sum::<u32>(), 1200);
    }

    #[test]
    fn resample_does_not_invent_frames() {
        let film = shots(&[(0, 500), (1, 500)]);
        assert_eq!(resample(&film, 20.0), film);
    }

    fn grays(values: impl Iterator<Item = u8>) -> Vec<RgbImage> {
        values
            .map(|value| RgbImage::from_pixel(8, 8, image::Rgb([value; 3])))
            .collect()
    }

    #[test]
    fn finds_what_repeats() {
        // five frames that never come back, then a cycle of ten
        let intro = [250, 240, 230, 220, 210].into_iter();
        let cycle = [0, 30, 60, 90, 120, 150, 135, 105, 75, 45];
        let samples = grays(intro.chain(cycle.into_iter().cycle().take(30)));
        let samples: Vec<&RgbImage> = samples.iter().collect();

        let (start, end) = find_loop(&samples, &[100; 35], 10_000);
        assert!(start >= 500, "started at {start}");
        assert_eq!(end - start, 1000);
    }

    #[test]
    fn a_loop_is_never_a_single_frame() {
        let samples = grays([0, 100, 101, 200, 50, 90].into_iter());
        let samples: Vec<&RgbImage> = samples.iter().collect();
        let (start, end) = find_loop(&samples, &[2000; 6], 10_000);
        assert!(end - start >= 4000, "from {start} to {end}");
    }

    #[test]
    fn without_room_for_a_loop_uses_the_start() {
        let samples = grays([0, 100].into_iter());
        let samples: Vec<&RgbImage> = samples.iter().collect();
        assert_eq!(find_loop(&samples, &[300, 300], 10_000), (0, 600));
    }

    #[test]
    fn snap_goes_to_the_changes_of_frame() {
        let film = [100; 10];
        assert_eq!(snap(&film, (140, 460), Side::End, 10_000), (100, 500));
        // the side being moved pushes the other
        assert_eq!(snap(&film, (800, 500), Side::Start, 10_000), (800, 1000));
        assert_eq!(snap(&film, (500, 100), Side::End, 10_000), (0, 200));
        assert_eq!(snap(&film, (0, 900), Side::End, 400), (500, 900));
        assert_eq!(snap(&film, (100, 1000), Side::Start, 400), (100, 500));
        // very fast frames need more than two
        assert_eq!(snap(&[20; 50], (0, 40), Side::End, 10_000), (0, 100));
    }

    #[test]
    fn finds_the_frame_of_each_moment() {
        let film = [100, 50, 200];
        let frames = [0, 99, 100, 149, 150, 349, 350, 9999].map(|t| frame_index(&film, t));
        assert_eq!(frames, [0, 0, 1, 1, 2, 2, 2, 2]);
    }
}
