//! Writes animated PNG files with few colors.
//!
//! PNG never loses anything, so the way to make it smaller is to give it less:
//! all the frames share a palette of at most 256 colors, each with its
//! transparency, and every pixel is only a position in that palette.

use std::collections::HashMap;

use anyhow::Result;
use image::RgbaImage;
use png::{BitDepth, BlendOp, ColorType, Compression, DisposeOp, Encoder, Filter};
use rayon::prelude::*;

use crate::prepare::join_bounds;

type Color = [u8; 4];

/// Always in the palette: nothing, and the usual colors of the outline and of
/// the line. A slightly gray outline would be noticed at once.
const FIXED: [Color; 3] = [[0, 0, 0, 0], [255, 255, 255, 255], [0, 0, 0, 255]];
/// How many times to improve the palette. After a few, almost nothing changes.
const ROUNDS: usize = 4;

/// Encodes an animation that repeats forever. `durations` has the time of each
/// frame, in milliseconds. All the frames must have the same size.
pub fn encode_animation(
    frames: &[&RgbaImage],
    durations: &[u32],
    palette: &[Color],
) -> Result<Vec<u8>> {
    let indexed: Vec<Vec<u8>> = frames
        .par_iter()
        .map(|frame| to_palette(frame, palette))
        .collect();
    let (width, height) = frames.first().map_or((0, 0), |frame| frame.dimensions());

    let mut file = Vec::new();
    let mut encoder = Encoder::new(&mut file, width, height);
    encoder.set_color(ColorType::Indexed);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_palette(
        palette
            .iter()
            .flat_map(|c| [c[0], c[1], c[2]])
            .collect::<Vec<u8>>(),
    );
    encoder.set_trns(palette.iter().map(|c| c[3]).collect::<Vec<u8>>());
    encoder.set_compression(Compression::High);
    encoder.set_filter(Filter::NoFilter); // neighbors in a palette are not alike
    let forever = 0;
    encoder.set_animated(u32::try_from(frames.len())?, forever)?;
    encoder.set_blend_op(BlendOp::Source)?;
    encoder.set_dispose_op(DisposeOp::None)?;
    let mut writer = encoder.write_header()?;
    for (index, (pixels, &duration)) in indexed.iter().zip(durations).enumerate() {
        writer.set_frame_delay(u16::try_from(duration)?, 1000)?;
        let area = match index.checked_sub(1) {
            Some(previous) => changed_area(&indexed[previous], pixels, width),
            None => Area {
                left: 0,
                top: 0,
                width,
                height,
            },
        };
        writer.reset_frame_position()?; // or the new size could not fit there
        writer.set_frame_dimension(area.width, area.height)?;
        writer.set_frame_position(area.left, area.top)?;
        writer.write_image_data(&cut(pixels, width, &area))?;
    }
    writer.finish()?;
    Ok(file)
}

/// Chooses the colors that represent all the frames best, at most `colors` of
/// them.
///
/// A mouth is small, but everyone sees when it loses its red. So that a color
/// does not need a large area to be chosen, each one counts as the square root
/// of its pixels.
pub fn choose_palette(frames: &[&RgbaImage], colors: usize) -> Vec<Color> {
    let mut counts: HashMap<Color, u32> = HashMap::new();
    let pixels = frames.iter().flat_map(|frame| frame.pixels());
    for pixel in pixels.filter(|pixel| !FIXED.contains(&pixel.0)) {
        *counts.entry(pixel.0.map(simplify)).or_default() += 1;
    }
    let mut counts: Vec<(Color, u32)> = counts.into_iter().collect();
    counts.sort_unstable(); // a map has no order, and the result must not change
    let samples: Vec<Sample> = counts
        .into_iter()
        .map(|(color, count)| Sample {
            place: place(color),
            weight: (count as f32).sqrt(),
        })
        .collect();

    let mut centers = split(samples.clone(), colors - FIXED.len());
    for _ in 0..ROUNDS {
        centers = improve(&centers, &samples);
    }
    let chosen = centers.into_iter().map(color_at);
    FIXED.into_iter().chain(chosen).collect()
}

/// Where a color is among the others: the more alike two colors look, the closer
/// they are. Red, green and blue matter less the more transparent the color.
type Place = [f32; 4];

/// How much a difference in transparency counts, compared to one in red.
const ALPHA_WEIGHT: f32 = 1.7;

