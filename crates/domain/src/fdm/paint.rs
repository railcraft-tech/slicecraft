//! Per-triangle colour painting as OrcaSlicer, BambuStudio, and
//! ElegooSlicer store it (`paint_color`; PrusaSlicer's
//! `slic3rpe:mmu_segmentation` uses the same code).
//!
//! A painted triangle is a tree. A leaf is one nibble: no split sides, and
//! a state that is the 1-based filament (0 is unpainted). A split node
//! names how many sides are split and is followed by its children in
//! reverse order. Nibbles are pushed least significant bit first, written
//! as upper-case hex, and the string is reversed.

use crate::geometry::Vec3;

/// The most filaments ElegooSlicer paints with.
pub const MAX_STATE: u32 = 16;

/// A paint tree over one source triangle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaintTree {
    /// The whole (sub)triangle in one state.
    Leaf(u32),
    /// Split at the midpoints of all three sides into four children:
    /// `(v0, a, c)`, `(a, v1, b)`, `(b, v2, c)`, `(a, b, c)` with
    /// `a = mid(v0, v1)`, `b = mid(v1, v2)`, `c = mid(v2, v0)`.
    Split4(Box<[PaintTree; 4]>),
    /// A split with 1 or 2 sides, kept only to read and write it back.
    Other {
        sides: u8,
        special: u8,
        children: Vec<PaintTree>,
    },
}

impl PaintTree {
    /// The slicer's string. A tree that is one unpainted leaf has none.
    pub fn encode(&self) -> Option<String> {
        if *self == PaintTree::Leaf(0) {
            return None;
        }
        let mut nibbles = Vec::new();
        self.push(&mut nibbles);
        Some(
            nibbles
                .iter()
                .rev()
                .map(|n| {
                    char::from_digit(u32::from(*n), 16)
                        .unwrap()
                        .to_ascii_uppercase()
                })
                .collect(),
        )
    }

    fn push(&self, out: &mut Vec<u8>) {
        match self {
            PaintTree::Leaf(state) => {
                let s = *state;
                if s < 3 {
                    out.push((s as u8) << 2);
                } else if s < 18 {
                    out.push(0b1100);
                    out.push((s - 3) as u8);
                } else {
                    out.push(0b1100);
                    out.push(0b1111);
                    out.push((s - 18) as u8);
                }
            }
            PaintTree::Split4(children) => {
                out.push(0b0011);
                for child in children.iter().rev() {
                    child.push(out);
                }
            }
            PaintTree::Other {
                sides,
                special,
                children,
            } => {
                out.push(sides | special << 2);
                for child in children.iter().rev() {
                    child.push(out);
                }
            }
        }
    }

    pub fn decode(text: &str) -> Result<Self, String> {
        let nibbles: Vec<u8> = text
            .chars()
            .rev()
            .map(|c| {
                c.to_digit(16)
                    .map(|d| d as u8)
                    .ok_or_else(|| format!("'{c}' is not hex in paint code '{text}'"))
            })
            .collect::<Result<_, _>>()?;
        let mut at = 0;
        let tree = Self::pull(&nibbles, &mut at, 0)?;
        Ok(tree)
    }

    fn pull(n: &[u8], at: &mut usize, depth: usize) -> Result<Self, String> {
        if depth > 32 {
            return Err("paint tree deeper than 32".into());
        }
        let mut next = || -> Result<u8, String> {
            let v = *n.get(*at).ok_or("paint code ends early")?;
            *at += 1;
            Ok(v)
        };
        let head = next()?;
        let sides = head & 0b11;
        if sides == 0 {
            let s = u32::from(head >> 2);
            if s < 3 {
                return Ok(PaintTree::Leaf(s));
            }
            let more = next()?;
            if more == 0b1111 {
                return Ok(PaintTree::Leaf(u32::from(next()?) + 18));
            }
            return Ok(PaintTree::Leaf(u32::from(more) + 3));
        }
        let special = head >> 2;
        let mut children = Vec::with_capacity(usize::from(sides) + 1);
        for _ in 0..=sides {
            children.push(Self::pull(n, at, depth + 1)?);
        }
        children.reverse();
        if sides == 3 && special == 0 {
            let arr: [PaintTree; 4] = children.try_into().expect("four children");
            return Ok(PaintTree::Split4(Box::new(arr)));
        }
        Ok(PaintTree::Other {
            sides,
            special,
            children,
        })
    }

