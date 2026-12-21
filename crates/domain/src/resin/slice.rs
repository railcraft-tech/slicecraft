//! Cutting a mesh into oriented edges at one height.

use crate::geometry::{widen, Vec3};
use crate::mesh::Mesh;

use super::Plate;

/// One edge of a layer's outline in pixel coordinates (column, row).
///
/// The direction matters: walking from `a` to `b`, the solid is on the left
/// in model space, so outer outlines run counter-clockwise there. In image
/// space, where rows grow downward, they run clockwise; the rasteriser only
/// needs each edge's winding sign, which the direction gives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub a: (f64, f64),
    pub b: (f64, f64),
}

/// Triangles sorted by their lowest Z, so a forward sweep over layers sees
/// each triangle enter and leave once.
pub struct SliceIndex<'m> {
    mesh: &'m Mesh,
    /// Triangle indices by increasing `zmin`.
    order: Vec<u32>,
    zmin: Vec<f32>,
    zmax: Vec<f32>,
}

impl<'m> SliceIndex<'m> {
    pub fn new(mesh: &'m Mesh) -> Self {
        let n = mesh.triangles.len();
        let mut zmin = Vec::with_capacity(n);
        let mut zmax = Vec::with_capacity(n);
        for tri in &mesh.triangles {
            let z = tri.map(|i| mesh.vertices[i as usize][2]);
            zmin.push(z[0].min(z[1]).min(z[2]));
            zmax.push(z[0].max(z[1]).max(z[2]));
        }
        let mut order: Vec<u32> = (0..n as u32).collect();
        order.sort_unstable_by(|a, b| zmin[*a as usize].total_cmp(&zmin[*b as usize]));
        Self {
            mesh,
            order,
            zmin,
            zmax,
        }
    }

    /// A cutter that starts below everything. Each worker of a parallel
    /// slice holds its own.
    pub fn cutter(&self) -> Cutter<'_, 'm> {
        Cutter {
            index: self,
            next: 0,
            active: Vec::new(),
            z: f64::NEG_INFINITY,
        }
    }
}

/// Moves up through the mesh, keeping the triangles that span the current Z.
pub struct Cutter<'i, 'm> {
    index: &'i SliceIndex<'m>,
    /// First triangle in `order` not yet taken in.
    next: usize,
    active: Vec<u32>,
    z: f64,
}

impl<'m> Cutter<'_, 'm> {
    /// Move up to `z` and return the triangles that span it. Heights must
    /// not decrease between calls. This is the only sequential step of a
    /// slice; [`cut_triangles`] on the result can run on any thread.
    pub fn advance(&mut self, z: f64) -> &[u32] {
        assert!(z >= self.z, "cutter heights must not decrease");
        self.z = z;
        let index = self.index;
        let zf = z as f32;
        while self.next < index.order.len() && index.zmin[index.order[self.next] as usize] <= zf {
            self.active.push(index.order[self.next]);
            self.next += 1;
        }
        self.active.retain(|&t| index.zmax[t as usize] >= zf);
        &self.active
    }

    /// [`Self::advance`], then [`cut_triangles`].
    pub fn cut(&mut self, z: f64, plate: &Plate, out: &mut Vec<Edge>) {
        let mesh = self.index.mesh;
        let active = self.advance(z);
        cut_triangles(mesh, active, z, plate, out);
    }
}

/// Append to `out` the edges where the plane at `z` cuts `triangles`.
pub fn cut_triangles(mesh: &Mesh, triangles: &[u32], z: f64, plate: &Plate, out: &mut Vec<Edge>) {
    let start = out.len();
    for &t in triangles {
        let tri = mesh.triangles[t as usize];
        let p = tri.map(|i| widen(mesh.vertices[i as usize]));
        if let Some(edge) = cut_triangle(p, z) {
            let (ax, ay) = plate.to_px(edge.0[0], edge.0[1]);
            let (bx, by) = plate.to_px(edge.1[0], edge.1[1]);
            out.push(Edge {
                a: (ax, ay),
                b: (bx, by),
            });
        }
    }
    if plate.mirror_x != plate.mirror_y {
        // One mirror turns the winding; turn it back.
        for e in &mut out[start..] {
            std::mem::swap(&mut e.a, &mut e.b);
        }
    }
}