fn place([r, g, b, alpha]: Color) -> Place {
    let visible = f32::from(alpha) / 255.0;
    let [r, g, b] = [r, g, b].map(|channel| f32::from(channel) * visible);
    [r, g, b, f32::from(alpha) * ALPHA_WEIGHT]
}

/// The opposite of `place`.
fn color_at([r, g, b, alpha]: Place) -> Color {
    let alpha = alpha / ALPHA_WEIGHT;
    let visible = (alpha / 255.0).max(0.001);
    let [r, g, b] = [r, g, b].map(|channel| channel / visible);
    [r, g, b, alpha].map(|channel| channel.round() as u8)
}

fn distance(a: &Place, b: &Place) -> f32 {
    (0..4).map(|axis| (a[axis] - b[axis]).powi(2)).sum()
}

#[derive(Clone)]
struct Sample {
    place: Place,
    weight: f32,
}

/// Colors that will become a single one.
struct Group {
    samples: Vec<Sample>,
    center: Place,
    /// The channel in which they differ the most, and how much.
    widest: usize,
    spread: f32,
}

impl Group {
    fn new(samples: Vec<Sample>) -> Self {
        let center = center(&samples);
        let spread = |axis: usize| -> f32 {
            let samples = samples.iter();
            samples
                .map(|s| s.weight * (s.place[axis] - center[axis]).powi(2))
                .sum()
        };
        let spreads = [0, 1, 2, 3].map(|axis| (axis, spread(axis)));
        let widest = spreads.into_iter().max_by(|a, b| a.1.total_cmp(&b.1));
        let (widest, spread) = widest.unwrap_or_default();
        Self {
            samples,
            center,
            widest,
            spread,
        }
    }
}

/// Splits the colors in groups, always the one that is spread the most, and
/// returns the center of each.
fn split(samples: Vec<Sample>, groups: usize) -> Vec<Place> {
    let mut result = vec![Group::new(samples)];
    while result.len() < groups {
        let spreads = result.iter().map(|group| group.spread).enumerate();
        let Some((worst, spread)) = spreads.max_by(|a, b| a.1.total_cmp(&b.1)) else {
            break;
        };
        if spread <= 0.01 {
            break; // each color already has its own group
        }
        let group = result.swap_remove(worst);
        let (axis, middle) = (group.widest, group.center[group.widest]);
        let samples = group.samples.into_iter();
        let (low, high) = samples.partition(|sample| sample.place[axis] < middle);
        result.extend([low, high].map(Group::new));
    }
    result.into_iter().map(|group| group.center).collect()
}

/// Moves each center to the middle of the colors that are closest to it.
fn improve(centers: &[Place], samples: &[Sample]) -> Vec<Place> {
    let closest: Vec<usize> = samples
        .par_iter()
        .map(|sample| closest(&sample.place, centers))
        .collect();
    let mut groups = vec![Vec::new(); centers.len()];
    for (sample, index) in samples.iter().zip(closest) {
        groups[index].push(sample.clone());
    }
    let groups = groups.iter().zip(centers);
    groups
        .map(|(group, old)| {
            if group.is_empty() {
                *old
            } else {
                center(group)
            }
        })
        .collect()
}

fn center(samples: &[Sample]) -> Place {
    let total: f32 = samples.iter().map(|sample| sample.weight).sum();
    [0, 1, 2, 3].map(|axis| {
        let sum: f32 = samples.iter().map(|s| s.weight * s.place[axis]).sum();
        sum / total.max(1.0)
    })
}

fn closest(place: &Place, places: &[Place]) -> usize {
    let distances = places.iter().map(|other| distance(place, other));
    let best = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
    best.map_or(0, |(index, _)| index)
}

/// Joins values that look the same, in the middle of each group of 4.
fn simplify(channel: u8) -> u8 {
    if channel == 255 {
        255
    } else {
        channel / 4 * 4 + 2
    }
}

/// The position in the palette of the color closest to each pixel.
fn to_palette(image: &RgbaImage, palette: &[Color]) -> Vec<u8> {
    let places: Vec<Place> = palette.iter().copied().map(place).collect();
    let mut known = HashMap::new(); // the same colors come many times
    image
        .pixels()
        .map(|pixel| {
            *known
                .entry(pixel.0)
                .or_insert_with(|| closest(&place(pixel.0), &places) as u8)
        })
        .collect()
}

