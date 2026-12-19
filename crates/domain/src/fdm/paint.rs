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

/// Paint a triangle. `classify` says how much of a (sub)triangle the
/// painted region covers. A partly covered triangle is split at its
/// midpoints until its sides are below `max_edge` or `max_depth` is
/// reached; a leaf that is still partly covered takes `state` when its
/// centre is inside, else `outside`.
pub fn paint_triangle(
    corners: [Vec3; 3],
    state: u32,
    outside: u32,
    classify: &dyn Fn(&[Vec3; 3]) -> Coverage,
    max_edge: f64,
    max_depth: u32,
) -> PaintTree {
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
    struct Ctx<'a> {
        state: u32,
        outside: u32,
        classify: &'a dyn Fn(&[Vec3; 3]) -> Coverage,
        max_edge: f64,
        max_depth: u32,
    }
    fn walk(p: [Vec3; 3], depth: u32, ctx: &Ctx<'_>) -> PaintTree {
        match (ctx.classify)(&p) {
            Coverage::Inside => return PaintTree::Leaf(ctx.state),
            Coverage::Outside => return PaintTree::Leaf(ctx.outside),
            Coverage::Partial => {}
        }
        if depth >= ctx.max_depth || longest(&p) <= ctx.max_edge {
            let c = [
                (p[0][0] + p[1][0] + p[2][0]) / 3.0,
                (p[0][1] + p[1][1] + p[2][1]) / 3.0,
                (p[0][2] + p[1][2] + p[2][2]) / 3.0,
            ];
            let inside = (ctx.classify)(&[c, c, c]) == Coverage::Inside;
            return PaintTree::Leaf(if inside { ctx.state } else { ctx.outside });
        }
        let (a, b, c) = (mid(p[0], p[1]), mid(p[1], p[2]), mid(p[2], p[0]));
        let kids = [
            walk([p[0], a, c], depth + 1, ctx),
            walk([a, p[1], b], depth + 1, ctx),
            walk([b, p[2], c], depth + 1, ctx),
            walk([a, b, c], depth + 1, ctx),
        ];
        PaintTree::Split4(Box::new(kids)).simplify()
    }
    let ctx = Ctx {
        state,
        outside,
        classify,
        max_edge: max_edge.max(1e-3),
        max_depth,
    };
    walk(corners, 0, &ctx)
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
}
