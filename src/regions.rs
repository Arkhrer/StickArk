//! Finds groups of connected pixels in a mask.

use crate::grid::Mask;

/// Which neighbors count as connected.
#[derive(Clone, Copy)]
pub enum Neighbors {
    /// Up, down, left and right.
    Sides,
    /// The sides and the four corners.
    SidesAndCorners,
}

impl Neighbors {
    fn offsets(self) -> &'static [(i32, i32)] {
        const ALL: [(i32, i32); 8] = [
            (0, -1),
            (-1, 0),
            (1, 0),
            (0, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ];
        match self {
            Neighbors::Sides => &ALL[..4],
            Neighbors::SidesAndCorners => &ALL,
        }
    }

    /// The neighbors of a pixel that are inside an image of the given size.
    pub fn around(
        self,
        (x, y): (u32, u32),
        (width, height): (u32, u32),
    ) -> impl Iterator<Item = (u32, u32)> {
        self.offsets().iter().filter_map(move |&(dx, dy)| {
            let x = x.checked_add_signed(dx).filter(|&x| x < width)?;
            let y = y.checked_add_signed(dy).filter(|&y| y < height)?;
            Some((x, y))
        })
    }
}

/// Keeps only the regions approved by `keep`, which receives their pixels.
pub fn keep_regions(
    mask: &Mask,
    neighbors: Neighbors,
    keep: impl Fn(&[(u32, u32)]) -> bool,
) -> Mask {
    let mut kept = mask.map(|_| false);
    visit_regions(mask, neighbors, |region| {
        if keep(region) {
            for &(x, y) in region {
                kept.set(x, y, true);
            }
        }
    });
    kept
}

/// Calls `visit` with the pixels of each region.
pub fn visit_regions(mask: &Mask, neighbors: Neighbors, mut visit: impl FnMut(&[(u32, u32)])) {
    let size = mask.size();
    let mut unvisited = mask.clone();

    for y in 0..size.1 {
        for x in 0..size.0 {
            if !unvisited.get(x, y) {
                continue;
            }
            // the region grows while it still has neighbors to add
            unvisited.set(x, y, false);
            let mut region = vec![(x, y)];
            let mut next = 0;
            while let Some(&pixel) = region.get(next) {
                next += 1;
                for (x, y) in neighbors.around(pixel, size) {
                    if unvisited.get(x, y) {
                        unvisited.set(x, y, false);
                        region.push((x, y));
                    }
                }
            }
            visit(&region);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws a mask from text: `#` is inside.
    fn mask(rows: &[&str]) -> Mask {
        Mask::from_fn(rows[0].len() as u32, rows.len() as u32, |x, y| {
            rows[y as usize].as_bytes()[x as usize] == b'#'
        })
    }

    #[test]
    fn keeps_only_the_chosen_regions() {
        let drawing = mask(&["##..#", "##...", "....#"]);
        let large = keep_regions(&drawing, Neighbors::SidesAndCorners, |region| {
            region.len() > 1
        });

        assert_eq!(large, mask(&["##...", "##...", "....."]));
    }

    #[test]
    fn corners_connect_only_when_asked() {
        let diagonal = mask(&["#.", ".#"]);
        let pair = |region: &[(u32, u32)]| region.len() == 2;

        assert_eq!(
            keep_regions(&diagonal, Neighbors::SidesAndCorners, pair),
            diagonal
        );
        assert_eq!(
            keep_regions(&diagonal, Neighbors::Sides, pair),
            mask(&["..", ".."])
        );
    }
}
