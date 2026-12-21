//! Islands: lit regions of a layer with nothing lit under them in the layer
//! below. Each starts in mid-air and needs a support.
//!
//! A layer is its runs; regions are runs joined across rows (touching
//! diagonally counts) with union-find, so no layer bitmap is built.

use super::RunSink;

/// Lit pixels `x0..x1` of row `y`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub y: u32,
    pub x0: u32,
    pub x1: u32,
}

/// A sink that keeps a layer's lit pixels as runs, joining neighbours of
/// different grey levels.
#[derive(Debug, Default, Clone)]
pub struct LayerRuns(pub Vec<Run>);

impl RunSink for LayerRuns {
    fn run(&mut self, y: u32, x: u32, len: u32, value: u8) {
        if value == 0 || len == 0 {
            return;
        }
        if let Some(last) = self.0.last_mut() {
            if last.y == y && last.x1 == x {
                last.x1 += len;
                return;
            }
        }
        self.0.push(Run {
            y,
            x0: x,
            x1: x + len,
        });
    }
}

/// One connected region of a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    /// Lit pixels.
    pub pixels: u64,
    /// Mean column and row.
    pub centre: (f64, f64),
    /// A pixel inside: the middle of the region's longest run.
    pub inside: (u32, u32),
    /// Columns and rows it spans, `[x0, y0, x1, y1]`, ends included.
    pub bounds: [u32; 4],
}

/// Where each row's runs start in `runs` (sorted by row, then column).
fn row_starts(runs: &[Run]) -> Vec<(u32, usize, usize)> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < runs.len() {
        let y = runs[i].y;
        let start = i;
        while i < runs.len() && runs[i].y == y {
            i += 1;
        }
        rows.push((y, start, i));
    }
    rows
}

fn find(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        parent[x as usize] = parent[parent[x as usize] as usize];
        x = parent[x as usize];
    }
    x
}

