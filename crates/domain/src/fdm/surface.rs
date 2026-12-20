//! Triangle neighbourhoods on a mesh: shells, edge neighbours, and the
//! walks over them that fill, clean up, grow, and shrink paint.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};

use crate::geometry::{dot, length, sub, Vec3};

/// No neighbour across an edge.
pub const NONE: u32 = u32::MAX;

/// Shells joined through shared vertices, as `mesh_info` counts them: a
/// shell number per triangle, numbered in order of each shell's first
/// triangle, and the count.
pub fn shells(triangles: &[[u32; 3]], vertices: usize) -> (Vec<u32>, usize) {
    let mut parent: Vec<u32> = (0..vertices as u32).collect();
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            parent[x as usize] = parent[parent[x as usize] as usize];
            x = parent[x as usize];
        }
        x
    }
    for tri in triangles {
        let a = find(&mut parent, tri[0]);
        for &v in &tri[1..] {
            let b = find(&mut parent, v);
            if a != b {
                parent[b as usize] = a;
            }
        }
    }
    let mut number = vec![NONE; vertices];
    let mut count = 0usize;
    let ids = triangles
        .iter()
        .map(|tri| {
            let root = find(&mut parent, tri[0]) as usize;
            if number[root] == NONE {
                number[root] = count as u32;
                count += 1;
            }
            number[root]
        })
        .collect();
    (ids, count)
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

/// Unit normal of a triangle, or zero for a degenerate one.
pub fn normal(p: &[Vec3; 3]) -> Vec3 {
    let n = crate::geometry::cross(sub(p[1], p[0]), sub(p[2], p[0]));
    let l = length(n);
    if l > 0.0 {
        [n[0] / l, n[1] / l, n[2] / l]
    } else {
        [0.0; 3]
    }
}

/// The triangles reached from `seed` across edges whose two triangles'
/// normals differ by less than `max_angle` degrees, through triangles
/// `accept` lets in.
pub fn fill(
    seed: u32,
    neighbours: &[[u32; 3]],
    normals: &[Vec3],
    max_angle: f64,
    accept: &dyn Fn(u32) -> bool,
) -> Vec<bool> {
    let min_cos = max_angle.to_radians().cos();
    let mut seen = vec![false; neighbours.len()];
    if !accept(seed) {
        return seen;
    }
    seen[seed as usize] = true;
    let mut queue = VecDeque::from([seed]);
    while let Some(t) = queue.pop_front() {
        for &n in &neighbours[t as usize] {
            if n == NONE || seen[n as usize] {
                continue;
            }
            if dot(normals[t as usize], normals[n as usize]) >= min_cos && accept(n) {
                seen[n as usize] = true;
                queue.push_back(n);
            }
        }
    }
    seen
}

/// Islands of one state smaller than `min_area` (mm²) and the state of the
/// longest shared border around each, as triangle changes. `states` is one
/// state per triangle; triangles `fixed` says so are never changed.
pub fn despeckle(
    states: &[u32],
    areas: &[f64],
    neighbours: &[[u32; 3]],
    min_area: f64,
    fixed: &dyn Fn(u32) -> bool,
) -> Vec<(u32, u32)> {
    let n = states.len();
    let mut island = vec![NONE; n];
    let mut changes = Vec::new();
    let mut members = Vec::new();
    for start in 0..n {
        if island[start] != NONE {
            continue;
        }
        let s = states[start];
        members.clear();
        island[start] = start as u32;
        members.push(start as u32);
        let mut area = 0.0;
        let mut i = 0;
        while i < members.len() {
            let t = members[i] as usize;
            area += areas[t];
            for &m in &neighbours[t] {
                if m != NONE && island[m as usize] == NONE && states[m as usize] == s {
                    island[m as usize] = start as u32;
                    members.push(m);
                }
            }
            i += 1;
        }
        if area >= min_area {
            continue;
        }
        // The neighbouring state with the most shared edges.
        let mut around: Vec<(u32, usize)> = Vec::new();
        for &t in &members {
            for &m in &neighbours[t as usize] {
                if m != NONE && states[m as usize] != s {
                    let other = states[m as usize];
                    match around.iter_mut().find(|(k, _)| *k == other) {
                        Some(e) => e.1 += 1,
                        None => around.push((other, 1)),
                    }
                }
            }
        }
        if let Some((to, _)) = around
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        {
            changes.extend(members.iter().filter(|&&t| !fixed(t)).map(|&t| (t, to)));
        }
    }
    changes
}

#[derive(PartialEq)]
struct Step(f64, u32, u32);

impl Eq for Step {}

