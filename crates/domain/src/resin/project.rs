//! A resin print as a slicer's project holds it: models placed on the plate,
//! each with its supports as separate pieces a slicer can show and edit.
//!
//! [`pieces`] takes the support mesh slicecraft builds apart again. The
//! support builder never shares a vertex between two pieces and adds each
//! piece's vertices in a fixed order, and 3MF keeps vertices as written, so
//! every connected part of the mesh is one piece whose shape can be read
//! from its vertices.

use serde::Serialize;

use crate::geometry::{length, sub, widen, Bounds, Vec3};
use crate::mesh::Mesh;

/// Models on the plate, in plate coordinates (the centre of the LCD at
/// X = Y = 0, the plate at Z = 0).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResinProject {
    pub models: Vec<ProjectModel>,
}

/// One model and the supports that go with it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectModel {
    pub name: String,
    /// The model's surface in plate coordinates.
    pub mesh: Mesh,
    /// Its supports, in plate coordinates.
    pub supports: Vec<SupportPiece>,
}

/// One piece of a support: a cone, a ball, or the pad.
#[derive(Debug, Clone, PartialEq)]
pub struct SupportPiece {
    pub kind: PieceKind,
    /// The upper end of its axis (for a ball, its top; for the pad, the
    /// centre of its top face).
    pub top: Vec3,
    /// The lower end of its axis.
    pub bottom: Vec3,
    /// Radius at `top`, mm.
    pub top_radius: f64,
    /// Radius at `bottom`, mm.
    pub bottom_radius: f64,
    /// The piece's closed surface, in plate coordinates.
    pub mesh: Mesh,
}

/// What a support piece is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PieceKind {
    /// A head: a cone whose thin end touches the model above.
    Tip,
    /// A head standing on the model below: its thin end points down.
    StandTip,
    /// A branch or trunk between two joints.
    Pillar,
    /// A trunk's foot, widening onto the pad or the plate.
    Base,
    /// A ball where branches meet.
    Joint,
    /// The pad (raft) under the feet.
    Pad,
    /// A piece that is none of these (supports made elsewhere, or merged
    /// by welding), kept whole.
    Other,
}

impl SupportPiece {
    /// Plate-space bounds of the piece's surface.
    pub fn bounds(&self) -> Bounds {
        self.mesh.bounds()
    }
}

impl ProjectModel {
    /// Plate-space bounds of the model alone.
    pub fn bounds(&self) -> Bounds {
        self.mesh.bounds()
    }

    /// How many pieces of each kind its supports have.
    pub fn piece_counts(&self) -> Vec<(PieceKind, usize)> {
        let mut out: Vec<(PieceKind, usize)> = Vec::new();
        for p in &self.supports {
            match out.iter_mut().find(|(k, _)| *k == p.kind) {
                Some((_, n)) => *n += 1,
                None => out.push((p.kind, 1)),
            }
        }
        out.sort();
        out
    }
}

/// The connected parts of `mesh`, as vertex indices (ascending) and
/// triangle indices (ascending), ordered by their first triangle.
fn components(mesh: &Mesh) -> Vec<(Vec<u32>, Vec<u32>)> {
    let n = mesh.vertices.len();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            let up = parent[parent[x as usize] as usize];
            parent[x as usize] = up;
            x = up;
        }
        x
    }
    for t in &mesh.triangles {
        let a = find(&mut parent, t[0]);
        for &v in &t[1..] {
            let b = find(&mut parent, v);
            if a != b {
                parent[b as usize] = a;
            }
        }
    }
    let mut slot: Vec<u32> = vec![u32::MAX; n];
    let mut out: Vec<(Vec<u32>, Vec<u32>)> = Vec::new();
    for (k, t) in mesh.triangles.iter().enumerate() {
        let root = find(&mut parent, t[0]) as usize;
        if slot[root] == u32::MAX {
            slot[root] = out.len() as u32;
            out.push((Vec::new(), Vec::new()));
        }
        out[slot[root] as usize].1.push(k as u32);
    }
    for v in 0..n as u32 {
        let root = find(&mut parent, v) as usize;
        if slot[root] != u32::MAX {
            out[slot[root] as usize].0.push(v);
        }
    }
    out
}

