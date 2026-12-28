//! How a mesh's triangles hang together: shells, edge neighbours, outline
//! edges, and local minima.

use crate::geometry::{cross, length, sub, Vec3};
use crate::sets::DisjointSets;

/// No neighbour across an edge.
pub const NONE: u32 = u32::MAX;

/// Shells joined through shared vertices, as `mesh_info` counts them: a
/// shell number per triangle, numbered in order of each shell's first
/// triangle, and the count.
pub fn shells(triangles: &[[u32; 3]], vertices: usize) -> (Vec<u32>, usize) {
    let mut sets = joined(triangles, vertices);
    let mut number = vec![NONE; vertices];
    let mut count = 0usize;
    let ids = triangles
        .iter()
        .map(|tri| {
            let root = sets.find(tri[0]) as usize;
            if number[root] == NONE {
                number[root] = count as u32;
                count += 1;
            }
            number[root]
        })
        .collect();
    (ids, count)
}

/// The vertices of `triangles`, joined where a triangle uses them together.
fn joined(triangles: &[[u32; 3]], vertices: usize) -> DisjointSets {
    let mut sets = DisjointSets::new(vertices);
    for tri in triangles {
        sets.join(tri[1], tri[0]);
        sets.join(tri[2], tri[0]);
    }
    sets
}

/// For each triangle, the triangle across each of its edges (`tri[k]` to
/// `tri[k + 1]`), or [`NONE`] at an open edge. Where more than two
/// triangles share an edge, the first other one is taken.
pub fn edge_neighbours(triangles: &[[u32; 3]], vertices: usize) -> Vec<[u32; 3]> {
    // Triangles around each vertex, as offsets into one list.
    let mut start = vec![0u32; vertices + 1];
    for tri in triangles {
        for &v in tri {
            start[v as usize + 1] += 1;
        }
    }
    for i in 0..vertices {
        start[i + 1] += start[i];
    }
    let mut fill = start.clone();
    let mut around = vec![0u32; triangles.len() * 3];
    for (t, tri) in triangles.iter().enumerate() {
        for &v in tri {
            around[fill[v as usize] as usize] = t as u32;
            fill[v as usize] += 1;
        }
    }
    triangles
        .iter()
        .enumerate()
        .map(|(t, tri)| {
            let mut out = [NONE; 3];
            for k in 0..3 {
                let (a, b) = (tri[k], tri[(k + 1) % 3]);
                let star = &around[start[a as usize] as usize..start[a as usize + 1] as usize];
                if let Some(&s) = star
                    .iter()
                    .find(|&&s| s as usize != t && triangles[s as usize].contains(&b))
                {
                    out[k] = s;
                }
            }
            out
        })
        .collect()
}

/// The outline of the triangles numbered `chosen`: their edges that no other
/// chosen triangle has, as `(a, b, triangle)` with `a < b`, ordered by `a`,
/// then `b`.
pub fn outline(
    triangles: &[[u32; 3]],
    chosen: impl IntoIterator<Item = u32>,
) -> Vec<(u32, u32, u32)> {
    let mut edges: Vec<(u32, u32, u32)> = chosen
        .into_iter()
        .flat_map(|t| {
            let tri = triangles[t as usize];
            (0..3).map(move |k| {
                let (a, b) = (tri[k], tri[(k + 1) % 3]);
                (a.min(b), a.max(b), t)
            })
        })
        .collect();
    edges.sort_unstable();
    let same = |x: &(u32, u32, u32), y: &(u32, u32, u32)| (x.0, x.1) == (y.0, y.1);
    (0..edges.len())
        .filter(|&i| {
            (i == 0 || !same(&edges[i - 1], &edges[i]))
                && edges.get(i + 1).is_none_or(|n| !same(n, &edges[i]))
        })
        .map(|i| edges[i])
        .collect()
}

/// Unit normal of a triangle, or zero for a degenerate one.
pub fn normal(p: &[Vec3; 3]) -> Vec3 {
    let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
    let l = length(n);
    if l > 0.0 {
        [n[0] / l, n[1] / l, n[2] / l]
    } else {
        [0.0; 3]
    }
}

/// Points lower than everything around them, at least `above` over
/// `bottom`: vertices, or flat patches of vertices at one height (the
/// patch's vertex nearest its centre), with no lower neighbour. Each
/// starts in mid-air unless solid lies under it.
#[allow(clippy::needless_range_loop)]
pub fn minima(vertices: &[[f32; 3]], triangles: &[[u32; 3]], bottom: f64, above: f64) -> Vec<Vec3> {
    let n = vertices.len();
    let z = |v: u32| f64::from(vertices[v as usize][2]);
    let mut lower = vec![false; n];
    let mut used = vec![false; n];
    let mut sets = DisjointSets::new(n);
    for tri in triangles {
        for a in 0..3 {
            used[tri[a] as usize] = true;
            for b in 0..3 {
                if a == b {
                    continue;
                }
                let dz = z(tri[b]) - z(tri[a]);
                if dz < -1e-6 {
                    lower[tri[a] as usize] = true;
                } else if dz.abs() <= 1e-6 {
                    sets.join(tri[a], tri[b]);
                }
            }
        }
    }
    let mut patch_lower = vec![false; n];
    for v in 0..n {
        if used[v] && lower[v] {
            let r = sets.find(v as u32) as usize;
            patch_lower[r] = true;
        }
    }
    let widen = |v: usize| vertices[v].map(f64::from);
    let mut patches: std::collections::BTreeMap<usize, (Vec3, usize, Vec<usize>)> =
        Default::default();
    for v in 0..n {
        if !used[v] || z(v as u32) - bottom < above {
            continue;
        }
        let r = sets.find(v as u32) as usize;
        if patch_lower[r] {
            continue;
        }
        let e = patches.entry(r).or_insert(([0.0; 3], 0, Vec::new()));
        for (s, c) in e.0.iter_mut().zip(widen(v)) {
            *s += c;
        }
        e.1 += 1;
        e.2.push(v);
    }
    // A vertex of the patch, not its mean: the mean of a ring's patch is in
    // its hole.
    patches
        .into_values()
        .map(|(sum, count, members)| {
            let mean = sum.map(|c| c / count as f64);
            let best = members
                .into_iter()
                .min_by(|&a, &b| {
                    length(sub(widen(a), mean)).total_cmp(&length(sub(widen(b), mean)))
                })
                .expect("a patch has a vertex");
            widen(best)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;

    #[test]
    fn shells_are_numbered_by_their_first_triangle() {
        let mut m = Mesh::cuboid([5.0; 3], [6.0; 3]);
        m.append(&Mesh::cuboid([0.0; 3], [1.0; 3]));
        let (ids, count) = shells(&m.triangles, m.vertices.len());
        assert_eq!(count, 2);
        assert_eq!(ids[0], 0);
        assert_eq!(ids[12], 1);
    }

    #[test]
    fn an_outline_leaves_out_edges_two_chosen_triangles_share() {
        // The two triangles of a cube's face: four outline edges, not the
        // diagonal between them, and the same whatever order they come in.
        let m = Mesh::cuboid([0.0; 3], [1.0; 3]);
        let face = outline(&m.triangles, [0, 1]);
        assert_eq!(face.len(), 4);
        assert_eq!(face, outline(&m.triangles, [1, 0]));
        assert!(face.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(outline(&m.triangles, 0..12), Vec::new());
    }
}
