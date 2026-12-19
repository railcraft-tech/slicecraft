//! Regions to paint, in plate millimetres: bands, boxes, ellipsoids,
//! capsules, shapes drawn in a view (a polygon or a label picture), and
//! what a view sees. Each says how much of a triangle it covers
//! ([`Region::classify`]) and whether a point is inside it.

use std::sync::Arc;

use super::paint::{Coverage, Region};
use crate::geometry::{dot, length, sub, Bounds, Vec3};
use crate::view::{View, ViewFrame};

fn lo_hi(p: &[Vec3; 3], axis: Vec3) -> (f64, f64) {
    let d = p.map(|v| dot(v, axis));
    (d[0].min(d[1]).min(d[2]), d[0].max(d[1]).max(d[2]))
}

/// Points whose distance along `axis` is in `lo..hi` (a Z band is the axis
/// Z). The far end is open, so two bands that meet do not overlap.
#[derive(Debug, Clone, Copy)]
pub struct Slab {
    pub axis: Vec3,
    pub lo: f64,
    pub hi: f64,
}

impl Region for Slab {
    fn classify(&self, p: &[Vec3; 3]) -> Coverage {
        let (lo, hi) = lo_hi(p, self.axis);
        if hi < self.lo || lo >= self.hi {
            Coverage::Outside
        } else if lo >= self.lo && hi < self.hi {
            Coverage::Inside
        } else {
            Coverage::Partial
        }
    }

    fn contains(&self, p: Vec3, _: Vec3) -> bool {
        let d = dot(p, self.axis);
        d >= self.lo && d < self.hi
    }
}

/// An axis-aligned box, ends included.
#[derive(Debug, Clone, Copy)]
pub struct BoxRegion(pub Bounds);

#[allow(clippy::needless_range_loop)]
impl Region for BoxRegion {
    fn classify(&self, p: &[Vec3; 3]) -> Coverage {
        let b = &self.0;
        let mut all = true;
        for i in 0..3 {
            let lo = p[0][i].min(p[1][i]).min(p[2][i]);
            let hi = p[0][i].max(p[1][i]).max(p[2][i]);
            if hi < b.min[i] || lo > b.max[i] {
                return Coverage::Outside;
            }
            all &= lo >= b.min[i] && hi <= b.max[i];
        }
        if all {
            Coverage::Inside
        } else {
            Coverage::Partial
        }
    }

    fn contains(&self, p: Vec3, _: Vec3) -> bool {
        (0..3).all(|i| p[i] >= self.0.min[i] && p[i] <= self.0.max[i])
    }
}

/// An axis-aligned ellipsoid; a sphere has equal radii.
#[derive(Debug, Clone, Copy)]
pub struct Ellipsoid {
    pub centre: Vec3,
    pub radii: Vec3,
}

impl Ellipsoid {
    fn unit(&self, p: Vec3) -> Vec3 {
        [
            (p[0] - self.centre[0]) / self.radii[0],
            (p[1] - self.centre[1]) / self.radii[1],
            (p[2] - self.centre[2]) / self.radii[2],
        ]
    }
}

#[allow(clippy::needless_range_loop)]
impl Region for Ellipsoid {
    fn classify(&self, p: &[Vec3; 3]) -> Coverage {
        let q = p.map(|v| self.unit(v));
        if q.iter().all(|v| dot(*v, *v) <= 1.0) {
            return Coverage::Inside;
        }
        // The nearest point of the triangle's box to the centre.
        let mut d2 = 0.0;
        for i in 0..3 {
            let lo = q[0][i].min(q[1][i]).min(q[2][i]);
            let hi = q[0][i].max(q[1][i]).max(q[2][i]);
            let c = 0.0f64.clamp(lo, hi);
            d2 += c * c;
        }
        if d2 > 1.0 {
            Coverage::Outside
        } else {
            Coverage::Partial
        }
    }

    fn contains(&self, p: Vec3, _: Vec3) -> bool {
        let q = self.unit(p);
        dot(q, q) <= 1.0
    }
}

