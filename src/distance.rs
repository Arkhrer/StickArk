//! Measures how far each pixel is from a shape.

use crate::grid::{Grid, Mask};

/// Distance from each pixel to the nearest one inside the shape.
///
/// Exact up to `limit`; farther pixels only get some value above it.
pub fn distance_to(shape: &Mask, limit: u32) -> Grid<f32> {
    let (width, height) = shape.size();
    let vertical = vertical_distance(shape);

    // the nearest pixel is `dx` columns away and `dy` rows away: Pythagoras
    Grid::from_fn(width, height, |x, y| {
        let first = x.saturating_sub(limit);
        let last = (x + limit).min(width - 1);
        let nearest = (first..=last)
            .map(|column| {
                let dx = column.abs_diff(x) as f32;
                let dy = vertical.get(column, y);
                dx * dx + dy * dy
            })
            .fold(f32::INFINITY, f32::min);
        nearest.sqrt()
    })
}

/// Everything within `radius` pixels of the shape.
pub fn near(shape: &Mask, radius: f32) -> Mask {
    distance_to(shape, radius.ceil() as u32).map(|distance| distance <= radius)
}

/// The shape without the parts thinner than twice the `radius`: it shrinks, and
/// what is left grows back.
pub fn without_thin(shape: &Mask, radius: f32) -> Mask {
    let shrunk = near(&shape.inverted(), radius).inverted();
    near(&shrunk, radius)
}

/// Distance to the shape looking only up and down, within each column.
///
/// All columns advance together, one row at a time. Going down one column and
/// then the next would jump around in memory, which is much slower.
fn vertical_distance(shape: &Mask) -> Grid<f32> {
    let (width, height) = shape.size();
    let mut result = shape.map(|_| f32::INFINITY);

    let mut steps = vec![f32::INFINITY; width as usize];
    for y in 0..height {
        for (x, steps) in (0..width).zip(&mut steps) {
            *steps = if shape.get(x, y) { 0.0 } else { *steps + 1.0 };
            result.set(x, y, *steps);
        }
    }
    // the way back finds what is closer from below
    for y in (0..height).rev() {
        for (x, steps) in (0..width).zip(&mut steps) {
            *steps = result.get(x, y).min(*steps + 1.0);
            result.set(x, y, *steps);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_in_every_direction() {
        let shape = Mask::from_fn(9, 9, |x, y| (x, y) == (4, 4));
        let distance = distance_to(&shape, 8);

        assert_eq!(distance.get(4, 4), 0.0);
        assert_eq!(distance.get(4, 0), 4.0);
        assert_eq!(distance.get(1, 4), 3.0);
        assert_eq!(distance.get(7, 8), 5.0); // 3 across, 4 down
    }

    #[test]
    fn beyond_the_limit_is_never_underestimated() {
        let shape = Mask::from_fn(20, 1, |x, _| x == 0);
        let distance = distance_to(&shape, 5);

        assert_eq!(distance.get(5, 0), 5.0);
        assert!(distance.get(6, 0) > 5.0);
    }

    #[test]
    fn thin_parts_go_away() {
        // a square with a line coming out of it
        let shape = Mask::from_fn(20, 9, |x, y| x < 9 || y == 4);
        let opened = without_thin(&shape, 1.0);

        assert!(opened.get(4, 4));
        assert!(!opened.get(15, 4));
    }
}
