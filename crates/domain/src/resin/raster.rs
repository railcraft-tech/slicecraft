//! Scanline fill of a layer's edges into runs, with optional anti-aliasing.

use serde::Serialize;

use super::{Edge, RunSink};

/// What one rasterised layer covers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct LayerStats {
    /// Sum of pixel values / 255: the number of fully lit pixels it is worth.
    pub lit: f64,
    /// Lit pixels with any value.
    pub pixels: u64,
    /// `[x0, y0, x1, y1]`, end exclusive. `None` for an empty layer.
    pub bbox: Option<[u32; 4]>,
}

impl LayerStats {
    pub fn is_empty(&self) -> bool {
        self.pixels == 0
    }
}

/// An edge ready for scanning: top end, slope, and winding.
#[derive(Debug, Clone, Copy)]
struct Scan {
    y0: f64,
    y1: f64,
    x0: f64,
    dxdy: f64,
    wind: i32,
}

/// Fills layers. Keep one per worker thread: its buffers are reused, so a
/// layer allocates nothing once the buffers have grown.
pub struct Rasterizer {
    /// Sub-rows per pixel row, and sub-steps of horizontal coverage. 1 is
    /// plain on/off pixels.
    samples: u32,
    scans: Vec<Scan>,
    active: Vec<usize>,
    crossings: Vec<(f64, i32)>,
    full: Vec<(u32, i32)>,
    partial: Vec<(u32, f32)>,
}

impl Rasterizer {
    /// `anti_aliasing` is 1 (off), 2, 4, 8, or 16 sub-rows per row.
    pub fn new(anti_aliasing: u32) -> Self {
        Self {
            samples: anti_aliasing.clamp(1, 16),
            scans: Vec::new(),
            active: Vec::new(),
            crossings: Vec::new(),
            full: Vec::new(),
            partial: Vec::new(),
        }
    }

    /// Fill `edges` on a `width` x `height` image with the non-zero rule.
    pub fn fill<S: RunSink + ?Sized>(
        &mut self,
        edges: &[Edge],
        width: u32,
        height: u32,
        sink: &mut S,
    ) -> LayerStats {
        self.scans.clear();
        for e in edges {
            let (top, bottom, wind) = if e.a.1 < e.b.1 {
                (e.a, e.b, 1)
            } else if e.a.1 > e.b.1 {
                (e.b, e.a, -1)
            } else {
                continue;
            };
            if bottom.1 <= 0.0 || top.1 >= f64::from(height) {
                continue;
            }
            self.scans.push(Scan {
                y0: top.1,
                y1: bottom.1,
                x0: top.0,
                dxdy: (bottom.0 - top.0) / (bottom.1 - top.1),
                wind,
            });
        }
        let mut out = Emitter::new(sink);
        if self.scans.is_empty() {
            return out.stats;
        }
        self.scans.sort_unstable_by(|a, b| a.y0.total_cmp(&b.y0));
        self.active.clear();
        let s = self.samples;
        let step = 1.0 / f64::from(s);
        let last = self
            .scans
            .iter()
            .map(|e| e.y1)
            .fold(0.0f64, f64::max)
            .ceil()
            .min(f64::from(height)) as u32;
        let mut next = 0;
        let mut row = self.scans[0].y0.floor().max(0.0) as u32;
        while row < last {
            if self.active.is_empty() {
                // Jump over empty rows to the next edge.
                match self.scans.get(next) {
                    Some(e) => row = row.max(e.y0.floor().max(0.0) as u32),
                    None => break,
                }
                if row >= last {
                    break;
                }
            }
            self.full.clear();
            self.partial.clear();
            for sub in 0..s {
                let y = f64::from(row) + (f64::from(sub) + 0.5) * step;
                while next < self.scans.len() && self.scans[next].y0 <= y {
                    self.active.push(next);
                    next += 1;
                }
                let scans = &self.scans;
                self.active.retain(|&i| scans[i].y1 > y);
                self.crossings.clear();
                for &i in &self.active {
                    let e = &scans[i];
                    if e.y0 <= y {
                        self.crossings.push((e.x0 + (y - e.y0) * e.dxdy, e.wind));
                    }
                }
                self.crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                let mut winding = 0;
                let mut start = 0.0;
                for k in 0..self.crossings.len() {
                    let (x, w) = self.crossings[k];
                    let was = winding;
                    winding += w;
                    if was == 0 && winding != 0 {
                        start = x;
                    } else if was != 0 && winding == 0 {
                        self.span(start, x, width, row, &mut out);
                    }
                }
            }
            if s > 1 {
                self.flush_row(row, &mut out);
            }
            row += 1;
        }
        out.finish()
    }

