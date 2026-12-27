//! The soft shadow that lifts the sticker off the background.

use image::{Luma, Rgba32FImage, imageops};

use crate::distance::Plane;
use crate::paint::{BLACK, paint_behind};

/// One layer of shadow. Offsets and blur are in sticker pixels.
struct Shadow {
    right: f32,
    down: f32,
    blur: f32,
    opacity: f32,
}

/// From front to back: a tight one where the sticker touches the surface, and
/// a wide one around it.
const SOFT: [Shadow; 2] = [
    Shadow {
        right: 1.0,
        down: 1.5,
        blur: 1.2,
        opacity: 0.28,
    },
    Shadow {
        right: 3.0,
        down: 5.0,
        blur: 5.0,
        opacity: 0.38,
    },
];

/// Paints a soft shadow behind everything drawn so far.
///
/// `scale` is how many pixels of the drawing make one pixel of the sticker.
pub fn add_soft_shadow(drawing: &mut Rgba32FImage, scale: f32) {
    let silhouette = Plane::from_fn(drawing.width(), drawing.height(), |x, y| {
        Luma([drawing.get_pixel(x, y)[3]])
    });
    for shadow in &SOFT {
        paint_behind(drawing, BLACK, &shadow.cast(&silhouette, scale));
    }
}

impl Shadow {
    /// The shadow this layer makes for the given silhouette.
    fn cast(&self, silhouette: &Plane, scale: f32) -> Plane {
        let right = (self.right * scale).round() as u32;
        let down = (self.down * scale).round() as u32;

        let moved = Plane::from_fn(silhouette.width(), silhouette.height(), |x, y| {
            // `None` when the pixel would come from outside the image
            let source = x.checked_sub(right).zip(y.checked_sub(down));
            let value = source.map_or(0.0, |(x, y)| silhouette.get_pixel(x, y)[0]);
            Luma([value * self.opacity])
        });
        imageops::blur(&moved, self.blur * scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_falls_down_and_to_the_right() {
        let silhouette = Plane::from_fn(60, 60, |x, y| {
            let inside = (20..40).contains(&x) && (20..40).contains(&y);
            Luma([if inside { 1.0 } else { 0.0 }])
        });
        let shadow = SOFT[1].cast(&silhouette, 1.0);
        let at = |x, y| shadow.get_pixel(x, y)[0];

        assert!(at(30, 45) > at(30, 14)); // below is darker than above
        assert!(at(45, 30) > at(14, 30)); // right is darker than left
        assert!(
            shadow
                .pixels()
                .all(|pixel| pixel[0] <= SOFT[1].opacity + 0.001)
        );
    }
}
