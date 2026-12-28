//! A rectangle of values, one per pixel: a mask, a distance, an opacity.

use image::imageops::{self, GaussianBlurParameters};
use image::{ImageBuffer, Luma};
use rayon::prelude::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Grid<T> {
    width: u32,
    height: u32,
    cells: Vec<T>, // row by row, from the top left
}

/// `true` where the pixel belongs to some shape.
pub type Mask = Grid<bool>;

impl<T: Send> Grid<T> {
    /// Asks `value` for the content of each pixel, using every processor core.
    pub fn from_fn(width: u32, height: u32, value: impl Fn(u32, u32) -> T + Sync) -> Self {
        let value = &value;
        let cells = (0..height)
            .into_par_iter()
            .flat_map_iter(|y| (0..width).map(move |x| value(x, y)))
            .collect();
        Self {
            width,
            height,
            cells,
        }
    }
}

impl<T> Grid<T> {
    /// Like `from_fn`, but one pixel after the other, row by row.
    pub fn in_order(width: u32, height: u32, mut value: impl FnMut(u32, u32) -> T) -> Self {
        let mut cells = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height {
            for x in 0..width {
                cells.push(value(x, y));
            }
        }
        Self {
            width,
            height,
            cells,
        }
    }
}

impl<T: Copy> Grid<T> {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn get(&self, x: u32, y: u32) -> T {
        self.cells[self.index(x, y)]
    }

    pub fn set(&mut self, x: u32, y: u32, value: T) {
        let index = self.index(x, y);
        self.cells[index] = value;
    }

    fn index(&self, x: u32, y: u32) -> usize {
        debug_assert!(x < self.width && y < self.height);
        y as usize * self.width as usize + x as usize
    }

    /// All values, row by row.
    pub fn values(&self) -> impl Iterator<Item = T> {
        self.cells.iter().copied()
    }

    /// A new grid with `change` applied to each value.
    pub fn map<U>(&self, change: impl Fn(T) -> U) -> Grid<U> {
        Grid {
            width: self.width,
            height: self.height,
            cells: self.values().map(change).collect(),
        }
    }

    /// A new grid made from two of the same size, value by value.
    pub fn combine<U: Copy, V>(&self, other: &Grid<U>, join: impl Fn(T, U) -> V) -> Grid<V> {
        assert_eq!(self.size(), other.size());
        let pairs = self.values().zip(other.values());
        Grid {
            width: self.width,
            height: self.height,
            cells: pairs.map(|(a, b)| join(a, b)).collect(),
        }
    }
}

impl<T: Copy + Send + Sync> Grid<T> {
    /// Another size, taking for each pixel the value of the nearest one.
    pub fn resize(&self, width: u32, height: u32) -> Self {
        let nearest = |position, to, from| {
            let position = (position as f32 + 0.5) * from as f32 / to as f32;
            (position as u32).min(from - 1)
        };
        Self::from_fn(width, height, |x, y| {
            self.get(
                nearest(x, width, self.width),
                nearest(y, height, self.height),
            )
        })
    }
}

impl Grid<f32> {
    /// Another size, with gradual changes from one value to the next.
    pub fn resize_smoothly(&self, width: u32, height: u32) -> Self {
        // the two closest values, and how close the second one is
        let around = |position, to, from| {
            let position = (position as f32 + 0.5) * from as f32 / to as f32 - 0.5;
            let position = position.clamp(0.0, (from - 1) as f32);
            let first = position as u32;
            (first, (first + 1).min(from - 1), position.fract())
        };
        Self::from_fn(width, height, |x, y| {
            let (left, right, across) = around(x, width, self.width);
            let (top, bottom, down) = around(y, height, self.height);
            let row = |y| self.get(left, y) * (1.0 - across) + self.get(right, y) * across;
            row(top) * (1.0 - down) + row(bottom) * down
        })
    }

    /// The largest value within `radius` pixels of each pixel. Light areas
    /// grow and dark ones shrink.
    pub fn max_around(&self, radius: u32) -> Self {
        let width = self.width as usize;
        let rows = self.height as usize;
        // how far to look sideways, for each distance up or down: a circle
        let reach = |dy: i32| {
            ((radius as f32).powi(2) - (dy as f32).powi(2))
                .sqrt()
                .round() as u32
        };
        let radius = radius as i32;

        let mut result = self.clone();
        let mut wide = self.cells.clone(); // the maximum looking `step` pixels sideways
        for step in 0..=radius as u32 {
            if step > 0 {
                wide.par_chunks_mut(width).for_each(widen);
            }
            let offsets: Vec<i32> = (-radius..=radius).filter(|&dy| reach(dy) == step).collect();
            result
                .cells
                .par_chunks_mut(width)
                .enumerate()
                .for_each(|(y, row)| {
                    for &dy in &offsets {
                        let source = y.checked_add_signed(dy as isize).filter(|&y| y < rows);
                        let Some(source) = source else { continue };
                        for (value, other) in row.iter_mut().zip(&wide[source * width..]) {
                            *value = value.max(*other);
                        }
                    }
                });
        }
        result
    }

    /// The smallest value within `radius` pixels of each pixel.
    pub fn min_around(&self, radius: u32) -> Self {
        self.map(|value| -value)
            .max_around(radius)
            .map(|value| -value)
    }