/// The part of `mesh` made of `vertices` and `triangles`, renumbered.
fn sub_mesh(mesh: &Mesh, vertices: &[u32], triangles: &[u32]) -> Mesh {
    let first = |v: u32| vertices.binary_search(&v).expect("vertex of the part") as u32;
    Mesh {
        vertices: vertices
            .iter()
            .map(|&v| mesh.vertices[v as usize])
            .collect(),
        triangles: triangles
            .iter()
            .map(|&t| mesh.triangles[t as usize].map(first))
            .collect(),
    }
}

/// Whether every point of `ring` is `r` from `centre`, within `tol`.
fn round_about(ring: &[Vec3], centre: Vec3, tol: f64) -> Option<f64> {
    let r = length(sub(ring[0], centre));
    ring.iter()
        .all(|p| (length(sub(*p, centre)) - r).abs() <= tol)
        .then_some(r)
}

/// The shape slicecraft's builder gave a piece, read from its vertices.
enum Shape {
    /// A cone frustum from `a` (radius `ra`) to `b` (radius `rb`).
    Frustum(Vec3, Vec3, f64, f64),
    /// A ball at `c` of radius `r` (its points' distance from `c`).
    Ball(Vec3, f64),
    /// A slab between two horizontal outlines.
    Pad,
    Other,
}

fn shape(m: &Mesh) -> Shape {
    let v: Vec<Vec3> = m.vertices.iter().map(|p| widen(*p)).collect();
    let size = m.bounds().size();
    let tol = 1e-3 + 1e-5 * size[0].max(size[1]).max(size[2]);
    // A ball: an octahedron (six axis points first) split once.
    if v.len() == 18 && m.triangles.len() == 32 {
        let c = [0, 1, 2].map(|i| (v[0][i] + v[1][i]) / 2.0);
        let r = length(sub(v[0], c));
        let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let on_axes = (0..3).all(|k| {
            let plus = [0, 1, 2].map(|i| c[i] + axes[k][i] * r);
            let minus = [0, 1, 2].map(|i| c[i] - axes[k][i] * r);
            length(sub(v[2 * k], plus)) <= tol && length(sub(v[2 * k + 1], minus)) <= tol
        });
        if on_axes && r > tol && round_about(&v[6..], c, tol).is_some() {
            return Shape::Ball(c, r);
        }
    }
    // A frustum or the pad: two outlines of n points, then their centres.
    if v.len() >= 10 && v.len().is_multiple_of(2) && m.triangles.len() == 2 * (v.len() - 2) {
        let n = (v.len() - 2) / 2;
        let (a, b) = (v[2 * n], v[2 * n + 1]);
        if let (Some(ra), Some(rb)) = (
            round_about(&v[..n], a, tol),
            round_about(&v[n..2 * n], b, tol),
        ) {
            return Shape::Frustum(a, b, ra, rb);
        }
        let flat = |ring: &[Vec3], z: f64| ring.iter().all(|p| (p[2] - z).abs() <= tol);
        if flat(&v[..n], a[2]) && flat(&v[n..2 * n], b[2]) && b[2] > a[2] + tol {
            return Shape::Pad;
        }
    }
    Shape::Other
}

