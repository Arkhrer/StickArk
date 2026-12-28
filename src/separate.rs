//! Separates an object from what is around it by their colors.
//!
//! This is the GrabCut algorithm: it describes the colors of the object and of
//! the background, and then looks for a border that agrees with these colors
//! and passes where the image changes. Better borders give better descriptions
//! of the colors, so it repeats this a few times.

use image::RgbImage;
use rayon::prelude::*;

use crate::flow::Network;
use crate::grid::{Grid, Mask};
use crate::regions::Neighbors;

/// What is known about a pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hint {
    Object,
    Background,
    /// To be decided. It starts as part of the object.
    Open,
}

const ROUNDS: usize = 5;
const SAMPLES: usize = 20_000;
/// How much the border prefers to pass where the image changes.
const SMOOTHNESS: f64 = 50.0;
/// The costs become integers in the network.
const PRECISION: f64 = 1000.0;
/// Beyond this a color is just as impossible.
const WORST_COST: f64 = 1000.0;

type Color = [f64; 3];

/// Which pixels belong to the object, or `None` if the hints do not have an
/// example of each side.
pub fn separate(image: &RgbImage, hints: &Grid<Hint>) -> Option<Mask> {
    let (width, height) = hints.size();
    let colors = Grid::from_fn(width, height, |x, y| to_lab(image.get_pixel(x, y).0));
    let mut object = hints.map(|hint| hint != Hint::Background);
    if !object.any() || !object.inverted().any() {
        return None;
    }

    // each open pixel is a node; the others have their side decided
    let mut nodes = hints.map(|_| None);
    let mut open = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if hints.get(x, y) == Hint::Open {
                nodes.set(x, y, Some(open.len()));
                open.push((x, y));
            }
        }
    }
    let links = Links::new(&colors);

    let mut palettes: Option<[Palette; 2]> = None;
    for _ in 0..ROUNDS {
        let [inside, outside] = [true, false].map(|side| {
            let pairs = colors.values().zip(object.values());
            let samples: Vec<Color> = pairs
                .filter(|(_, object)| *object == side)
                .map(|(color, _)| color)
                .collect();
            // a part of them, spread over the image, describes it just as well
            let step = samples.len().div_ceil(SAMPLES).max(1);
            let samples: Vec<Color> = samples.into_iter().step_by(step).collect();
            let previous = palettes
                .as_ref()
                .map(|palettes| &palettes[usize::from(!side)]);
            Palette::describe(&samples, previous)
        });

        let costs: Vec<(i64, i64)> = open
            .par_iter()
            .map(|&(x, y)| {
                let color = colors.get(x, y);
                (
                    to_integer(outside.cost(color)),
                    to_integer(inside.cost(color)),
                )
            })
            .collect();
        let mut network = Network::new(open.len());
        for (node, &(x, y)) in open.iter().enumerate() {
            let (to_source, to_drain) = costs[node];
            network.attach(node, to_source, to_drain);
            for (nx, ny) in Neighbors::SidesAndCorners.around((x, y), (width, height)) {
                let cost = to_integer(links.cost(&colors, (x, y), (nx, ny)));
                match (nodes.get(nx, ny), hints.get(nx, ny)) {
                    // each pair appears twice, once from each side
                    (Some(other), _) if other > node => network.connect(node, other, cost),
                    (Some(_), _) => {}
                    (None, Hint::Object) => network.attach(node, cost, 0),
                    (None, _) => network.attach(node, 0, cost),
                }
            }
        }
        let mut changed = false;
        for (&(x, y), inside) in open.iter().zip(network.split()) {
            changed |= object.get(x, y) != inside;
            object.set(x, y, inside);
        }
        palettes = Some([inside, outside]);
        if !changed || !object.any() || !object.inverted().any() {
            break;
        }
    }
    Some(object)
}

fn to_integer(cost: f64) -> i64 {
    (cost.min(WORST_COST) * PRECISION).round() as i64
}

/// How strongly neighbors stay together.
struct Links {
    sensitivity: f64,
}