    /// Every state that appears in the tree.
    pub fn states(&self, out: &mut Vec<u32>) {
        match self {
            PaintTree::Leaf(s) => {
                if !out.contains(s) {
                    out.push(*s);
                }
            }
            PaintTree::Split4(c) => c.iter().for_each(|t| t.states(out)),
            PaintTree::Other { children, .. } => children.iter().for_each(|t| t.states(out)),
        }
    }

    /// One leaf for a uniform tree.
    pub fn simplify(self) -> Self {
        match self {
            PaintTree::Split4(children) => {
                let c: Vec<PaintTree> = children.into_iter().map(PaintTree::simplify).collect();
                if let PaintTree::Leaf(s) = c[0] {
                    if c.iter().all(|t| *t == PaintTree::Leaf(s)) {
                        return PaintTree::Leaf(s);
                    }
                }
                PaintTree::Split4(Box::new(c.try_into().expect("four")))
            }
            other => other,
        }
    }
}

/// The code for a whole triangle in `state`.
pub fn leaf_code(state: u32) -> Option<String> {
    PaintTree::Leaf(state).encode()
}

/// How much of a triangle a region covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    Inside,
    Outside,
    /// Some of it, or cannot tell without splitting.
    Partial,
}

/// A painted region in plate coordinates.
pub trait Region: Sync {
    /// How much of the (sub)triangle `p` the region covers. `Inside` and
    /// `Outside` must be certain; `Partial` may be returned when unsure.
    fn classify(&self, p: &[Vec3; 3]) -> Coverage;
    /// Whether point `p`, on a surface with unit `normal`, is inside.
    fn contains(&self, p: Vec3, normal: Vec3) -> bool;
}

/// A region given by one function, for tests and simple cases.
pub struct FnRegion<F: Fn(&[Vec3; 3]) -> Coverage + Sync>(pub F);

impl<F: Fn(&[Vec3; 3]) -> Coverage + Sync> Region for FnRegion<F> {
    fn classify(&self, p: &[Vec3; 3]) -> Coverage {
        (self.0)(p)
    }

    fn contains(&self, p: Vec3, _normal: Vec3) -> bool {
        (self.0)(&[p, p, p]) == Coverage::Inside
    }
}

/// What a stroke paints: the state, where, and over which states.
pub struct Brush<'a> {
    /// The state painted, 0 to erase.
    pub state: u32,
    pub region: &'a dyn Region,
    /// Unit normal of the source triangle.
    pub normal: Vec3,
    /// Split partly covered triangles until their sides are this short, mm.
    pub max_edge: f64,
    /// Never split deeper than this.
    pub max_depth: u32,
    /// Whether a leaf in this state may be painted over.
    pub over: &'a (dyn Fn(u32) -> bool + Sync),
}

/// The paint tree cannot be painted where the region crosses it: it holds
/// a split of one or two sides, whose geometry slicecraft does not model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownSplit;

fn mid(a: Vec3, b: Vec3) -> Vec3 {
    [
        (a[0] + b[0]) / 2.0,
        (a[1] + b[1]) / 2.0,
        (a[2] + b[2]) / 2.0,
    ]
}

fn longest(p: &[Vec3; 3]) -> f64 {
    (0..3)
        .map(|i| crate::geometry::length(crate::geometry::sub(p[i], p[(i + 1) % 3])))
        .fold(0.0, f64::max)
}

fn centre(p: &[Vec3; 3]) -> Vec3 {
    [
        (p[0][0] + p[1][0] + p[2][0]) / 3.0,
        (p[0][1] + p[1][1] + p[2][1]) / 3.0,
        (p[0][2] + p[1][2] + p[2][2]) / 3.0,
    ]
}