/// Points within `radius` of the segment `a`..`b`: a cylinder with rounded
/// ends.
#[derive(Debug, Clone, Copy)]
pub struct Capsule {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f64,
}

impl Capsule {
    fn distance(&self, p: Vec3) -> f64 {
        let ab = sub(self.b, self.a);
        let l2 = dot(ab, ab);
        let t = if l2 > 0.0 {
            (dot(sub(p, self.a), ab) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let c = [
            self.a[0] + ab[0] * t,
            self.a[1] + ab[1] * t,
            self.a[2] + ab[2] * t,
        ];
        length(sub(p, c))
    }
}

#[allow(clippy::needless_range_loop)]
impl Region for Capsule {
    fn classify(&self, p: &[Vec3; 3]) -> Coverage {
        if p.iter().all(|v| self.distance(*v) <= self.radius) {
            return Coverage::Inside;
        }
        for i in 0..3 {
            let lo = p[0][i].min(p[1][i]).min(p[2][i]);
            let hi = p[0][i].max(p[1][i]).max(p[2][i]);
            let clo = self.a[i].min(self.b[i]) - self.radius;
            let chi = self.a[i].max(self.b[i]) + self.radius;
            if hi < clo || lo > chi {
                return Coverage::Outside;
            }
        }
        // The triangle's bounding sphere misses the capsule.
        let c = [
            (p[0][0] + p[1][0] + p[2][0]) / 3.0,
            (p[0][1] + p[1][1] + p[2][1]) / 3.0,
            (p[0][2] + p[1][2] + p[2][2]) / 3.0,
        ];
        let r = p.iter().map(|v| length(sub(*v, c))).fold(0.0, f64::max);
        if self.distance(c) > self.radius + r {
            Coverage::Outside
        } else {
            Coverage::Partial
        }
    }

    fn contains(&self, p: Vec3, _: Vec3) -> bool {
        self.distance(p) <= self.radius
    }
}

/// Every region at once.
pub struct All(pub Vec<Box<dyn Region + Send>>);

impl Region for All {
    fn classify(&self, p: &[Vec3; 3]) -> Coverage {
        let mut all = true;
        for r in &self.0 {
            match r.classify(p) {
                Coverage::Outside => return Coverage::Outside,
                Coverage::Partial => all = false,
                Coverage::Inside => {}
            }
        }
        if all {
            Coverage::Inside
        } else {
            Coverage::Partial
        }
    }

    fn contains(&self, p: Vec3, normal: Vec3) -> bool {
        self.0.iter().all(|r| r.contains(p, normal))
    }
}

const OUT: u8 = 0;
const IN: u8 = 1;
const EDGE: u8 = 2;

/// A shape in a view's plane, as a grid of cells over (u, v): a polygon
/// (cells crossed by its outline are decided point by point) or one label
/// of a picture (each pixel is a cell). Points outside the grid are out.
#[derive(Debug, Clone)]
pub struct Mask2D {
    /// u, v of the grid's top-left corner.
    origin: [f64; 2],
    cell: f64,
    width: usize,
    height: usize,
    cells: Arc<Vec<u8>>,
    /// The cell value that is inside: `IN` for a polygon, the label for a
    /// picture.
    inside: u8,
    polygon: Option<Arc<Vec<[f64; 2]>>>,
}

impl Mask2D {
    /// A polygon in view millimetres (u, v), filled by the even-odd rule.
    /// `cell` is the grid size; cells crossed by an edge are exact.
    pub fn polygon(points: Vec<[f64; 2]>, max_cells: usize) -> Self {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &points {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6);
        let cell = (span / max_cells.max(1) as f64).max(1e-4);
        // One spare cell around, so the outline never touches the border.
        let width = ((hi[0] - lo[0]) / cell).ceil() as usize + 2;
        let height = ((hi[1] - lo[1]) / cell).ceil() as usize + 2;
        let origin = [lo[0] - cell, hi[1] + cell];
        let mut cells = vec![OUT; width * height];
        // Inside: scan each row through its cell centres.
        let n = points.len();
        let mut xs = Vec::new();
        for y in 0..height {
            let v = origin[1] - (y as f64 + 0.5) * cell;
            xs.clear();
            for i in 0..n {
                let (a, b) = (points[i], points[(i + 1) % n]);
                if (a[1] > v) != (b[1] > v) {
                    xs.push(a[0] + (v - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
                }
            }
            xs.sort_by(f64::total_cmp);
            for pair in xs.chunks_exact(2) {
                let x0 = ((pair[0] - origin[0]) / cell - 0.5).ceil().max(0.0) as usize;
                let x1 = ((pair[1] - origin[0]) / cell - 0.5).floor();
                if x1 < 0.0 {
                    continue;
                }
                for x in x0..=(x1 as usize).min(width - 1) {
                    cells[y * width + x] = IN;
                }
            }
        }
        // Edges: every cell an edge passes through, and its neighbours.
        for i in 0..n {
            let (a, b) = (points[i], points[(i + 1) % n]);
            let steps =
                ((length([b[0] - a[0], b[1] - a[1], 0.0]) / cell) * 4.0).ceil() as usize + 1;
            for k in 0..=steps {
                let t = k as f64 / steps as f64;
                let u = a[0] + (b[0] - a[0]) * t;
                let v = a[1] + (b[1] - a[1]) * t;
                let cx = ((u - origin[0]) / cell).floor() as isize;
                let cy = ((origin[1] - v) / cell).floor() as isize;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (x, y) = (cx + dx, cy + dy);
                        if x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height {
                            cells[y as usize * width + x as usize] = EDGE;
                        }
                    }
                }
            }
        }
        Self {
            origin,
            cell,
            width,
            height,
            cells: Arc::new(cells),
            inside: IN,
            polygon: Some(Arc::new(points)),
        }
    }

    /// The pixels of a picture in `frame` whose label is `label`.
    pub fn labels(frame: &ViewFrame, labels: Arc<Vec<u8>>, label: u8) -> Self {
        Self {
            origin: frame.origin,
            cell: frame.mm_per_px,
            width: frame.width as usize,
            height: frame.height as usize,
            cells: labels,
            inside: label,
            polygon: None,
        }
    }

    fn cell_of(&self, u: f64, v: f64) -> Option<usize> {
        let x = ((u - self.origin[0]) / self.cell).floor();
        let y = ((self.origin[1] - v) / self.cell).floor();
        if x < 0.0 || y < 0.0 || x >= self.width as f64 || y >= self.height as f64 {
            return None;
        }
        Some(y as usize * self.width + x as usize)
    }

    /// Whether view point (u, v) is inside.
    pub fn contains_uv(&self, u: f64, v: f64) -> bool {
        let Some(i) = self.cell_of(u, v) else {
            return false;
        };
        match &self.polygon {
            None => self.cells[i] == self.inside,
            Some(poly) => match self.cells[i] {
                IN => true,
                OUT => false,
                _ => even_odd(poly, u, v),
            },
        }
    }

    /// How much of a view-plane triangle with these corners is inside.
    pub fn classify_uv(&self, q: &[[f64; 2]; 3]) -> Coverage {
        let lo = [
            q[0][0].min(q[1][0]).min(q[2][0]),
            q[0][1].min(q[1][1]).min(q[2][1]),
        ];
        let hi = [
            q[0][0].max(q[1][0]).max(q[2][0]),
            q[0][1].max(q[1][1]).max(q[2][1]),
        ];
        let x0 = ((lo[0] - self.origin[0]) / self.cell).floor();
        let x1 = ((hi[0] - self.origin[0]) / self.cell).floor();
        let y0 = ((self.origin[1] - hi[1]) / self.cell).floor();
        let y1 = ((self.origin[1] - lo[1]) / self.cell).floor();
        let (w, h) = (self.width as f64, self.height as f64);
        if x1 < 0.0 || y1 < 0.0 || x0 >= w || y0 >= h {
            return Coverage::Outside;
        }
        let mut seen_in = false;
        let mut seen_out = x0 < 0.0 || y0 < 0.0 || x1 >= w || y1 >= h;
        let (cx0, cx1) = (x0.max(0.0) as usize, (x1.min(w - 1.0)) as usize);
        let (cy0, cy1) = (y0.max(0.0) as usize, (y1.min(h - 1.0)) as usize);
        for y in cy0..=cy1 {
            for x in cx0..=cx1 {
                let c = self.cells[y * self.width + x];
                if self.polygon.is_some() && c == EDGE {
                    return Coverage::Partial;
                }
                if c == self.inside {
                    seen_in = true;
                } else {
                    seen_out = true;
                }
                if seen_in && seen_out {
                    return Coverage::Partial;
                }
            }
        }
        if seen_in {
            Coverage::Inside
        } else {
            Coverage::Outside
        }
    }
}

fn even_odd(poly: &[[f64; 2]], u: f64, v: f64) -> bool {
    let n = poly.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > v) != (b[1] > v) {
            let x = a[0] + (v - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if u < x {
                inside = !inside;
            }
        }
    }
    inside
}

/// A 2D shape in a view, through every depth: points whose (u, v) is in
/// the mask.
pub struct Prism {
    pub view: View,
    pub mask: Mask2D,
}

impl Region for Prism {
    fn classify(&self, p: &[Vec3; 3]) -> Coverage {
        let q = p.map(|v| {
            let w = self.view.project(v);
            [w[0], w[1]]
        });
        self.mask.classify_uv(&q)
    }

