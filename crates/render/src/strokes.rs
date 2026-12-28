//! Lines of filament seen from above, each as wide as it is printed.

use slicecraft_application::fdm::layer::Stroke;
use slicecraft_domain::resin::Preview;
use slicecraft_domain::view::ViewFrame;

/// Samples per pixel along each axis.
const SAMPLES: u32 = 3;
/// Picture rows drawn at a time, so the samples of a large picture are
/// never all in memory.
const BAND: u32 = 32;

/// One sample: how far from the middle of its line it is (1 at the line's
/// edge, more on bare plate), and its colour.
type Sample = (f32, [u8; 3]);

/// Draw `strokes` in `frame`. Every line is light in the middle and dark at
/// its edges, so that lines of one colour side by side can be told apart; a
/// point under two lines belongs to the one whose middle is nearer.
pub fn draw_strokes(frame: &ViewFrame, strokes: &[Stroke], background: [u8; 3]) -> Preview {
    let mut out = Preview::blank(frame.width, frame.height);
    let bands = frame.height.div_ceil(BAND) as usize;
    let mut by_band: Vec<Vec<u32>> = vec![Vec::new(); bands];
    for (i, s) in strokes.iter().enumerate() {
        let r = s.width / 2.0;
        let row = |v: f64| frame.to_pixel(0.0, v)[1];
        let top = row(s.from[1].max(s.to[1]) + r) - 1.0;
        let bottom = row(s.from[1].min(s.to[1]) - r) + 1.0;
        if bottom < 0.0 || top >= f64::from(frame.height) {
            continue;
        }
        let band = |y: f64| (y.max(0.0) as usize / BAND as usize).min(bands - 1);
        for list in &mut by_band[band(top)..=band(bottom)] {
            list.push(i as u32);
        }
    }
    let row_bytes = frame.width as usize * 3;
    let mut samples: Vec<Sample> = Vec::new();
    let chunks = out.rgb.chunks_mut(row_bytes * BAND as usize);
    for (band, (rgb, list)) in chunks.zip(&by_band).enumerate() {
        let rows = (rgb.len() / row_bytes) as u32;
        let first = band as u32 * BAND * SAMPLES;
        samples.clear();
        samples.resize(
            (frame.width * SAMPLES * rows * SAMPLES) as usize,
            (f32::INFINITY, background),
        );
        for i in list {
            draw(frame, &strokes[*i as usize], first, &mut samples);
        }
        average(&samples, frame.width, rgb);
    }
    out
}

