//! How much filament a colour change purges, as OrcaSlicer-family slicers
//! work it out from the two colours (their `FlushVolCalc`).

use super::Color;

/// What every change purges at least, mm³, before the nozzle's own volume.
const LEAST: f64 = 60.0;
/// The most a change purges, mm³.
const MOST: f64 = 900.0;

/// Purge volume when `from` is changed for `to`, mm³. `nozzle_volume` is
/// what the hotend holds (the printer preset's `nozzle_volume`).
///
/// Dark to light takes the most: the leftovers show in a light colour.
pub fn flush_volume(from: Color, to: Color, nozzle_volume: f64) -> u32 {
    if from == to {
        return 0;
    }
    let (a, b) = (Hsv::of(from), Hsv::of(to));
    let mut hue = (a.x - b.x).hypot(a.y - b.y).min(1.2);
    let (la, lb) = (luminance(from), luminance(to));
    let light = if lb >= la {
        (lb - la).powf(0.7) * 560.0
    } else {
        hue = hue.min(0.67 * b.v + 0.33 * a.v);
        (la - lb) * 80.0
    };
    let hue = 230.0 * hue;
    // The third side of a triangle with 120° between the two: together they
    // count for more than the larger, for less than their sum.
    let both = (hue * hue + light * light + hue * light).sqrt();
    (both.max(LEAST) + nozzle_volume).min(MOST) as u32
}

fn luminance(c: Color) -> f64 {
    let [r, g, b] = c.0.map(|v| f64::from(v) / 255.0);
    // The slicer keeps this in single precision, where white is exactly 1.
    f64::from((0.3 * r + 0.59 * g + 0.11 * b) as f32)
}

/// Hue and saturation as a point in the colour disc of brightness `v`.
struct Hsv {
    x: f64,
    y: f64,
    v: f64,
}

impl Hsv {
    fn of(c: Color) -> Self {
        let [r, g, b] = c.0.map(|v| f64::from(v) / 255.0);
        let v = r.max(g).max(b);
        let chroma = v - r.min(g).min(b);
        let hue = if chroma <= 0.0 {
            0.0
        } else if v == r {
            ((g - b) / chroma).rem_euclid(6.0)
        } else if v == g {
            (b - r) / chroma + 2.0
        } else {
            (r - g) / chroma + 4.0
        };
        let angle = hue * std::f64::consts::FRAC_PI_3;
        // Saturation times brightness is the chroma.
        Self {
            x: angle.cos() * chroma,
            y: angle.sin() * chroma,
            v,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Matrices ElegooSlicer 1.5 saved in projects, whose printer's nozzle
    /// holds 107 mm³.
    #[test]
    fn volumes_match_what_the_slicer_saves() {
        for (colors, saved) in [
            (
                "#FFFFFF #FF0006 #00C1AE #FF0001",
                "0 369 303 369 692 0 515 167 554 327 0 327 692 167 516 0",
            ),
            (
                "#1A1A1A #F2F2F2 #F2C200 #D02020",
                "0 605 655 418 174 0 334 295 228 461 0 288 195 604 509 0",
            ),
            ("#000000 #FFFF00", "0 768 234 0"),
        ] {
            let colors: Vec<Color> = colors
                .split(' ')
                .map(|c| Color::parse(c).unwrap())
                .collect();
            let matrix: Vec<String> = colors
                .iter()
                .flat_map(|a| {
                    colors
                        .iter()
                        .map(|b| flush_volume(*a, *b, 107.0).to_string())
                })
                .collect();
            assert_eq!(matrix.join(" "), saved);
        }
    }
}
