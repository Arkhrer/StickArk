//! A rectangle of values, one per pixel: a mask, a distance, an opacity.

use image::{ImageBuffer, Luma, imageops};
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

impl Grid<f32> {
    /// Gaussian blur; `sigma` is in pixels.
    pub fn blur(&self, sigma: f32) -> Self {
        let image: ImageBuffer<Luma<f32>, _> =
            ImageBuffer::from_raw(self.width, self.height, self.cells.as_slice())
                .expect("a grid always has width * height cells");
        Self {
            cells: imageops::blur(&image, sigma).into_raw(),
            ..*self
        }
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
}
