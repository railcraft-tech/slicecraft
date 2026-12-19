//! Welding a triangle soup into an indexed mesh.

use std::collections::HashMap;

use super::Mesh;

/// Collects triangles and merges vertices that have the same bits.
/// STL stores every corner again for each triangle; welding makes the mesh
/// indexed, which 3MF needs and which halves its memory.
#[derive(Default)]
pub struct MeshBuilder {
    mesh: Mesh,
    index: HashMap<[u32; 3], u32>,
}

impl MeshBuilder {
    pub fn with_capacity(triangles: usize) -> Self {
        Self {
            mesh: Mesh {
                vertices: Vec::with_capacity(triangles / 2 + 3),
                triangles: Vec::with_capacity(triangles),
            },
            index: HashMap::with_capacity(triangles / 2 + 3),
        }
    }

    pub fn vertex(&mut self, p: [f32; 3]) -> u32 {
        // -0.0 and 0.0 are the same point.
        let key = p.map(|c| if c == 0.0 { 0 } else { c.to_bits() });
        let next = self.mesh.vertices.len() as u32;
        *self.index.entry(key).or_insert_with(|| {
            self.mesh.vertices.push(p);
            next
        })
    }

    /// Add a triangle. One whose corners weld together is dropped.
    pub fn triangle(&mut self, corners: [[f32; 3]; 3]) {
        let t = corners.map(|p| self.vertex(p));
        if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
            self.mesh.triangles.push(t);
        }
    }

    pub fn len(&self) -> usize {
        self.mesh.triangles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.mesh.triangles.is_empty()
    }

    pub fn finish(mut self) -> Mesh {
        self.mesh.vertices.shrink_to_fit();
        self.mesh.triangles.shrink_to_fit();
        self.mesh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_corners_are_one_vertex() {
        let mut b = MeshBuilder::default();
        b.triangle([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        b.triangle([[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, -0.0]]);
        b.triangle([[0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        let m = b.finish();
        assert_eq!(m.vertices.len(), 4);
        assert_eq!(m.triangles.len(), 2);
    }
}
