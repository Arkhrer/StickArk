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
            (first + 1..samples.len()).filter_map(move |last| {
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
    fn without_room_for_a_loop_uses_the_start() {
        let samples = grays([0, 100].into_iter());
        let samples: Vec<&RgbImage> = samples.iter().collect();
        assert_eq!(find_loop(&samples, &[300, 300], 10_000), (0, 600));
    }
}