    /// One filled span of a sub-row, from `a` to `b` in pixel columns.
    fn span<S: RunSink + ?Sized>(
        &mut self,
        a: f64,
        b: f64,
        width: u32,
        row: u32,
        out: &mut Emitter<S>,
    ) {
        let w = f64::from(width);
        let (a, b) = (a.clamp(0.0, w), b.clamp(0.0, w));
        if b <= a {
            return;
        }
        if self.samples == 1 {
            // A pixel is lit when its centre is inside.
            let x0 = (a - 0.5).ceil().max(0.0) as u32;
            let x1 = ((b - 0.5).ceil().max(0.0) as u32).min(width);
            if x1 > x0 {
                out.run(row, x0, x1 - x0, 255);
            }
            return;
        }
        let (fa, fb) = (a.floor(), b.floor());
        if fa == fb {
            self.partial.push((fa as u32, (b - a) as f32));
            return;
        }
        let first_full = a.ceil();
        if first_full > a {
            self.partial.push((fa as u32, (first_full - a) as f32));
        }
        if b > fb && (fb as u32) < width {
            self.partial.push((fb as u32, (b - fb) as f32));
        }
        if fb > first_full {
            self.full.push((first_full as u32, 1));
            self.full.push((fb as u32, -1));
        }
    }

    /// Sum the sub-rows' coverage of one row and emit it.
    fn flush_row<S: RunSink + ?Sized>(&mut self, row: u32, out: &mut Emitter<S>) {
        if self.full.is_empty() && self.partial.is_empty() {
            return;
        }
        self.full.sort_unstable_by_key(|e| e.0);
        self.partial.sort_unstable_by_key(|p| p.0);
        let s = self.samples as f32;
        let value = |cover: f32| -> u8 { (cover / s * 255.0).round().clamp(0.0, 255.0) as u8 };
        let (mut i, mut j) = (0, 0);
        let mut count = 0i32;
        let mut x = 0u32;
        loop {
            let nf = self.full.get(i).map(|e| e.0);
            let np = self.partial.get(j).map(|p| p.0);
            let Some(at) = [nf, np].into_iter().flatten().min() else {
                break;
            };
            if at > x && count > 0 {
                out.run(row, x, at - x, value(count as f32));
            }
            x = x.max(at);
            while i < self.full.len() && self.full[i].0 <= x {
                count += self.full[i].1;
                i += 1;
            }
            if np == Some(at) && at >= x {
                let mut cover = count as f32;
                while j < self.partial.len() && self.partial[j].0 == at {
                    cover += self.partial[j].1;
                    j += 1;
                }
                let v = value(cover);
                if v > 0 {
                    out.run(row, at, 1, v);
                }
                x = at + 1;
            } else if np == Some(at) {
                // A partial pixel already passed by a run: skip it.
                while j < self.partial.len() && self.partial[j].0 == at {
                    j += 1;
                }
            }
        }
    }
}

/// Merges touching runs of the same value, drops overlaps a rounding step
/// could make, and counts what the layer covers.
struct Emitter<'s, S: RunSink + ?Sized> {
    sink: &'s mut S,
    pending: Option<(u32, u32, u32, u8)>,
    stats: LayerStats,
    /// End of the last emitted run, as (row, column).
    end: (u32, u32),
}

impl<'s, S: RunSink + ?Sized> Emitter<'s, S> {
    fn new(sink: &'s mut S) -> Self {
        Self {
            sink,
            pending: None,
            stats: LayerStats::default(),
            end: (0, 0),
        }
    }

    fn run(&mut self, y: u32, x: u32, len: u32, value: u8) {
        if len == 0 || value == 0 {
            return;
        }
        // Spans of one row arrive in order, but a rounded end can touch the
        // next start; trim so runs never overlap.
        let (mut x, mut len) = (x, len);
        if let Some((py, px, plen, pv)) = self.pending {
            if py == y {
                let pend = px + plen;
                if x < pend {
                    let cut = pend - x;
                    if cut >= len {
                        return;
                    }
                    x += cut;
                    len -= cut;
                }
                if x == pend && pv == value {
                    self.pending = Some((py, px, plen + len, pv));
                    return;
                }
            }
        }
        self.flush();
        self.pending = Some((y, x, len, value));
    }

    fn flush(&mut self) {
        if let Some((y, x, len, v)) = self.pending.take() {
            debug_assert!((y, x) >= self.end, "runs out of order");
            self.end = (y, x + len);
            self.sink.run(y, x, len, v);
            self.stats.lit += f64::from(len) * f64::from(v) / 255.0;
            self.stats.pixels += u64::from(len);
            let b = self.stats.bbox.get_or_insert([x, y, x + len, y + 1]);
            b[0] = b[0].min(x);
            b[1] = b[1].min(y);
            b[2] = b[2].max(x + len);
            b[3] = b[3].max(y + 1);
        }
    }

    fn finish(mut self) -> LayerStats {
        self.flush();
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Plate, Runs, SliceIndex};
    use super::*;
    use crate::mesh::Mesh;