/// A part of a frame, in pixels.
struct Area {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

/// The smallest area with everything that is different from the previous frame.
fn changed_area(before: &[u8], now: &[u8], width: u32) -> Area {
    let pairs = before.iter().zip(now);
    let changed = (0u32..).zip(pairs).filter(|(_, (a, b))| a != b);
    let (left, top, right, bottom) = changed
        .map(|(index, _)| (index % width, index / width))
        .map(|(x, y)| (x, y, x, y))
        .reduce(join_bounds)
        .unwrap_or((0, 0, 0, 0)); // a frame needs at least one pixel
    Area {
        left,
        top,
        width: right - left + 1,
        height: bottom - top + 1,
    }
}

fn cut(pixels: &[u8], width: u32, area: &Area) -> Vec<u8> {
    let columns = area.left as usize..(area.left + area.width) as usize;
    pixels
        .chunks_exact(width as usize)
        .skip(area.top as usize)
        .take(area.height as usize)
        .flat_map(|row| &row[columns.clone()])
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::png::PngDecoder;
    use image::{AnimationDecoder, Rgba};
    use std::io::Cursor;

    fn decode(file: &[u8]) -> Vec<(RgbaImage, u32)> {
        let decoder = PngDecoder::new(Cursor::new(file)).unwrap();
        let frames = decoder.apng().unwrap().into_frames();
        frames
            .map(|frame| {
                let frame = frame.unwrap();
                let duration = frame.delay().numer_denom_ms();
                (frame.into_buffer(), duration.0 / duration.1)
            })
            .collect()
    }

    /// A red square on nothing, with a shadow, at a given place.
    fn square(left: u32) -> RgbaImage {
        RgbaImage::from_fn(40, 30, |x, y| match (x.wrapping_sub(left), y) {
            (0..10, 5..15) => Rgba([200, 20, 30, 255]),
            (0..10, 15..18) => Rgba([0, 0, 0, 90]),
            _ => Rgba([0, 0, 0, 0]),
        })
    }

    #[test]
    fn frames_come_back_as_they_were() {
        let frames = [square(3), square(20), square(20), square(8)];
        let frames = frames.each_ref();
        let palette = choose_palette(&frames, 16);
        let file = encode_animation(&frames, &[50, 70, 80, 1000], &palette).unwrap();

        let decoded = decode(&file);
        let durations: Vec<u32> = decoded.iter().map(|(_, duration)| *duration).collect();
        assert_eq!(durations, [50, 70, 80, 1000]);
        for ((decoded, _), original) in decoded.iter().zip(frames) {
            for (a, b) in decoded.pixels().zip(original.pixels()) {
                assert!(
                    distance(&place(a.0), &place(b.0)) < 60.0,
                    "{a:?} instead of {b:?}"
                );
            }
        }
    }

    #[test]
    fn outline_and_transparency_are_exact() {
        // many colors for a small palette
        let image = RgbaImage::from_fn(64, 64, |x, y| match (x / 16, y) {
            (0, _) => Rgba([0, 0, 0, 0]),
            (1, _) => Rgba([255, 255, 255, 255]),
            (2, _) => Rgba([0, 0, 0, 255]),
            _ => Rgba([(x * 5) as u8, (y * 4) as u8, 90, 255]),
        });
        let palette = choose_palette(&[&image], 16);
        assert_eq!(palette.len(), 16);
        let file = encode_animation(&[&image], &[100], &palette).unwrap();
        let decoded = &decode(&file)[0].0;
        for (x, y, pixel) in image.enumerate_pixels().filter(|(x, ..)| *x < 48) {
            assert_eq!(decoded.get_pixel(x, y), pixel);
        }
    }

    #[test]
    fn small_details_keep_their_color() {
        // a gray gradient, and a red mouth of 12 pixels
        let image = RgbaImage::from_fn(100, 100, |x, y| match (x, y) {
            (50..56, 50..52) => Rgba([220, 40, 50, 255]),
            _ => Rgba([(x + y) as u8, (x + y) as u8, (x + y + 9) as u8, 255]),
        });
        let palette = choose_palette(&[&image], 32);
        let mouth = palette[to_palette(&image, &palette)[50 * 100 + 50] as usize];
        assert!(
            mouth[0] > 170 && mouth[1] < 90,
            "the mouth became {mouth:?}"
        );
    }

    #[test]
    fn only_what_changed_is_kept() {
        let before = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let now = [0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 7, 0];
        let area = changed_area(&before, &now, 4);
        assert_eq!((area.left, area.top), (1, 1));
        assert_eq!((area.width, area.height), (2, 2));
        assert_eq!(cut(&now, 4, &area), [5, 0, 0, 7]);
    }
}
