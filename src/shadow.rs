//! The shadow that lifts the sticker off the background.

use clap::ValueEnum;
use image::Rgba32FImage;
use serde::{Deserialize, Deserializer, Serialize};

use crate::grid::Grid;
use crate::paint::{BLACK, paint_behind};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Shadow {
    None,
    /// Blurred, like a sticker over a table
    #[default]
    Soft,
    /// A displaced copy of the shape, like in a comic
    Hard,
}

/// One layer of shadow. Offsets and blur are in sticker pixels.
struct Layer {
    right: f32,
    down: f32,
    blur: f32,
    opacity: f32,
}

/// From front to back: a tight one where the sticker touches the surface, and
/// a wide one around it.
const SOFT: [Layer; 2] = [
    Layer {
        right: 1.0,
        down: 1.5,
        blur: 1.2,
        opacity: 0.28,
    },
    Layer {
        right: 3.0,
        down: 5.0,
        blur: 5.0,
        opacity: 0.38,
    },
];

const HARD: [Layer; 1] = [Layer {
    right: 6.0,
    down: 6.0,
    blur: 0.4, // only to smooth the edge
    opacity: 0.85,
}];

impl Shadow {
    fn layers(self) -> &'static [Layer] {
        match self {
            Self::None => &[],
            Self::Soft => &SOFT,
            Self::Hard => &HARD,
        }
    }

    /// Paints the shadow behind everything drawn so far.
    ///
    /// `scale` is how many pixels of the drawing make one pixel of the sticker.
    pub fn paint(self, drawing: &mut Rgba32FImage, scale: f32) {
        let silhouette = Grid::from_fn(drawing.width(), drawing.height(), |x, y| {
            drawing.get_pixel(x, y)[3]
        });
        for layer in self.layers() {
            paint_behind(drawing, BLACK, &layer.cast(&silhouette, scale));
        }
    }

    /// Reads a shadow from a file. The first versions only had the soft one, and
    /// saved whether it was on.
    pub fn read<'de, D: Deserializer<'de>>(file: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)] // tries one after the other
        enum Saved {
            Now(Shadow),
            Before(bool),
        }
        Ok(match Saved::deserialize(file)? {
            Saved::Now(shadow) => shadow,
            Saved::Before(true) => Self::Soft,
            Saved::Before(false) => Self::None,
        })
    }
}

impl Layer {
    /// The shadow this layer makes for the given silhouette.
    fn cast(&self, silhouette: &Grid<f32>, scale: f32) -> Grid<f32> {
        let right = (self.right * scale).round() as u32;
        let down = (self.down * scale).round() as u32;

        let (width, height) = silhouette.size();
        let moved = Grid::from_fn(width, height, |x, y| {
            // `None` when the pixel would come from outside the image
            let source = x.checked_sub(right).zip(y.checked_sub(down));
            source.map_or(0.0, |(x, y)| silhouette.get(x, y)) * self.opacity
        });
        moved.blur(self.blur * scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_falls_down_and_to_the_right() {
        let silhouette = Grid::from_fn(60, 60, |x, y| {
            let inside = (20..40).contains(&x) && (20..40).contains(&y);
            if inside { 1.0 } else { 0.0 }
        });
        let shadow = SOFT[1].cast(&silhouette, 1.0);
        let at = |x, y| shadow.get(x, y);

        assert!(at(30, 45) > at(30, 14)); // below is darker than above
        assert!(at(45, 30) > at(14, 30)); // right is darker than left
        assert!(
            shadow
                .values()
                .all(|value| value <= SOFT[1].opacity + 0.001)
        );
    }
    #[test]
    fn hard_shadow_keeps_the_shape() {
        let silhouette = Grid::from_fn(60, 60, |x, y| {
            let inside = (20..40).contains(&x) && (20..40).contains(&y);
            if inside { 1.0 } else { 0.0 }
        });
        let shadow = HARD[0].cast(&silhouette, 1.0);

        // the same square, 6 pixels down and to the right
        assert!(shadow.get(28, 28) > 0.84 && shadow.get(43, 43) > 0.84);
        assert!(shadow.get(24, 30) < 0.01 && shadow.get(47, 30) < 0.01);
    }
}