    fn contains(&self, p: Vec3, _: Vec3) -> bool {
        let w = self.view.project(p);
        self.mask.contains_uv(w[0], w[1])
    }
}

/// The nearest surface a view sees, as the greatest w per cell.
#[derive(Debug, Clone)]
pub struct DepthMap {
    pub frame: ViewFrame,
    depth: Vec<f32>,
}

impl DepthMap {
    /// Draw `meshes` (triangle corner lists in plate coordinates) seen from
    /// `view`, at a cell of `extent / max_cells` (not below `min_cell`),
    /// over `bounds`. Rows are shared between `threads` threads.
    pub fn render(
        view: View,
        bounds: &Bounds,
        meshes: &[(&[Vec3], &[[u32; 3]])],
        max_cells: u32,
        min_cell: f64,
        threads: usize,
    ) -> Self {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for x in [bounds.min[0], bounds.max[0]] {
            for y in [bounds.min[1], bounds.max[1]] {
                for z in [bounds.min[2], bounds.max[2]] {
                    let w = view.project([x, y, z]);
                    for i in 0..2 {
                        lo[i] = lo[i].min(w[i]);
                        hi[i] = hi[i].max(w[i]);
                    }
                }
            }
        }
        let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6);
        let cell = (span / f64::from(max_cells.max(1))).max(min_cell);
        let width = ((hi[0] - lo[0]) / cell).ceil() as u32 + 3;
        let height = ((hi[1] - lo[1]) / cell).ceil() as u32 + 3;
        let frame = ViewFrame {
            view,
            origin: [lo[0] - cell, hi[1] + cell],
            mm_per_px: cell,
            width,
            height,
        };
        // Vertices in picture coordinates, once.
        let projected: Vec<Vec<[f32; 3]>> = meshes
            .iter()
            .map(|(vertices, _)| {
                vertices
                    .iter()
                    .map(|v| {
                        let w = view.project(*v);
                        let [x, y] = frame.to_pixel(w[0], w[1]);
                        [x as f32, y as f32, w[2] as f32]
                    })
                    .collect()
            })
            .collect();
        let (w, h) = (width as usize, height as usize);
        let mut depth = vec![f32::NEG_INFINITY; w * h];
        let threads = threads.clamp(1, 64);
        let band = h.div_ceil(threads);
        std::thread::scope(|scope| {
            for (k, rows) in depth.chunks_mut(band * w).enumerate() {
                let projected = &projected;
                scope.spawn(move || {
                    let y0 = k * band;
                    let y1 = y0 + rows.len() / w;
                    for ((_, triangles), points) in meshes.iter().zip(projected) {
                        for tri in triangles.iter() {
                            let p = tri.map(|i| points[i as usize]);
                            fill(&p, w, y0, y1, rows);
                        }
                        // Vertices too, so triangles smaller than a cell leave no hole.
                        for p in points {
                            let (x, y) = (p[0].floor(), p[1].floor());
                            if x >= 0.0 && (x as usize) < w && y >= y0 as f32 && y < y1 as f32 {
                                let i = (y as usize - y0) * w + x as usize;
                                rows[i] = rows[i].max(p[2]);
                            }
                        }
                    }
                });
            }
        });
        Self { frame, depth }
    }