impl Links {
    fn new(colors: &Grid<Color>) -> Self {
        let (width, height) = colors.size();
        let mut sum = 0.0;
        let mut count = 0;
        for y in 0..height {
            for x in 0..width {
                for (nx, ny) in Neighbors::SidesAndCorners.around((x, y), (width, height)) {
                    sum += distance(colors.get(x, y), colors.get(nx, ny));
                    count += 1;
                }
            }
        }
        let average = sum / count.max(1) as f64;
        Self {
            sensitivity: if average > 0.0 { 0.5 / average } else { 0.0 },
        }
    }

    fn cost(&self, colors: &Grid<Color>, a: (u32, u32), b: (u32, u32)) -> f64 {
        let change = distance(colors.get(a.0, a.1), colors.get(b.0, b.1));
        let diagonal = a.0 != b.0 && a.1 != b.1;
        let weight = SMOOTHNESS * (-self.sensitivity * change).exp();
        if diagonal {
            weight / 2f64.sqrt()
        } else {
            weight
        }
    }
}

/// The square of the distance between two colors.
fn distance(a: Color, b: Color) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

/// The colors of one side: a few groups, each with its average color and how much
/// it varies.
struct Palette {
    groups: Vec<Group>,
}

const GROUPS: usize = 5;

struct Group {
    average: Color,
    /// The inverse of the covariance matrix.
    inverse: [[f64; 3]; 3],
    /// Everything in the probability that does not depend on the color.
    scale: f64,
}

impl Palette {
    /// Without a previous palette, it looks for the groups by itself.
    fn describe(samples: &[Color], previous: Option<&Palette>) -> Self {
        let groups = match previous {
            Some(palette) => palette.assign(samples),
            None => find_groups(samples),
        };
        let mut sums = vec![(0.0, [0.0; 3], [[0.0; 3]; 3]); GROUPS];
        for (color, group) in samples.iter().zip(groups) {
            let (count, sum, products) = &mut sums[group];
            *count += 1.0;
            for i in 0..3 {
                sum[i] += color[i];
                for j in 0..3 {
                    products[i][j] += color[i] * color[j];
                }
            }
        }
        let groups = sums
            .into_iter()
            .filter(|(count, ..)| *count > 0.0)
            .map(|(count, sum, products)| {
                let average = sum.map(|sum| sum / count);
                let mut variation = products.map(|row| row.map(|product| product / count));
                for i in 0..3 {
                    for j in 0..3 {
                        variation[i][j] -= average[i] * average[j];
                    }
                    variation[i][i] += 0.01; // or a single flat color would divide by zero
                }
                let (inverse, determinant) = invert(&variation);
                Group {
                    average,
                    inverse,
                    scale: count / samples.len() as f64 / determinant.sqrt(),
                }
            })
            .collect();
        Self { groups }
    }

    /// The most likely group of each color.
    fn assign(&self, samples: &[Color]) -> Vec<usize> {
        let closest = |color: &Color| {
            let likely = |group: &Group| group.probability(*color);
            let groups = self.groups.iter().map(likely).enumerate();
            let best = groups.max_by(|a, b| a.1.total_cmp(&b.1));
            best.map_or(0, |(group, _)| group)
        };
        samples.par_iter().map(closest).collect()
    }

    /// Low for the colors that are common here.
    fn cost(&self, color: Color) -> f64 {
        let sum: f64 = self
            .groups
            .iter()
            .map(|group| group.probability(color))
            .sum();
        -sum.ln()
    }
}

impl Group {
    fn probability(&self, color: Color) -> f64 {
        let difference: Color = std::array::from_fn(|i| color[i] - self.average[i]);
        let mut distance = 0.0;
        for (row, a) in self.inverse.iter().zip(difference) {
            for (value, b) in row.iter().zip(difference) {
                distance += value * a * b;
            }
        }
        self.scale * (-0.5 * distance).exp()
    }
}

