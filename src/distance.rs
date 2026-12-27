//! Measures how far each pixel is from a shape.

use image::{ImageBuffer, Luma};

/// One decimal number per pixel: a mask, a distance, an opacity.
pub type Plane = ImageBuffer<Luma<f32>, Vec<f32>>;

/// Distance from each pixel to the nearest one inside the shape (0.5 or more).
///
/// Exact up to `limit`; farther pixels only get some value above it.
pub fn distance_to(shape: &Plane, limit: u32) -> Plane {
    let (width, height) = shape.dimensions();
    let vertical = vertical_distance(shape);

    // the nearest pixel is `dx` columns away and `dy` rows away: Pythagoras
    Plane::from_fn(width, height, |x, y| {
        let first = x.saturating_sub(limit);
        let last = (x + limit).min(width - 1);
        let nearest = (first..=last)
            .map(|column| {
                let dx = column.abs_diff(x) as f32;
                let dy = vertical.get_pixel(column, y)[0];
                dx * dx + dy * dy
            })
            .fold(f32::INFINITY, f32::min);
        Luma([nearest.sqrt()])
    })
}

/// Distance to the shape looking only up and down, within each column.
fn vertical_distance(shape: &Plane) -> Plane {
    let (width, height) = shape.dimensions();
    let mut result = Plane::from_pixel(width, height, Luma([f32::INFINITY]));

    for x in 0..width {
        let mut steps = f32::INFINITY;
        for y in 0..height {
            let inside = shape.get_pixel(x, y)[0] >= 0.5;
            steps = if inside { 0.0 } else { steps + 1.0 };
            result.put_pixel(x, y, Luma([steps]));
        }
        // the way back finds what is closer from below
        for y in (0..height).rev() {
            let pixel = result.get_pixel_mut(x, y);
            steps = pixel[0].min(steps + 1.0);
            pixel[0] = steps;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_in_every_direction() {
        let mut shape = Plane::new(9, 9);
        shape.put_pixel(4, 4, Luma([1.0]));
        let distance = distance_to(&shape, 8);

        assert_eq!(distance.get_pixel(4, 4)[0], 0.0);
        assert_eq!(distance.get_pixel(4, 0)[0], 4.0);
        assert_eq!(distance.get_pixel(1, 4)[0], 3.0);
        assert_eq!(distance.get_pixel(7, 8)[0], 5.0); // 3 across, 4 down
    }

    #[test]
    fn beyond_the_limit_is_never_underestimated() {
        let mut shape = Plane::new(20, 1);
        shape.put_pixel(0, 0, Luma([1.0]));
        let distance = distance_to(&shape, 5);

        assert_eq!(distance.get_pixel(5, 0)[0], 5.0);
        assert!(distance.get_pixel(6, 0)[0] > 5.0);
    }
}
