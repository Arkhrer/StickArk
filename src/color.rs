//! Colors as people write them, like #ff8800.

/// Red, green and blue.
pub type Rgb = [u8; 3];

/// Understands `#ff8800`, `ff8800` and the short form `#f80`.
pub fn read_color(text: &str) -> Option<Rgb> {
    let text = text.trim();
    let digits: Vec<u8> = text
        .strip_prefix('#')
        .unwrap_or(text)
        .chars()
        .map(|digit| digit.to_digit(16).map(|value| value as u8))
        .collect::<Option<_>>()?;
    match digits[..] {
        [r, g, b] => Some([r, g, b].map(|digit| digit * 17)), // f is ff
        [r1, r2, g1, g2, b1, b2] => Some([r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2]),
        _ => None,
    }
}

pub fn write_color([r, g, b]: Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_people_write() {
        assert_eq!(read_color("#ff8800"), Some([255, 136, 0]));
        assert_eq!(read_color(" FF8800 "), Some([255, 136, 0]));
        assert_eq!(read_color("#f80"), Some([255, 136, 0]));
        for wrong in ["", "#", "#ff88", "#ff880", "#gg8800", "orange", "#ff8800ff"] {
            assert_eq!(read_color(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn writes_what_it_reads() {
        assert_eq!(write_color([0, 10, 255]), "#000aff");
        assert_eq!(read_color(&write_color([1, 2, 3])), Some([1, 2, 3]));
    }
}