/// Split slicecraft's support mesh into its pieces and tell them apart: a
/// frustum whose top end is the thinnest of all is a tip, one whose bottom
/// end is the thinnest a tip standing on the model, one widening into the
/// lowest level a base, any other a pillar; balls are joints; the slab at
/// the bottom is the pad. A part with another shape is [`PieceKind::Other`].
pub fn pieces(mesh: &Mesh) -> Vec<SupportPiece> {
    let parts: Vec<(Mesh, Shape)> = components(mesh)
        .into_iter()
        .map(|(vs, ts)| {
            let m = sub_mesh(mesh, &vs, &ts);
            let s = shape(&m);
            (m, s)
        })
        .collect();
    let lowest = mesh.bounds().min[2];
    // A frustum built upward from the bottom is a one-foot pad (a disc
    // whose outline is round).
    let is_pad = |s: &Shape| match *s {
        Shape::Pad => true,
        Shape::Frustum(a, b, _, _) => a[2] < b[2] && (a[2] - lowest).abs() < 1e-3,
        _ => false,
    };
    let frustums = || {
        parts.iter().filter_map(|(_, s)| match *s {
            Shape::Frustum(a, b, ra, rb) if !is_pad(s) => Some((a, b, ra, rb)),
            _ => None,
        })
    };
    let thinnest = frustums()
        .map(|f| f.2.min(f.3))
        .fold(f64::INFINITY, f64::min);
    let floor = frustums()
        .map(|f| f.0[2].min(f.1[2]))
        .fold(f64::INFINITY, f64::min);
    let tol = 1e-3;
    parts
        .into_iter()
        .map(|(m, s)| {
            if is_pad(&s) {
                let b = m.bounds();
                let c = b.center();
                return SupportPiece {
                    kind: PieceKind::Pad,
                    top: [c[0], c[1], b.max[2]],
                    bottom: [c[0], c[1], b.min[2]],
                    top_radius: 0.0,
                    bottom_radius: 0.0,
                    mesh: m,
                };
            }
            match s {
                Shape::Frustum(a, b, ra, rb) => {
                    // Builder frustums run downward; keep top above bottom.
                    let (top, bottom, rt, rbot) = if a[2] >= b[2] {
                        (a, b, ra, rb)
                    } else {
                        (b, a, rb, ra)
                    };
                    let kind = if rt <= thinnest + tol && rt < rbot - tol {
                        PieceKind::Tip
                    } else if rbot <= thinnest + tol && rbot < rt - tol {
                        PieceKind::StandTip
                    } else if bottom[2] <= floor + tol && rbot > rt + tol {
                        PieceKind::Base
                    } else {
                        PieceKind::Pillar
                    };
                    SupportPiece {
                        kind,
                        top,
                        bottom,
                        top_radius: rt,
                        bottom_radius: rbot,
                        mesh: m,
                    }
                }
                Shape::Ball(c, r) => SupportPiece {
                    kind: PieceKind::Joint,
                    top: [c[0], c[1], c[2] + r],
                    bottom: [c[0], c[1], c[2] - r],
                    top_radius: r,
                    bottom_radius: r,
                    mesh: m,
                },
                Shape::Pad | Shape::Other => {
                    let b = m.bounds();
                    let c = b.center();
                    let s = b.size();
                    let r = s[0].max(s[1]) / 2.0;
                    SupportPiece {
                        kind: PieceKind::Other,
                        top: [c[0], c[1], b.max[2]],
                        bottom: [c[0], c[1], b.min[2]],
                        top_radius: r,
                        bottom_radius: r,
                        mesh: m,
                    }
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_follow_shared_vertices() {
        let mut m = Mesh::cuboid([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
        m.append(&Mesh::cuboid([5.0, 0.0, 0.0], [6.0, 1.0, 1.0]));
        let c = components(&m);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].1.len(), 12);
        let a = sub_mesh(&m, &c[1].0, &c[1].1);
        assert_eq!(a.bounds().min[0], 5.0);
        assert!((a.signed_volume() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn an_unknown_shape_is_kept_whole() {
        let m = Mesh::cuboid([0.0, 0.0, 0.0], [2.0, 4.0, 1.0]);
        let p = pieces(&m);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].kind, PieceKind::Other);
        assert_eq!(p[0].mesh, m);
        assert!((p[0].top[2] - 1.0).abs() < 1e-9 && (p[0].top_radius - 2.0).abs() < 1e-9);
    }
}
