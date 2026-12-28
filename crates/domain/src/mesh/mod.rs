//! Indexed triangle meshes.
//!
//! Vertices are `f32` millimetres and triangles are `u32` indices, the same
//! precision 3MF and STL store, so a 10-million-triangle model fits in about
//! 240 MB instead of the 700 MB a soup of `f64` points would take.

mod builder;
mod stats;
pub mod topology;

pub use builder::MeshBuilder;
pub use stats::{MeshStats, Topology};

use serde::{Deserialize, Serialize};

use crate::geometry::{cross, dot, sub, widen, Bounds, Transform, Vec3};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mesh {
    pub vertices: Vec<[f32; 3]>,
    /// Counter-clockwise seen from outside, as 3MF requires.
    pub triangles: Vec<[u32; 3]>,
}

impl Mesh {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    pub fn corners(&self, t: usize) -> [Vec3; 3] {
        self.triangles[t].map(|i| widen(self.vertices[i as usize]))
    }

    pub fn bounds(&self) -> Bounds {
        let mut b = Bounds::EMPTY;
        for v in &self.vertices {
            b.add(widen(*v));
        }
        b
    }

    /// Enclosed volume in mm³. Negative when the triangles face inward.
    pub fn signed_volume(&self) -> f64 {
        let mut v = 0.0;
        for t in 0..self.triangles.len() {
            let [a, b, c] = self.corners(t);
            v += dot(a, cross(b, c));
        }
        v / 6.0
    }

    pub fn surface_area(&self) -> f64 {
        (0..self.triangles.len())
            .map(|t| {
                let [a, b, c] = self.corners(t);
                crate::geometry::length(cross(sub(b, a), sub(c, a))) / 2.0
            })
            .sum()
    }

    /// Apply `t` to every vertex. A mirroring transform flips the winding
    /// back, so the triangles still face outward.
    pub fn transform(&mut self, t: &Transform) {
        if t.is_identity() {
            return;
        }
        for v in &mut self.vertices {
            let p = t.apply(widen(*v));
            *v = [p[0] as f32, p[1] as f32, p[2] as f32];
        }
        if t.determinant() < 0.0 {
            self.flip();
        }
    }

    pub fn translate(&mut self, d: Vec3) {
        self.transform(&Transform::translation(d));
    }

    /// Reverse every triangle.
    pub fn flip(&mut self) {
        for tri in &mut self.triangles {
            tri.swap(1, 2);
        }
    }

    /// Append `other`, keeping both meshes' triangles apart.
    pub fn append(&mut self, other: &Mesh) {
        let base = u32::try_from(self.vertices.len()).expect("more than 4 G vertices");
        self.vertices.extend_from_slice(&other.vertices);
        self.triangles
            .extend(other.triangles.iter().map(|t| t.map(|i| i + base)));
    }

    /// Move the mesh so its lowest point is at Z = 0.
    pub fn drop_to_bed(&mut self) {
        let b = self.bounds();
        if !b.is_empty() {
            self.translate([0.0, 0.0, -b.min[2]]);
        }
    }

    /// Move the mesh so its bounding box is centred on `(x, y)`.
    pub fn center_xy(&mut self, x: f64, y: f64) {
        let b = self.bounds();
        if !b.is_empty() {
            let c = b.center();
            self.translate([x - c[0], y - c[1], 0.0]);
        }
    }

    pub fn stats(&self) -> MeshStats {
        MeshStats::of(self)
    }

    /// Bytes the mesh holds in memory.
    pub fn heap_bytes(&self) -> usize {
        self.vertices.capacity() * 12 + self.triangles.capacity() * 12
    }

    /// An axis-aligned box from `min` to `max`, faces outward.
    pub fn cuboid(min: Vec3, max: Vec3) -> Self {
        let mut b = MeshBuilder::default();
        let p = |x: usize, y: usize, z: usize| -> [f32; 3] {
            [
                [min[0], max[0]][x] as f32,
                [min[1], max[1]][y] as f32,
                [min[2], max[2]][z] as f32,
            ]
        };
        let quads = [
            [p(0, 0, 0), p(0, 1, 0), p(1, 1, 0), p(1, 0, 0)], // bottom, -Z
            [p(0, 0, 1), p(1, 0, 1), p(1, 1, 1), p(0, 1, 1)], // top, +Z
            [p(0, 0, 0), p(1, 0, 0), p(1, 0, 1), p(0, 0, 1)], // front, -Y
            [p(0, 1, 0), p(0, 1, 1), p(1, 1, 1), p(1, 1, 0)], // back, +Y
            [p(0, 0, 0), p(0, 0, 1), p(0, 1, 1), p(0, 1, 0)], // left, -X
            [p(1, 0, 0), p(1, 1, 0), p(1, 1, 1), p(1, 0, 1)], // right, +X
        ];
        for [a, b2, c, d] in quads {
            b.triangle([a, b2, c]);
            b.triangle([a, c, d]);
        }
        b.finish()
    }

    /// A cylinder along Z with `segments` sides, faces outward.
    pub fn cylinder(center: [f64; 2], radius: f64, z0: f64, z1: f64, segments: usize) -> Self {
        let mut b = MeshBuilder::default();
        let n = segments.max(3);
        let ring = |i: usize, z: f64| -> [f32; 3] {
            let a = std::f64::consts::TAU * (i % n) as f64 / n as f64;
            [
                (center[0] + radius * a.cos()) as f32,
                (center[1] + radius * a.sin()) as f32,
                z as f32,
            ]
        };
        let bottom = [center[0] as f32, center[1] as f32, z0 as f32];
        let top = [center[0] as f32, center[1] as f32, z1 as f32];
        for i in 0..n {
            b.triangle([bottom, ring(i + 1, z0), ring(i, z0)]);
            b.triangle([top, ring(i, z1), ring(i + 1, z1)]);
            b.triangle([ring(i, z0), ring(i + 1, z0), ring(i + 1, z1)]);
            b.triangle([ring(i, z0), ring(i + 1, z1), ring(i, z1)]);
        }
        b.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cube_has_its_volume_and_area() {
        let m = Mesh::cuboid([0.0; 3], [10.0, 20.0, 30.0]);
        assert_eq!(m.vertices.len(), 8);
        assert_eq!(m.triangles.len(), 12);
        assert!((m.signed_volume() - 6000.0).abs() < 1e-6);
        assert!((m.surface_area() - 2.0 * (200.0 + 600.0 + 300.0)).abs() < 1e-6);
        let s = m.stats();
        assert!(s.topology.is_watertight(), "{s:?}");
    }

    #[test]
    fn a_mirror_keeps_the_faces_outward() {
        let mut m = Mesh::cuboid([0.0; 3], [1.0; 3]);
        m.transform(&Transform::scale([-1.0, 1.0, 1.0]));
        assert!(m.signed_volume() > 0.0);
    }

    #[test]
    fn a_cylinder_is_closed() {
        let m = Mesh::cylinder([0.0, 0.0], 5.0, 0.0, 10.0, 64);
        assert!(m.stats().topology.is_watertight());
        let exact = std::f64::consts::PI * 25.0 * 10.0;
        assert!((m.signed_volume() - exact).abs() / exact < 0.01);
    }
}