    fn plate(w: u32, h: u32, pitch: f64) -> Plate {
        Plate {
            width_px: w,
            height_px: h,
            pixel_mm: [pitch, pitch],
            height_mm: 100.0,
            mirror_x: false,
            mirror_y: false,
        }
    }

    fn layer(mesh: &Mesh, plate: &Plate, z: f64, aa: u32) -> (Runs, LayerStats) {
        let index = SliceIndex::new(mesh);
        let mut edges = Vec::new();
        index.cutter().cut(z, plate, &mut edges);
        let mut runs = Runs::default();
        let stats = Rasterizer::new(aa).fill(&edges, plate.width_px, plate.height_px, &mut runs);
        (runs, stats)
    }

    #[test]
    fn a_square_fills_exactly_its_pixels() {
        // 2 x 2 mm at 0.1 mm per pixel: 20 x 20 pixels, centred on a 100 px plate.
        let mesh = Mesh::cuboid([-1.0, -1.0, 0.0], [1.0, 1.0, 1.0]);
        let p = plate(100, 100, 0.1);
        let (runs, stats) = layer(&mesh, &p, 0.5, 1);
        assert_eq!(stats.pixels, 400);
        assert_eq!(stats.bbox, Some([40, 40, 60, 60]));
        assert_eq!(runs.0.len(), 20);
        assert!(runs.0.iter().all(|r| r.1 == 40 && r.2 == 20 && r.3 == 255));
    }

    #[test]
    fn a_hole_stays_dark() {
        let mut mesh = Mesh::cuboid([-2.0, -2.0, 0.0], [2.0, 2.0, 1.0]);
        let mut hole = Mesh::cuboid([-1.0, -1.0, 0.0], [1.0, 1.0, 1.0]);
        hole.flip();
        mesh.append(&hole);
        let (runs, stats) = layer(&mesh, &plate(100, 100, 0.1), 0.5, 1);
        assert_eq!(stats.pixels, 40 * 40 - 20 * 20);
        assert_eq!(runs.at(50, 50), 0);
        assert_eq!(runs.at(31, 50), 255);
    }

    #[test]
    fn overlapping_shells_are_one_solid() {
        let mut mesh = Mesh::cuboid([-2.0, -1.0, 0.0], [1.0, 1.0, 1.0]);
        mesh.append(&Mesh::cuboid([-1.0, -1.0, 0.0], [2.0, 1.0, 1.0]));
        let (_, stats) = layer(&mesh, &plate(100, 100, 0.1), 0.5, 1);
        assert_eq!(stats.pixels, 40 * 20);
    }

    #[test]
    fn anti_aliasing_greys_a_half_covered_edge() {
        // Binary-exact numbers: X from 29.5 to 70.5 pixels at 0.125 mm.
        let mesh = Mesh::cuboid([-2.5625, -1.0, 0.0], [2.5625, 1.0, 1.0]);
        let (runs, stats) = layer(&mesh, &plate(100, 100, 0.125), 0.5, 4);
        assert_eq!(runs.at(29, 50), 128);
        assert_eq!(runs.at(30, 50), 255);
        assert_eq!(runs.at(70, 50), 128);
        assert_eq!(runs.at(71, 50), 0);
        assert!((stats.lit - 16.0 * 41.0).abs() < 0.5, "{}", stats.lit);
    }

    #[test]
    fn a_circle_covers_its_area() {
        let mesh = Mesh::cylinder([0.0, 0.0], 3.0, 0.0, 1.0, 256);
        for aa in [1, 4, 8] {
            let (_, stats) = layer(&mesh, &plate(200, 200, 0.05), 0.5, aa);
            let exact = std::f64::consts::PI * 9.0 / 0.0025;
            assert!(
                (stats.lit - exact).abs() / exact < 0.005,
                "aa {aa}: {} vs {exact}",
                stats.lit
            );
        }
    }

    #[test]
    fn non_square_pixels_scale_each_axis() {
        let mesh = Mesh::cuboid([-1.4, -1.9, 0.0], [1.4, 1.9, 1.0]);
        let p = Plate {
            pixel_mm: [0.014, 0.019],
            ..plate(1000, 1000, 1.0)
        };
        let (_, stats) = layer(&mesh, &p, 0.5, 1);
        assert_eq!(stats.bbox, Some([400, 400, 600, 600]));
    }

    #[test]
    fn a_model_off_the_plate_is_clipped() {
        let mesh = Mesh::cuboid([3.0, -1.0, 0.0], [8.0, 1.0, 1.0]);
        let (runs, stats) = layer(&mesh, &plate(100, 100, 0.1), 0.5, 4);
        assert_eq!(stats.bbox.unwrap()[2], 100);
        assert!(runs.0.iter().all(|r| r.1 + r.2 <= 100));
    }
}