    /// Gaussian blur; `sigma` is in pixels.
    pub fn blur(&self, sigma: f32) -> Self {
        Self {
            cells: imageops::blur(&self.as_image(), sigma).into_raw(),
            ..*self
        }
    }

    /// Gaussian blur, with a different `sigma` across and down.
    pub fn blur_unevenly(&self, across: f32, down: f32) -> Self {
        // the library asks for the size of the window, and finds sigma with this
        // same formula
        let window = |sigma: f32| 2.0 * ((sigma - 0.8) / 0.3 + 1.0) + 1.0;
        let sigmas =
            GaussianBlurParameters::new_anisotropic_kernel_size(window(across), window(down));
        Self {
            cells: imageops::blur_advanced(&self.as_image(), sigmas).into_raw(),
            ..*self
        }
    }

    fn as_image(&self) -> ImageBuffer<Luma<f32>, &[f32]> {
        ImageBuffer::from_raw(self.width, self.height, self.cells.as_slice())
            .expect("a grid always has width * height cells")
    }

    /// How much the value grows from left to right and from top to bottom.
    pub fn slope(&self) -> Grid<(f32, f32)> {
        let (right, bottom) = (self.width - 1, self.height - 1);
        Grid::in_order(self.width, self.height, |x, y| {
            let (left, up) = (x.saturating_sub(1), y.saturating_sub(1));
            let across = self.get((x + 1).min(right), y) - self.get(left, y);
            let down = self.get(x, (y + 1).min(bottom)) - self.get(x, up);
            (across / 2.0, down / 2.0)
        })
    }
}

/// Replaces each value with the largest among itself and its two neighbors.
fn widen(row: &mut [f32]) {
    let mut left = f32::NEG_INFINITY;
    for x in 0..row.len() {
        let here = row[x];
        let right = row.get(x + 1).copied().unwrap_or(f32::NEG_INFINITY);
        row[x] = left.max(here).max(right);
        left = here;
    }
}

impl Mask {
    pub fn count(&self) -> usize {
        self.values().filter(|&inside| inside).count()
    }

    pub fn any(&self) -> bool {
        self.values().any(|inside| inside)
    }

    /// Inside both masks.
    pub fn and(&self, other: &Mask) -> Mask {
        self.combine(other, |a, b| a && b)
    }

    /// Inside at least one of the masks.
    pub fn or(&self, other: &Mask) -> Mask {
        self.combine(other, |a, b| a || b)
    }

    /// Inside this mask but not the other.
    pub fn without(&self, other: &Mask) -> Mask {
        self.combine(other, |a, b| a && !b)
    }

    pub fn inverted(&self) -> Mask {
        self.map(|inside| !inside)
    }

    /// 1 inside the mask and 0 outside, ready to be blurred.
    pub fn to_opacity(&self) -> Grid<f32> {
        self.map(|inside| if inside { 1.0 } else { 0.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_each_value_in_its_place() {
        let mut grid = Grid::from_fn(3, 2, |x, y| x + 10 * y);
        assert_eq!(grid.get(2, 1), 12);

        grid.set(2, 1, 99);
        assert_eq!(grid.values().collect::<Vec<_>>(), [0, 1, 2, 10, 11, 99]);
    }

    #[test]
    fn combines_value_by_value() {
        let a = Grid::from_fn(2, 1, |x, _| x);
        let b = a.map(|value| value > 0);
        let sum = a.combine(&b, |number, flag| if flag { number + 5 } else { number });

        assert_eq!(sum, Grid::from_fn(2, 1, |x, _| x * 6));
    }

    #[test]
    fn changes_size() {
        let grid = Grid::from_fn(4, 2, |x, _| if x < 2 { 0.0 } else { 1.0 });

        assert_eq!(grid.resize(8, 4).values().sum::<f32>(), 16.0);
        assert_eq!(grid.resize(2, 1), Grid::from_fn(2, 1, |x, _| x as f32));
        let smooth = grid.resize_smoothly(8, 4);
        assert_eq!(
            [0, 3, 4, 7].map(|x| smooth.get(x, 1)),
            [0.0, 0.25, 0.75, 1.0]
        );
    }

    #[test]
    fn uneven_blur_is_wider_in_one_direction() {
        let dot = Grid::from_fn(41, 41, |x, y| if (x, y) == (20, 20) { 1.0 } else { 0.0 });
        let same = dot.blur_unevenly(3.0, 3.0);
        assert!((same.get(23, 20) - dot.blur(3.0).get(23, 20)).abs() < 1e-3);

        let wide = dot.blur_unevenly(4.0, 1.2);
        assert!(wide.get(24, 20) > 10.0 * wide.get(20, 24));
    }

    #[test]
    fn slope_points_to_larger_values() {
        let hill = Grid::from_fn(5, 5, |x, y| 3.0 * x as f32 - y as f32);
        assert_eq!(hill.slope().get(2, 2), (3.0, -1.0));
    }

    #[test]
    fn maximum_spreads_in_a_circle() {
        let dot = Grid::from_fn(9, 9, |x, y| if (x, y) == (4, 4) { 1.0 } else { 0.0 });
        let spread = dot.max_around(3);

        assert_eq!(spread.get(4, 1), 1.0); // 3 up
        assert_eq!(spread.get(6, 6), 1.0); // 2 across and 2 down
        assert_eq!(spread.get(7, 7), 0.0); // the corner of the square
        assert_eq!(dot.min_around(1).get(4, 4), 0.0);
    }
}