/// The regions of a layer: a region number per run, and each region.
pub fn regions(runs: &[Run]) -> (Vec<u32>, Vec<Region>) {
    let mut parent: Vec<u32> = (0..runs.len() as u32).collect();
    let rows = row_starts(runs);
    for pair in rows.windows(2) {
        let (ya, a0, a1) = pair[0];
        let (yb, b0, b1) = pair[1];
        if yb != ya + 1 {
            continue;
        }
        // Two pointers over the two rows; diagonal neighbours touch.
        let (mut i, mut j) = (a0, b0);
        while i < a1 && j < b1 {
            let (a, b) = (runs[i], runs[j]);
            if a.x0 <= b.x1 && b.x0 <= a.x1 {
                let (ra, rb) = (find(&mut parent, i as u32), find(&mut parent, j as u32));
                if ra != rb {
                    parent[ra as usize] = rb;
                }
            }
            if a.x1 < b.x1 {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let mut number = vec![u32::MAX; runs.len()];
    let mut out: Vec<Region> = Vec::new();
    let mut sums: Vec<(f64, f64, u32)> = Vec::new();
    let mut labels = Vec::with_capacity(runs.len());
    for (k, r) in runs.iter().enumerate() {
        let root = find(&mut parent, k as u32) as usize;
        if number[root] == u32::MAX {
            number[root] = out.len() as u32;
            out.push(Region {
                pixels: 0,
                centre: (0.0, 0.0),
                inside: (r.x0, r.y),
                bounds: [r.x0, r.y, r.x1 - 1, r.y],
            });
            sums.push((0.0, 0.0, 0));
        }
        let n = number[root] as usize;
        labels.push(n as u32);
        let len = u64::from(r.x1 - r.x0);
        let g = &mut out[n];
        g.pixels += len;
        let s = &mut sums[n];
        s.0 += (f64::from(r.x0) + f64::from(r.x1 - 1)) / 2.0 * len as f64;
        s.1 += f64::from(r.y) * len as f64;
        if r.x1 - r.x0 > s.2 {
            s.2 = r.x1 - r.x0;
            g.inside = ((r.x0 + r.x1) / 2, r.y);
        }
        g.bounds = [
            g.bounds[0].min(r.x0),
            g.bounds[1].min(r.y),
            g.bounds[2].max(r.x1 - 1),
            g.bounds[3].max(r.y),
        ];
    }
    for (g, s) in out.iter_mut().zip(&sums) {
        g.centre = (s.0 / g.pixels as f64, s.1 / g.pixels as f64);
    }
    (labels, out)
}

/// Which regions of `current` (numbered by `labels`) rest on which regions
/// of `below` (numbered by `below_labels`): a pixel over a lit pixel below
/// or next to one (diagonals count: resin cured beside cured resin holds).
/// Pairs `(current, below)`, each once.
pub fn links(
    below: &[Run],
    below_labels: &[u32],
    current: &[Run],
    labels: &[u32],
) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let below_rows = row_starts(below);
    let mut k = 0;
    for (y, c0, c1) in row_starts(current) {
        while k < below_rows.len() && below_rows[k].0 + 1 < y {
            k += 1;
        }
        let mut m = k;
        while m < below_rows.len() && below_rows[m].0 <= y + 1 {
            let (_, b0, b1) = below_rows[m];
            let (mut i, mut j) = (c0, b0);
            while i < c1 && j < b1 {
                let (c, b) = (current[i], below[j]);
                if c.x0 <= b.x1 && b.x0 <= c.x1 {
                    out.push((labels[i], below_labels[j]));
                }
                if c.x1 < b.x1 {
                    i += 1;
                } else {
                    j += 1;
                }
            }
            m += 1;
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The dark pixels of a `width` x `height` layer as runs: every row's gaps
/// between `runs` (sorted by row, then column), rows with nothing lit
/// whole. Their regions are the empty space of the layer.
pub fn gaps(runs: &[Run], width: u32, height: u32) -> Vec<Run> {
    let mut out = Vec::with_capacity(runs.len() + height as usize);
    let mut i = 0;
    for y in 0..height {
        let mut x = 0;
        while i < runs.len() && runs[i].y < y {
            i += 1;
        }
        while i < runs.len() && runs[i].y == y {
            let r = runs[i];
            if r.x0 > x {
                out.push(Run { y, x0: x, x1: r.x0 });
            }
            x = x.max(r.x1);
            i += 1;
        }
        if x < width {
            out.push(Run {
                y,
                x0: x,
                x1: width,
            });
        }
    }
    out
}

/// Whether `region` reaches the edge of a `width` x `height` layer.
pub fn at_edge(region: &Region, width: u32, height: u32) -> bool {
    let [x0, y0, x1, y1] = region.bounds;
    x0 == 0 || y0 == 0 || x1 + 1 >= width || y1 + 1 >= height
}

/// Which regions of `current` rest on nothing in `below`.
pub fn unsupported(below: &[Run], current: &[Run], labels: &[u32], count: usize) -> Vec<bool> {
    let below_labels = vec![0; below.len()];
    let mut free = vec![true; count];
    for (c, _) in links(below, &below_labels, current, labels) {
        free[c as usize] = false;
    }
    free
}

/// Pixels spread over region `region`: run middles at least `apart`
/// pixels from each other, the region's inside pixel first.
pub fn samples(
    runs: &[Run],
    labels: &[u32],
    region: &Region,
    index: u32,
    apart: f64,
) -> Vec<(u32, u32)> {
    let mut out = vec![region.inside];
    for (r, l) in runs.iter().zip(labels) {
        if *l != index {
            continue;
        }
        let p = ((r.x0 + r.x1) / 2, r.y);
        let far = out.iter().all(|q| {
            let (dx, dy) = (
                f64::from(p.0) - f64::from(q.0),
                f64::from(p.1) - f64::from(q.1),
            );
            (dx * dx + dy * dy).sqrt() >= apart
        });
        if far {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(rows: &[&str]) -> Vec<Run> {
        let mut sink = LayerRuns::default();
        for (y, row) in rows.iter().enumerate() {
            for (x, c) in row.chars().enumerate() {
                if c == '#' {
                    sink.run(y as u32, x as u32, 1, 255);
                }
            }
        }
        sink.0
    }

    #[test]
    fn regions_join_across_rows_and_diagonals() {
        let runs = layer(&["##...#", ".#...#", "..#...", "......", "####.."]);
        let (labels, regions) = regions(&runs);
        assert_eq!(regions.len(), 3, "{regions:?}");
        assert_eq!(labels.len(), runs.len());
        let big = regions
            .iter()
            .find(|r| r.pixels == 4 && r.bounds[1] == 0)
            .unwrap();
        assert_eq!(big.bounds, [0, 0, 2, 2]);
        let bar = regions.iter().find(|r| r.bounds[1] == 4).unwrap();
        assert_eq!(bar.centre, (1.5, 4.0));
    }

    #[test]
    fn a_region_over_nothing_is_an_island() {
        let below = layer(&["##....", "##....", "......"]);
        let current = layer(&["..#...", "....##", "....##"]);
        let (labels, regions) = regions(&current);
        let free = unsupported(&below, &current, &labels, regions.len());
        let island: Vec<_> = regions.iter().zip(&free).filter(|(_, f)| **f).collect();
        assert_eq!(island.len(), 1);
        assert_eq!(island[0].0.pixels, 4);
    }

    #[test]
    fn gaps_are_the_dark_pixels_and_a_ring_holds_one_away_from_the_edge() {
        let ring = layer(&["......", ".####.", ".#..#.", ".####.", "......"]);
        let dark = gaps(&ring, 6, 5);
        let lit: u32 = ring.iter().map(|r| r.x1 - r.x0).sum();
        let empty: u32 = dark.iter().map(|r| r.x1 - r.x0).sum();
        assert_eq!(lit + empty, 30);
        let (_, regions) = regions(&dark);
        // Diagonal neighbours join: the hole touches the outside only
        // through the ring's corners, which are lit, so it stays apart.
        assert_eq!(regions.len(), 2, "{regions:?}");
        let inner: Vec<_> = regions.iter().filter(|r| !at_edge(r, 6, 5)).collect();
        assert_eq!(inner.len(), 1);
        assert_eq!(inner[0].pixels, 2);
        assert_eq!(gaps(&[], 3, 2).len(), 2);
    }
}