/// The four children of a `Split4`, in the tree's order.
pub fn split4(p: &[Vec3; 3]) -> [[Vec3; 3]; 4] {
    let (a, b, c) = (mid(p[0], p[1]), mid(p[1], p[2]), mid(p[2], p[0]));
    [[p[0], a, c], [a, p[1], b], [b, p[2], c], [a, b, c]]
}

impl PaintTree {
    /// Every leaf the brush may paint over set to `state`.
    fn recolor(&self, state: u32, over: &dyn Fn(u32) -> bool) -> Self {
        match self {
            PaintTree::Leaf(s) => PaintTree::Leaf(if over(*s) { state } else { *s }),
            PaintTree::Split4(c) => {
                PaintTree::Split4(Box::new(c.clone().map(|t| t.recolor(state, over)))).simplify()
            }
            PaintTree::Other {
                sides,
                special,
                children,
            } => PaintTree::Other {
                sides: *sides,
                special: *special,
                children: children.iter().map(|t| t.recolor(state, over)).collect(),
            },
        }
    }

    /// Area per state over the triangle `p`, added to `out` as
    /// `(state, mm²)`. A one- or two-sided split shares its area equally
    /// between its children.
    pub fn areas(&self, p: &[Vec3; 3], out: &mut Vec<(u32, f64)>) {
        fn add(out: &mut Vec<(u32, f64)>, s: u32, a: f64) {
            match out.iter_mut().find(|(k, _)| *k == s) {
                Some(e) => e.1 += a,
                None => out.push((s, a)),
            }
        }
        fn walk(t: &PaintTree, p: &[Vec3; 3], area: f64, out: &mut Vec<(u32, f64)>) {
            match t {
                PaintTree::Leaf(s) => add(out, *s, area),
                PaintTree::Split4(c) => {
                    for (child, q) in c.iter().zip(split4(p)) {
                        walk(child, &q, area / 4.0, out);
                    }
                }
                PaintTree::Other { children, .. } => {
                    let n = children.len().max(1) as f64;
                    for child in children {
                        walk(child, p, area / n, out);
                    }
                }
            }
        }
        let area = crate::geometry::length(crate::geometry::cross(
            crate::geometry::sub(p[1], p[0]),
            crate::geometry::sub(p[2], p[0]),
        )) / 2.0;
        walk(self, p, area, out);
    }

    /// The state covering most of the triangle.
    pub fn dominant(&self) -> u32 {
        match self {
            PaintTree::Leaf(s) => *s,
            _ => {
                // Equal-area shares: corners do not matter for the ranking.
                let mut out = Vec::new();
                self.areas(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], &mut out);
                out.into_iter()
                    .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
                    .map_or(0, |(s, _)| s)
            }
        }
    }
}

/// Paint `existing` (the triangle `corners`' current tree) with `brush`.
/// Where the region covers the triangle whole, every paintable leaf takes
/// the state; where it covers part, leaves are split at their midpoints,
/// following splits already there, until they are below `max_edge`, and a
/// leaf still partly covered takes the state when its centre is inside.
pub fn paint_over(
    corners: [Vec3; 3],
    existing: &PaintTree,
    brush: &Brush<'_>,
) -> Result<PaintTree, UnknownSplit> {
    fn walk(
        p: [Vec3; 3],
        tree: &PaintTree,
        depth: u32,
        b: &Brush<'_>,
    ) -> Result<PaintTree, UnknownSplit> {
        if let PaintTree::Leaf(s) = tree {
            if !(b.over)(*s) {
                return Ok(tree.clone());
            }
        }
        match b.region.classify(&p) {
            Coverage::Outside => return Ok(tree.clone()),
            Coverage::Inside => return Ok(tree.recolor(b.state, b.over)),
            Coverage::Partial => {}
        }
        match tree {
            PaintTree::Leaf(_) => {
                if depth >= b.max_depth || longest(&p) <= b.max_edge {
                    let inside = b.region.contains(centre(&p), b.normal);
                    return Ok(if inside {
                        PaintTree::Leaf(b.state)
                    } else {
                        tree.clone()
                    });
                }
                let q = split4(&p);
                let kids = [
                    walk(q[0], tree, depth + 1, b)?,
                    walk(q[1], tree, depth + 1, b)?,
                    walk(q[2], tree, depth + 1, b)?,
                    walk(q[3], tree, depth + 1, b)?,
                ];
                Ok(PaintTree::Split4(Box::new(kids)).simplify())
            }
            PaintTree::Split4(children) => {
                let q = split4(&p);
                let kids = [
                    walk(q[0], &children[0], depth + 1, b)?,
                    walk(q[1], &children[1], depth + 1, b)?,
                    walk(q[2], &children[2], depth + 1, b)?,
                    walk(q[3], &children[3], depth + 1, b)?,
                ];
                Ok(PaintTree::Split4(Box::new(kids)).simplify())
            }
            PaintTree::Other { .. } => Err(UnknownSplit),
        }
    }
    let brush = Brush {
        max_edge: brush.max_edge.max(1e-3),
        ..*brush
    };
    walk(corners, existing, 0, &brush)
}