/// Splits the colors in groups around their most different ones (k-means).
fn find_groups(samples: &[Color]) -> Vec<usize> {
    let mean = |samples: &mut dyn Iterator<Item = &Color>| {
        let mut sum = [0.0; 3];
        let mut count = 0.0;
        for color in samples {
            (0..3).for_each(|i| sum[i] += color[i]);
            count += 1.0;
        }
        (count > 0.0).then(|| sum.map(|sum| sum / count))
    };
    let nearest = |centers: &[Color], color: &Color| {
        let distances = centers.iter().map(|center| distance(*center, *color));
        let best = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        best.unwrap_or((0, 0.0))
    };
    let Some(first) = mean(&mut samples.iter()) else {
        return Vec::new();
    };
    let mut centers = vec![first];
    while centers.len() < GROUPS {
        let far = |color: &&Color| nearest(&centers, color).1;
        let farthest = samples.par_iter().max_by(|a, b| far(a).total_cmp(&far(b)));
        centers.extend(farthest);
    }
    let assign = |centers: &[Color]| -> Vec<usize> {
        let group = |color: &Color| nearest(centers, color).0;
        samples.par_iter().map(group).collect()
    };
    for _ in 0..10 {
        let groups = assign(&centers);
        for (group, center) in centers.iter_mut().enumerate() {
            let members = samples.iter().zip(&groups);
            let mut members = members
                .filter(|(_, of)| **of == group)
                .map(|(color, _)| color);
            *center = mean(&mut members).unwrap_or(*center);
        }
    }
    assign(&centers)
}

/// The inverse and the determinant of a matrix.
fn invert(m: &[[f64; 3]; 3]) -> ([[f64; 3]; 3], f64) {
    // the determinant of what is left without a row and a column
    let minor = |row: usize, column: usize| {
        let (r1, r2) = ((row + 1) % 3, (row + 2) % 3);
        let (c1, c2) = ((column + 1) % 3, (column + 2) % 3);
        m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]
    };
    let determinant: f64 = (0..3).map(|column| m[0][column] * minor(0, column)).sum();
    let inverse =
        std::array::from_fn(|row| std::array::from_fn(|column| minor(column, row) / determinant));
    (inverse, determinant)
}

/// Lab, where the distance between two colors is close to what people see.
fn to_lab(rgb: [u8; 3]) -> Color {
    let [r, g, b] = rgb.map(|channel| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    let curve = |value: f64| {
        if value > 0.008856 {
            value.cbrt()
        } else {
            7.787 * value + 16.0 / 116.0
        }
    };
    let x = curve((0.412453 * r + 0.357580 * g + 0.180423 * b) / 0.950456);
    let y = curve(0.212671 * r + 0.715160 * g + 0.072169 * b);
    let z = curve((0.019334 * r + 0.119193 * g + 0.950227 * b) / 1.088754);
    // the lightness goes up to 255, to weigh more than the colors
    [(116.0 * y - 16.0) * 2.55, 500.0 * (x - y), 200.0 * (y - z)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn finds_the_border_inside_a_careless_stroke() {
        // a red square on blue, both with some noise
        let is_red = |x: u32, y: u32| (20..60).contains(&x) && (20..60).contains(&y);
        let image = RgbImage::from_fn(80, 80, |x, y| {
            let noise = ((x * 7 + y * 13) % 11) as u8;
            if is_red(x, y) {
                Rgb([200 + noise, 40, 40 + noise])
            } else {
                Rgb([40, 40 + noise, 180 + noise])
            }
        });
        // half of the square is known, and the stroke covers the rest and more
        let hints = Grid::from_fn(80, 80, |x, y| match (is_red(x, y), x) {
            (true, ..40) => Hint::Object,
            (_, 40..75) if (10..70).contains(&y) => Hint::Open,
            _ => Hint::Background,
        });
        let object = separate(&image, &hints).unwrap();
        assert_eq!(object, Mask::from_fn(80, 80, is_red));
    }

    #[test]
    fn needs_both_sides() {
        let hints = Grid::from_fn(4, 4, |_, _| Hint::Open);
        assert!(separate(&RgbImage::new(4, 4), &hints).is_none());
    }

    #[test]
    fn inverse_undoes_the_matrix() {
        let matrix = [[4.0, 1.0, 0.5], [1.0, 3.0, 0.2], [0.5, 0.2, 2.0]];
        let (inverse, _) = invert(&matrix);
        for (i, row) in matrix.iter().enumerate() {
            let column = |j| -> f64 { (0..3).map(|k| row[k] * inverse[k][j]).sum() };
            let expected = |j| if i == j { 1.0 } else { 0.0 };
            assert!((0..3).all(|j| (column(j) - expected(j)).abs() < 1e-9));
        }
    }
}