/// The segment where the plane `z` crosses a triangle, oriented so the solid
/// is on its left (seen from +Z). Vertices exactly on the plane count as
/// above it, so a shared vertex is never cut twice.
fn cut_triangle(p: [Vec3; 3], z: f64) -> Option<(Vec3, Vec3)> {
    let above = p.map(|v| v[2] >= z);
    let count = above.iter().filter(|a| **a).count();
    if count == 0 || count == 3 {
        return None;
    }
    // The lone vertex: the one on the other side from the remaining two.
    let lone =
        (0..3).find(|&i| above[i] != above[(i + 1) % 3] && above[i] != above[(i + 2) % 3])?;
    let a = p[lone];
    let b = p[(lone + 1) % 3];
    let c = p[(lone + 2) % 3];
    // Always from the lower end of the edge (then by X, Y): the two
    // triangles that share an edge get bit-identical points, so the
    // rasteriser's half-open rows count a row through their joint exactly
    // once. Interpolated from opposite ends, the points can differ in the
    // last bit, and a row through the joint is missed by both edges or hit
    // by both, which turns its filling inside out.
    let at = |u: Vec3, v: Vec3| -> Vec3 {
        let (u, v) = if (u[2], u[0], u[1]) <= (v[2], v[0], v[1]) {
            (u, v)
        } else {
            (v, u)
        };
        let t = (z - u[2]) / (v[2] - u[2]);
        [u[0] + (v[0] - u[0]) * t, u[1] + (v[1] - u[1]) * t, z]
    };
    let pab = at(a, b);
    let pac = at(a, c);
    // a, b, c run counter-clockwise seen from outside. With the lone vertex
    // above the plane, walking from the ab cut to the ac cut keeps the solid
    // on the left; with it below, the walk goes the other way.
    if above[lone] {
        Some((pab, pac))
    } else {
        Some((pac, pab))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangles_sharing_an_edge_cut_it_at_the_same_point() {
        // A box's side faces are split along a diagonal; cut where the
        // diagonal crosses a pixel row's centre, every row must be filled
        // the same way.
        let mesh = Mesh::cuboid([0.0, 0.0, 0.0], [10.0, 10.0, 10.0]);
        let index = SliceIndex::new(&mesh);
        let mut cutter = index.cutter();
        let z = 5.95;
        let active = cutter.advance(z).to_vec();
        let mut edges = Vec::new();
        for t in &active {
            let tri = mesh.triangles[*t as usize];
            let p = tri.map(|i| widen(mesh.vertices[i as usize]));
            if let Some(e) = cut_triangle(p, z) {
                edges.push(e);
            }
        }
        // Every cut end meets another exactly: a closed loop.
        for (k, e) in edges.iter().enumerate() {
            assert!(
                edges.iter().enumerate().any(|(j, f)| j != k && f.0 == e.1),
                "{e:?} has no edge starting where it ends: {edges:?}"
            );
        }
    }

    #[test]
    fn a_cube_cut_in_the_middle_gives_a_counter_clockwise_square() {
        let mesh = Mesh::cuboid([-1.0, -1.0, 0.0], [1.0, 1.0, 2.0]);
        let index = SliceIndex::new(&mesh);
        let plate = Plate {
            width_px: 100,
            height_px: 100,
            pixel_mm: [0.1, 0.1],
            height_mm: 10.0,
            mirror_x: false,
            mirror_y: false,
        };
        let mut edges = Vec::new();
        index.cutter().cut(1.0, &plate, &mut edges);
        assert_eq!(edges.len(), 8, "two triangles per side");
        // Signed area in model orientation: image rows are flipped, so the
        // image-space shoelace is negative for a CCW model outline.
        let area: f64 = edges
            .iter()
            .map(|e| e.a.0 * e.b.1 - e.b.0 * e.a.1)
            .sum::<f64>()
            / 2.0;
        assert!((area + 400.0).abs() < 1e-6, "area {area}");
    }

    #[test]
    fn nothing_is_cut_outside_the_mesh() {
        let mesh = Mesh::cuboid([0.0; 3], [1.0; 3]);
        let index = SliceIndex::new(&mesh);
        let plate = Plate {
            width_px: 10,
            height_px: 10,
            pixel_mm: [1.0, 1.0],
            height_mm: 10.0,
            mirror_x: false,
            mirror_y: false,
        };
        let mut c = index.cutter();
        let mut edges = Vec::new();
        c.cut(-0.5, &plate, &mut edges);
        c.cut(1.5, &plate, &mut edges);
        assert!(edges.is_empty());
    }
}