/// Paint a triangle that has no paint yet. `classify` says how much of a
/// (sub)triangle the painted region covers. A partly covered triangle is
/// split at its midpoints until its sides are below `max_edge` or
/// `max_depth` is reached; a leaf that is still partly covered takes
/// `state` when its centre is inside, else `outside`.
pub fn paint_triangle(
    corners: [Vec3; 3],
    state: u32,
    outside: u32,
    classify: &(dyn Fn(&[Vec3; 3]) -> Coverage + Sync),
    max_edge: f64,
    max_depth: u32,
) -> PaintTree {
    let region = FnRegion(classify);
    let any = |_: u32| true;
    paint_over(
        corners,
        &PaintTree::Leaf(outside),
        &Brush {
            state,
            region: &region,
            normal: [0.0, 0.0, 1.0],
            max_edge,
            max_depth,
            over: &any,
        },
    )
    .expect("a leaf has no unknown split")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaf_codes_match_the_slicer_table() {
        let table = [
            (1, "4"),
            (2, "8"),
            (3, "0C"),
            (4, "1C"),
            (5, "2C"),
            (8, "5C"),
            (9, "6C"),
            (16, "DC"),
            (17, "EC"),
        ];
        for (state, code) in table {
            assert_eq!(leaf_code(state).as_deref(), Some(code), "state {state}");
            assert_eq!(PaintTree::decode(code).unwrap(), PaintTree::Leaf(state));
        }
        assert_eq!(leaf_code(0), None);
        assert_eq!(leaf_code(18).as_deref(), Some("0FC"));
    }

    #[test]
    fn split_trees_round_trip() {
        let tree = PaintTree::Split4(Box::new([
            PaintTree::Leaf(1),
            PaintTree::Leaf(0),
            PaintTree::Leaf(4),
            PaintTree::Split4(Box::new([
                PaintTree::Leaf(2),
                PaintTree::Leaf(2),
                PaintTree::Leaf(0),
                PaintTree::Leaf(3),
            ])),
        ]));
        let code = tree.encode().unwrap();
        assert_eq!(PaintTree::decode(&code).unwrap(), tree);
        let mut states = Vec::new();
        tree.states(&mut states);
        states.sort();
        assert_eq!(states, vec![0, 1, 2, 3, 4]);
        // A three-way split with corner leaves as the slicer writes it.
        assert!(PaintTree::decode("3").is_err());
    }

    #[test]
    fn a_band_splits_only_the_triangles_it_crosses() {
        // A z band as a region: inside when every corner is, outside when the
        // triangle's z range misses it.
        let band = |p: &[Vec3; 3]| {
            let (lo, hi) = (
                p.iter().map(|v| v[2]).fold(f64::MAX, f64::min),
                p.iter().map(|v| v[2]).fold(f64::MIN, f64::max),
            );
            if lo >= 1.0 && hi < 2.0 {
                Coverage::Inside
            } else if hi < 1.0 || lo >= 2.0 {
                Coverage::Outside
            } else {
                Coverage::Partial
            }
        };
        let inside = paint_triangle(
            [[0.0, 0.0, 1.2], [1.0, 0.0, 1.4], [0.0, 1.0, 1.8]],
            3,
            0,
            &band,
            0.1,
            6,
        );
        assert_eq!(inside, PaintTree::Leaf(3));
        let crossing = paint_triangle(
            [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 0.0, 4.0]],
            3,
            0,
            &band,
            0.25,
            6,
        );
        assert!(matches!(crossing, PaintTree::Split4(_)));
        let mut states = Vec::new();
        crossing.states(&mut states);
        states.sort();
        assert_eq!(states, vec![0, 3]);
        // A band narrower than the triangle, with no corner in it, still paints.
        let wide = paint_triangle(
            [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [0.0, 0.0, 20.0]],
            2,
            0,
            &band,
            0.25,
            7,
        );
        let mut states = Vec::new();
        wide.states(&mut states);
        assert!(states.contains(&2), "{wide:?}");
    }

    #[test]
    fn a_second_stroke_paints_over_an_earlier_split() {
        // Two boxes that meet at x = 2 over one triangle: the second paints
        // its half of the triangle the first one split.
        let tri = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]];
        let left = |p: &[Vec3; 3]| {
            let hi = p.iter().map(|v| v[0]).fold(f64::MIN, f64::max);
            let lo = p.iter().map(|v| v[0]).fold(f64::MAX, f64::min);
            if hi <= 2.0 {
                Coverage::Inside
            } else if lo > 2.0 {
                Coverage::Outside
            } else {
                Coverage::Partial
            }
        };
        let right = |p: &[Vec3; 3]| match left(p) {
            Coverage::Inside => Coverage::Outside,
            Coverage::Outside => Coverage::Inside,
            Coverage::Partial => Coverage::Partial,
        };
        let first = paint_triangle(tri, 3, 0, &left, 0.25, 8);
        assert!(matches!(first, PaintTree::Split4(_)));
        let region = FnRegion(right);
        let any = |_: u32| true;
        let second = paint_over(
            tri,
            &first,
            &Brush {
                state: 3,
                region: &region,
                normal: [0.0, 0.0, 1.0],
                max_edge: 0.25,
                max_depth: 8,
                over: &any,
            },
        )
        .unwrap();
        assert_eq!(second, PaintTree::Leaf(3), "both halves now slot 3");
        // Over only state 3: a stroke for slot 4 everywhere leaves 0 alone.
        let only3 = |s: u32| s == 3;
        let everywhere = FnRegion(|_: &[Vec3; 3]| Coverage::Inside);
        let mixed = paint_triangle(tri, 3, 0, &left, 0.25, 8);
        let recolored = paint_over(
            tri,
            &mixed,
            &Brush {
                state: 4,
                region: &everywhere,
                normal: [0.0, 0.0, 1.0],
                max_edge: 0.25,
                max_depth: 8,
                over: &only3,
            },
        )
        .unwrap();
        let mut states = Vec::new();
        recolored.states(&mut states);
        states.sort();
        assert_eq!(states, vec![0, 4]);
    }

    #[test]
    fn areas_add_up_and_name_the_dominant_state() {
        let tri = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]];
        let t = PaintTree::Split4(Box::new([
            PaintTree::Leaf(1),
            PaintTree::Leaf(2),
            PaintTree::Leaf(2),
            PaintTree::Leaf(2),
        ]));
        let mut out = Vec::new();
        t.areas(&tri, &mut out);
        let total: f64 = out.iter().map(|(_, a)| a).sum();
        assert!((total - 2.0).abs() < 1e-12);
        assert_eq!(t.dominant(), 2);
        let other = PaintTree::Other {
            sides: 1,
            special: 0,
            children: vec![PaintTree::Leaf(1), PaintTree::Leaf(2)],
        };
        let wide = FnRegion(|_: &[Vec3; 3]| Coverage::Partial);
        let any = |_: u32| true;
        let b = Brush {
            state: 3,
            region: &wide,
            normal: [0.0, 0.0, 1.0],
            max_edge: 0.1,
            max_depth: 4,
            over: &any,
        };
        assert_eq!(paint_over(tri, &other, &b), Err(UnknownSplit));
    }
}