    /// The nearest w the view sees at view point (u, v).
    pub fn at(&self, u: f64, v: f64) -> Option<f32> {
        let [x, y] = self.frame.to_pixel(u, v);
        if x < 0.0
            || y < 0.0
            || x >= f64::from(self.frame.width)
            || y >= f64::from(self.frame.height)
        {
            return None;
        }
        let d = self.depth[y as usize * self.frame.width as usize + x as usize];
        d.is_finite().then_some(d)
    }
}

fn fill(p: &[[f32; 3]; 3], width: usize, y0: usize, y1: usize, rows: &mut [f32]) {
    let min_y = p[0][1].min(p[1][1]).min(p[2][1]).floor().max(y0 as f32);
    let max_y = p[0][1]
        .max(p[1][1])
        .max(p[2][1])
        .ceil()
        .min(y1 as f32 - 1.0);
    if min_y > max_y {
        return;
    }
    let min_x = p[0][0].min(p[1][0]).min(p[2][0]).floor().max(0.0);
    let max_x = p[0][0]
        .max(p[1][0])
        .max(p[2][0])
        .ceil()
        .min(width as f32 - 1.0);
    if min_x > max_x {
        return;
    }
    let area =
        (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
    if area.abs() < 1e-12 {
        return;
    }
    for y in min_y as usize..=max_y as usize {
        let py = y as f32 + 0.5;
        for x in min_x as usize..=max_x as usize {
            let px = x as f32 + 0.5;
            let w0 = ((p[1][0] - px) * (p[2][1] - py) - (p[2][0] - px) * (p[1][1] - py)) / area;
            let w1 = ((p[2][0] - px) * (p[0][1] - py) - (p[0][0] - px) * (p[2][1] - py)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1e-6 || w1 < -1e-6 || w2 < -1e-6 {
                continue;
            }
            let z = w0 * p[0][2] + w1 * p[1][2] + w2 * p[2][2];
            let i = (y - y0) * width + x;
            if z > rows[i] {
                rows[i] = z;
            }
        }
    }
}

/// What a view sees: a point is visible when nothing in the depth map is
/// nearer than it by more than a tolerance that grows with the surface's
/// slope to the view.
pub struct Visible {
    pub depth: Arc<DepthMap>,
}

impl Visible {
    fn sees(&self, p: Vec3, normal: Vec3) -> bool {
        let view = self.depth.frame.view;
        let w = view.project(p);
        let Some(front) = self.depth.at(w[0], w[1]) else {
            return true;
        };
        let (_, _, toward) = view.axes();
        let c = dot(normal, toward).abs().max(0.05);
        let slope = (1.0 - c * c).sqrt() / c;
        let cell = self.depth.frame.mm_per_px;
        let bias = (0.02 + cell * (1.5 + 1.5 * slope)).min(0.05 + 8.0 * cell);
        w[2] >= f64::from(front) - bias
    }
}

impl Region for Visible {
    fn classify(&self, p: &[Vec3; 3]) -> Coverage {
        let n = crate::geometry::cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let l = length(n);
        let n = if l > 0.0 {
            [n[0] / l, n[1] / l, n[2] / l]
        } else {
            [0.0, 0.0, 1.0]
        };
        let c = [
            (p[0][0] + p[1][0] + p[2][0]) / 3.0,
            (p[0][1] + p[1][1] + p[2][1]) / 3.0,
            (p[0][2] + p[1][2] + p[2][2]) / 3.0,
        ];
        let seen = [p[0], p[1], p[2], c].map(|q| self.sees(q, n));
        if seen.iter().all(|s| *s) {
            Coverage::Inside
        } else if seen.iter().any(|s| *s) {
            Coverage::Partial
        } else {
            Coverage::Outside
        }
    }

    fn contains(&self, p: Vec3, normal: Vec3) -> bool {
        self.sees(p, normal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: Vec3 = [0.0, 0.0, 1.0];

    #[test]
    fn a_polygon_mask_is_exact_on_its_outline() {
        // An L shape.
        let m = Mask2D::polygon(
            vec![
                [0.0, 0.0],
                [10.0, 0.0],
                [10.0, 4.0],
                [4.0, 4.0],
                [4.0, 10.0],
                [0.0, 10.0],
            ],
            64,
        );
        assert!(m.contains_uv(2.0, 8.0));
        assert!(m.contains_uv(8.0, 2.0));
        assert!(!m.contains_uv(8.0, 8.0));
        assert!(m.contains_uv(3.999, 9.0));
        assert!(!m.contains_uv(4.001, 9.0));
        assert_eq!(
            m.classify_uv(&[[1.0, 1.0], [2.0, 1.0], [1.0, 2.0]]),
            Coverage::Inside
        );
        assert_eq!(
            m.classify_uv(&[[7.0, 7.0], [8.0, 7.0], [7.0, 8.0]]),
            Coverage::Outside
        );
        assert_eq!(
            m.classify_uv(&[[3.0, 8.0], [6.0, 8.0], [3.0, 9.0]]),
            Coverage::Partial
        );
        assert_eq!(
            m.classify_uv(&[[20.0, 20.0], [21.0, 20.0], [20.0, 21.0]]),
            Coverage::Outside
        );
    }

    #[test]
    fn a_prism_seen_from_the_front_is_x_and_z() {
        let prism = Prism {
            view: View::Front,
            mask: Mask2D::polygon(vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]], 32),
        };
        assert!(prism.contains([5.0, 1000.0, 5.0], N));
        assert!(!prism.contains([5.0, 0.0, 15.0], N));
    }

    #[test]
    fn solids_classify_triangles() {
        let s = Ellipsoid {
            centre: [0.0; 3],
            radii: [2.0; 3],
        };
        let small = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 0.5, 0.0]];
        let far = [[5.0, 5.0, 5.0], [6.0, 5.0, 5.0], [5.0, 6.0, 5.0]];
        let across = [[0.0, 0.0, 0.0], [5.0, 0.0, 0.0], [0.0, 5.0, 0.0]];
        assert_eq!(s.classify(&small), Coverage::Inside);
        assert_eq!(s.classify(&far), Coverage::Outside);
        assert_eq!(s.classify(&across), Coverage::Partial);
        let c = Capsule {
            a: [0.0; 3],
            b: [10.0, 0.0, 0.0],
            radius: 1.0,
        };
        assert!(c.contains([5.0, 0.9, 0.0], N));
        assert!(!c.contains([5.0, 1.1, 0.0], N));
        assert!(c.contains([10.5, 0.0, 0.0], N));
        assert_eq!(c.classify(&far), Coverage::Outside);
    }

    #[test]
    fn the_front_view_sees_the_near_face_only() {
        // Two squares one behind the other, seen from the front (-Y).
        let v = vec![
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 0.0, 10.0],
            [0.0, 0.0, 10.0],
            [0.0, 5.0, 0.0],
            [10.0, 5.0, 0.0],
            [10.0, 5.0, 10.0],
            [0.0, 5.0, 10.0],
        ];
        let t = vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
        let mut b = Bounds::EMPTY;
        for p in &v {
            b.add(*p);
        }
        let depth = DepthMap::render(View::Front, &b, &[(&v, &t)], 256, 0.01, 4);
        let vis = Visible {
            depth: Arc::new(depth),
        };
        let toward = [0.0, -1.0, 0.0];
        assert!(vis.contains([5.0, 0.0, 5.0], toward));
        assert!(!vis.contains([5.0, 5.0, 5.0], toward));
        assert_eq!(
            vis.classify(&[[1.0, 5.0, 1.0], [2.0, 5.0, 1.0], [1.0, 5.0, 2.0]]),
            Coverage::Outside
        );
    }
}
