//! The tray icon's picture: a white «T» on a blue square with round corners,
//! drawn in pixels so it needs no file and no font, at whatever size Windows
//! asks for.

/// Colours, as premultiplied BGRA words (what a 32-bit DIB holds).
pub const CLEAR: u32 = 0x0000_0000;
pub const BLUE: u32 = 0xFF1E_64C8;
pub const WHITE: u32 = 0xFFFF_FFFF;

/// The picture, `size` by `size`, top row first.
pub fn t_pixels(size: usize) -> Vec<u32> {
    let side = size as f32;
    let radius = side * 0.22;
    let within = |value: f32, from: f32, to: f32| value >= side * from && value < side * to;
    (0..size * size)
        .map(|index| {
            // The pixel's centre.
            let (x, y) = ((index % size) as f32 + 0.5, (index / size) as f32 + 0.5);
            // Outside the round corners: nothing.
            let cx = x.clamp(radius, side - radius);
            let cy = y.clamp(radius, side - radius);
            if (x - cx).powi(2) + (y - cy).powi(2) > radius * radius {
                return CLEAR;
            }
            let bar = within(x, 0.2, 0.8) && within(y, 0.18, 0.36);
            let stem = within(x, 0.39, 0.61) && within(y, 0.18, 0.84);
            if bar || stem {
                WHITE
            } else {
                BLUE
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pixels: &[u32], size: usize, x: usize, y: usize) -> u32 {
        pixels[y * size + x]
    }

    #[test]
    fn the_t_is_white_on_blue_with_round_corners() {
        for size in [16, 20, 24, 32, 48] {
            let p = t_pixels(size);
            assert_eq!(p.len(), size * size);
            assert_eq!(at(&p, size, 0, 0), CLEAR, "{size}: the corner is cut");
            assert_eq!(at(&p, size, size / 2, size / 4), WHITE, "{size}: the bar of the T");
            assert_eq!(at(&p, size, size / 2, size * 3 / 4), WHITE, "{size}: the stem");
            assert_eq!(at(&p, size, size / 5, size * 3 / 4), BLUE, "{size}: beside the stem");
            assert_eq!(at(&p, size, size / 2, size / 10), BLUE, "{size}: above the bar");
        }
    }
}
