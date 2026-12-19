//! Size, volume, and whether a mesh is closed.

use serde::Serialize;

use super::Mesh;
use crate::geometry::{cross, length, sub, Bounds};

/// Size, volume, and closedness of a mesh.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct MeshStats {
    /// Vertices after welding.
    pub vertices: usize,
    /// Triangles, without degenerate ones dropped at welding.
    pub triangles: usize,
    /// Plate coordinates, mm.
    pub bounds: Bounds,
    /// Width, depth, height, mm.
    pub size: [f64; 3],
    /// mm³. Negative means the mesh is inside out.
    pub volume: f64,
    /// mm².
    pub area: f64,
    /// Whether the surface is closed.
    pub topology: Topology,
}

/// How closed a mesh is. A printable solid has no open, non-manifold, or
/// flipped edges.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct Topology {
    /// Edges used by one triangle: holes in the surface.
    pub open_edges: usize,
    /// Edges used by more than two triangles.
    pub non_manifold_edges: usize,
    /// Edges two triangles walk the same way: a flipped neighbour.
    pub flipped_edges: usize,
    /// Triangles with no area.
    pub degenerate_triangles: usize,
    /// Separate pieces, joined through shared vertices.
    pub shells: usize,
}

impl Topology {
    pub fn is_watertight(&self) -> bool {
        self.open_edges == 0 && self.non_manifold_edges == 0 && self.flipped_edges == 0
    }
}

impl MeshStats {
    pub fn of(mesh: &Mesh) -> Self {
        let bounds = mesh.bounds();
        Self {
            vertices: mesh.vertices.len(),
            triangles: mesh.triangles.len(),
            size: bounds.size(),
            bounds,
            volume: mesh.signed_volume(),
            area: mesh.surface_area(),
            topology: topology(mesh),
        }
    }
}

/// Edge use counts from one sort of the directed edges, which needs 8 bytes
/// per edge and no hash map.
fn topology(mesh: &Mesh) -> Topology {
    let mut edges: Vec<u64> = Vec::with_capacity(mesh.triangles.len() * 3);
    let mut degenerate = 0;
    for (t, tri) in mesh.triangles.iter().enumerate() {
        let [a, b, c] = mesh.corners(t);
        if length(cross(sub(b, a), sub(c, a))) < 1e-12 {
            degenerate += 1;
        }
        for k in 0..3 {
            let (u, v) = (tri[k], tri[(k + 1) % 3]);
            // Low bit: direction, so the two uses of a shared edge sort together.
            let (lo, hi, dir) = if u < v { (u, v, 0) } else { (v, u, 1) };
            edges.push((u64::from(lo) << 33) | (u64::from(hi) << 1) | dir);
        }
    }
    edges.sort_unstable();
    let mut out = Topology {
        degenerate_triangles: degenerate,
        ..Topology::default()
    };
    let mut i = 0;
    while i < edges.len() {
        let key = edges[i] >> 1;
        let mut j = i;
        let mut forward = 0;
        while j < edges.len() && edges[j] >> 1 == key {
            forward += usize::from(edges[j] & 1 == 0);
            j += 1;
        }
        match j - i {
            1 => out.open_edges += 1,
            2 if forward != 1 => out.flipped_edges += 1,
            2 => {}
            _ => out.non_manifold_edges += 1,
        }
        i = j;
    }
    out.shells = shells(mesh);
    out
}

fn shells(mesh: &Mesh) -> usize {
    let mut parent: Vec<u32> = (0..mesh.vertices.len() as u32).collect();
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            parent[x as usize] = parent[parent[x as usize] as usize];
            x = parent[x as usize];
        }
        x
    }
    let mut used = vec![false; mesh.vertices.len()];
    for tri in &mesh.triangles {
        for &v in tri {
            used[v as usize] = true;
        }
        let a = find(&mut parent, tri[0]);
        for &v in &tri[1..] {
            let b = find(&mut parent, v);
            parent[b as usize] = a;
        }
    }
    (0..mesh.vertices.len() as u32)
        .filter(|&v| used[v as usize] && find(&mut parent, v) == v)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_boxes_are_two_shells_and_a_missing_face_opens_edges() {
        let mut m = Mesh::cuboid([0.0; 3], [1.0; 3]);
        m.append(&Mesh::cuboid([5.0; 3], [6.0; 3]));
        let s = m.stats();
        assert_eq!(s.topology.shells, 2);
        assert!(s.topology.is_watertight());
        m.triangles.pop();
        let t = m.stats().topology;
        assert_eq!(t.open_edges, 3);
    }

    #[test]
    fn a_flipped_triangle_is_found() {
        let mut m = Mesh::cuboid([0.0; 3], [1.0; 3]);
        m.triangles[0].swap(1, 2);
        assert!(m.stats().topology.flipped_edges > 0);
    }
}