impl PartialOrd for Step {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Step {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0)
    }
}

/// Walk out from the `sources` (triangle and the state it spreads) over
/// the surface, between triangle centres, up to `distance` mm. Returns the
/// triangles reached, with the state of the nearest source, that `may`
/// lets change.
pub fn spread(
    sources: &[(u32, u32)],
    centres: &[Vec3],
    neighbours: &[[u32; 3]],
    distance: f64,
    may: &dyn Fn(u32) -> bool,
) -> Vec<(u32, u32)> {
    let mut best = vec![f64::INFINITY; centres.len()];
    let mut heap = BinaryHeap::new();
    for &(t, s) in sources {
        best[t as usize] = 0.0;
        heap.push(Step(0.0, t, s));
    }
    let mut out = Vec::new();
    while let Some(Step(d, t, s)) = heap.pop() {
        if d > best[t as usize] {
            continue;
        }
        if d > 0.0 && may(t) {
            out.push((t, s));
        }
        for &m in &neighbours[t as usize] {
            if m == NONE {
                continue;
            }
            let nd = d + length(sub(centres[t as usize], centres[m as usize]));
            if nd <= distance && nd < best[m as usize] {
                best[m as usize] = nd;
                heap.push(Step(nd, m, s));
            }
        }
    }
    out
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
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            parent[x as usize] = parent[parent[x as usize] as usize];
            x = parent[x as usize];
        }
        x
    }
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
                    let (x, y) = (find(&mut parent, tri[a]), find(&mut parent, tri[b]));
                    parent[x as usize] = y;
                }
            }
        }
    }
    let mut patch_lower = vec![false; n];
    for v in 0..n {
        if used[v] && lower[v] {
            let r = find(&mut parent, v as u32) as usize;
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
        let r = find(&mut parent, v as u32) as usize;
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

    fn grid(n: usize) -> Mesh {
        // An n x n grid of unit squares in the XY plane, two triangles each.
        let mut m = Mesh::default();
        for y in 0..=n {
            for x in 0..=n {
                m.vertices.push([x as f32, y as f32, 0.0]);
            }
        }
        let at = |x: usize, y: usize| (y * (n + 1) + x) as u32;
        for y in 0..n {
            for x in 0..n {
                m.triangles.push([at(x, y), at(x + 1, y), at(x + 1, y + 1)]);
                m.triangles.push([at(x, y), at(x + 1, y + 1), at(x, y + 1)]);
            }
        }
        m
    }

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
    fn a_cube_has_three_neighbours_per_triangle_and_fill_stops_at_edges() {
        let m = Mesh::cuboid([0.0; 3], [1.0; 3]);
        let nb = edge_neighbours(&m.triangles, m.vertices.len());
        assert!(nb.iter().all(|n| n.iter().all(|&t| t != NONE)));
        let normals: Vec<Vec3> = (0..m.triangles.len())
            .map(|t| normal(&m.corners(t)))
            .collect();
        let face = fill(0, &nb, &normals, 30.0, &|_| true);
        assert_eq!(
            face.iter().filter(|s| **s).count(),
            2,
            "one face, two triangles"
        );
        let all = fill(0, &nb, &normals, 91.0, &|_| true);
        assert!(all.iter().all(|s| *s));
    }

    #[test]
    fn specks_take_the_state_around_them() {
        let m = grid(4);
        let nb = edge_neighbours(&m.triangles, m.vertices.len());
        let mut states = vec![1u32; m.triangles.len()];
        states[10] = 2;
        let areas = vec![0.5; m.triangles.len()];
        let changes = despeckle(&states, &areas, &nb, 1.0, &|_| false);
        assert_eq!(changes, vec![(10, 1)]);
        let none = despeckle(&states, &areas, &nb, 0.4, &|_| false);
        assert!(none.is_empty());
    }

    #[test]
    fn spreading_reaches_as_far_as_asked() {
        let m = grid(10);
        let nb = edge_neighbours(&m.triangles, m.vertices.len());
        let centres: Vec<Vec3> = (0..m.triangles.len())
            .map(|t| {
                let p = m.corners(t);
                [
                    (p[0][0] + p[1][0] + p[2][0]) / 3.0,
                    (p[0][1] + p[1][1] + p[2][1]) / 3.0,
                    0.0,
                ]
            })
            .collect();
        let near = spread(&[(0, 7)], &centres, &nb, 1.0, &|_| true);
        let far = spread(&[(0, 7)], &centres, &nb, 3.0, &|_| true);
        assert!(!near.is_empty() && far.len() > near.len());
        assert!(far.iter().all(|(_, s)| *s == 7));
    }
}
