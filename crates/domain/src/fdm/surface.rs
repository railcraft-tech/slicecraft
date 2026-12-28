//! Walks over a mesh's triangle neighbourhoods (`mesh::topology`) that fill,
//! clean up, grow, and shrink paint.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};

use crate::geometry::{dot, length, sub, Vec3};
use crate::mesh::topology::NONE;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::topology::{edge_neighbours, normal};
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