/// Draw one stroke into sample rows starting with row `first`.
fn draw(frame: &ViewFrame, s: &Stroke, first: u32, samples: &mut [Sample]) {
    let scale = f64::from(SAMPLES);
    let columns = (frame.width * SAMPLES) as usize;
    let point = |p: [f64; 2]| frame.to_pixel(p[0], p[1]).map(|v| v * scale);
    let (a, b) = (point(s.from), point(s.to));
    // A line too thin for the picture still shows.
    let r = (s.width / 2.0 / frame.mm_per_px * scale).max(0.75);
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let squared = dx * dx + dy * dy;
    let rows = samples.len() / columns;
    let from = (a[1].min(b[1]) - r - 0.5).ceil() - f64::from(first);
    let to = (a[1].max(b[1]) + r - 0.5).floor() - f64::from(first);
    if to < 0.0 || from >= rows as f64 {
        return;
    }
    for row in from.max(0.0) as usize..=(to as usize).min(rows - 1) {
        let y = row as f64 + f64::from(first) + 0.5;
        // The part of the line that comes within its radius of this row.
        let along = |edge: f64| ((edge - a[1]) / dy).clamp(0.0, 1.0);
        let (t0, t1) = if dy.abs() > 1e-9 {
            (along(y - r), along(y + r))
        } else {
            (0.0, 1.0)
        };
        let (x0, x1) = (a[0] + dx * t0, a[0] + dx * t1);
        let left = (x0.min(x1) - r - 0.5).ceil().max(0.0);
        let right = (x0.max(x1) + r - 0.5).floor().min(columns as f64 - 1.0);
        if left > right {
            continue;
        }
        for column in left as usize..=right as usize {
            let x = column as f64 + 0.5;
            let t = if squared > 0.0 {
                (((x - a[0]) * dx + (y - a[1]) * dy) / squared).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let off = (a[0] + dx * t - x).hypot(a[1] + dy * t - y) / r;
            let sample = &mut samples[row * columns + column];
            if off <= 1.0 && (off as f32) < sample.0 {
                *sample = (off as f32, shaded(s.color.0, off));
            }
        }
    }
}

/// `color` as it looks `off` the middle of a line: lifted in the middle, so
/// that black lines show too, and darker towards the edge.
fn shaded(color: [u8; 3], off: f64) -> [u8; 3] {
    let edge = off * off;
    color.map(|c| {
        let c = f64::from(c);
        let lifted = c + (255.0 - c) * 0.18 * (1.0 - edge);
        (lifted * (1.0 - 0.5 * edge * edge)) as u8
    })
}

/// The picture rows the samples make.
fn average(samples: &[Sample], width: u32, rgb: &mut [u8]) {
    let (n, columns) = (SAMPLES as usize, (width * SAMPLES) as usize);
    for (i, pixel) in rgb.chunks_exact_mut(3).enumerate() {
        let (x, y) = (i % width as usize * n, i / width as usize * n);
        let mut sum = [0u32; 3];
        for row in y..y + n {
            for (_, color) in &samples[row * columns + x..][..n] {
                for (total, c) in sum.iter_mut().zip(color) {
                    *total += u32::from(*c);
                }
            }
        }
        for (out, total) in pixel.iter_mut().zip(sum) {
            *out = (total / (SAMPLES * SAMPLES)) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::fdm::Color;
    use slicecraft_domain::view::View;

    const PLATE: [u8; 3] = [240, 240, 240];

    fn frame(width: u32, height: u32) -> ViewFrame {
        // 0.1 mm per pixel, X from 0, Y down from the top row.
        ViewFrame {
            view: View::Top,
            origin: [0.0, f64::from(height) / 10.0],
            mm_per_px: 0.1,
            width,
            height,
        }
    }

    fn stroke(from: [f64; 2], to: [f64; 2], color: [u8; 3]) -> Stroke {
        Stroke {
            from,
            to,
            width: 1.0,
            color: Color(color),
        }
    }

    #[test]
    fn a_line_is_as_wide_as_it_is_printed() {
        // Y 5 of 10 mm: rows 45 to 55, across the edge of a band or not.
        let p = draw_strokes(
            &frame(100, 100),
            &[stroke([2.0, 5.0], [8.0, 5.0], [200, 0, 0])],
            PLATE,
        );
        let inked = (0..100).filter(|y| p.pixel(50, *y) != PLATE).count();
        assert_eq!(inked, 10);
        // Round ends reach half a width past the last point.
        assert_ne!(p.pixel(16, 50), PLATE);
        assert_eq!(p.pixel(14, 50), PLATE);
        assert_eq!(p.pixel(15, 45), PLATE);
        assert!(p.pixel(50, 50)[0] > p.pixel(50, 45)[0], "dark at the edge");
    }

    #[test]
    fn slanted_lines_cross_bands_whole() {
        let p = draw_strokes(
            &frame(100, 100),
            &[stroke([1.0, 1.0], [9.0, 9.0], [0, 0, 0])],
            PLATE,
        );
        for i in 12..88 {
            let c = p.pixel(i, 99 - i);
            assert!(c[0] > 20 && c[0] < 60, "{i}: {c:?}");
        }
        assert_eq!(p.pixel(10, 10), PLATE);
    }

    #[test]
    fn a_point_belongs_to_the_nearer_line_whatever_the_order() {
        let a = stroke([0.0, 2.0], [10.0, 2.0], [200, 0, 0]);
        let b = stroke([0.0, 2.8], [10.0, 2.8], [0, 0, 200]);
        let f = frame(100, 50);
        assert_eq!(
            draw_strokes(&f, &[a, b], PLATE).rgb,
            draw_strokes(&f, &[b, a], PLATE).rgb
        );
    }
}
