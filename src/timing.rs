//! Chooses which frames of an animation appear in the sticker, and for how long.
//!
//! All times are in milliseconds.

/// A frame, by its position in the film, and how long to show it.
#[derive(Clone, Copy, Debug, PartialEq)]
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
}
