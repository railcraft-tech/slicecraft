//! Points, boxes, and affine transforms in millimetres.
//!
//! Model space is right-handed with Z up, as in 3MF and STL. A transform is
//! the 3MF 3x4 matrix: a point is a row vector, `p' = p * M`, so the last row
//! is the translation.

use serde::{Deserialize, Serialize};

pub type Vec3 = [f64; 3];

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn length(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

pub fn widen(p: [f32; 3]) -> Vec3 {
    [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
}

/// An axis-aligned box. An empty box has `min > max`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Bounds {
    /// Lowest X, Y, Z, millimetres.
    pub min: Vec3,
    /// Highest X, Y, Z, millimetres.
    pub max: Vec3,
}

impl Default for Bounds {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl Bounds {
    pub const EMPTY: Self = Self {
        min: [f64::INFINITY; 3],
        max: [f64::NEG_INFINITY; 3],
    };

    pub fn is_empty(&self) -> bool {
        (0..3).any(|i| self.min[i] > self.max[i])
    }

    #[allow(clippy::needless_range_loop)]
    pub fn add(&mut self, p: Vec3) {
        for i in 0..3 {
            self.min[i] = self.min[i].min(p[i]);
            self.max[i] = self.max[i].max(p[i]);
        }
    }

    pub fn union(mut self, other: &Self) -> Self {
        if !other.is_empty() {
            self.add(other.min);
            self.add(other.max);
        }
        self
    }

    pub fn size(&self) -> Vec3 {
        if self.is_empty() {
            return [0.0; 3];
        }
        sub(self.max, self.min)
    }

    pub fn center(&self) -> Vec3 {
        [
            (self.min[0] + self.max[0]) / 2.0,
            (self.min[1] + self.max[1]) / 2.0,
            (self.min[2] + self.max[2]) / 2.0,
        ]
    }
}

/// A 3MF affine transform. `m[row][column]`, rows 0..3 are the linear part
/// and row 3 is the translation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub m: [[f64; 3]; 4],
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self {
        m: [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        ],
    };

    pub fn translation(t: Vec3) -> Self {
        let mut out = Self::IDENTITY;
        out.m[3] = t;
        out
    }

    pub fn scale(s: Vec3) -> Self {
        let mut out = Self::IDENTITY;
        for (i, factor) in s.iter().enumerate() {
            out.m[i][i] = *factor;
        }
        out
    }

    /// Rotation about X, then Y, then Z, in degrees.
    pub fn rotation_deg(angles: Vec3) -> Self {
        let [x, y, z] = angles.map(f64::to_radians);
        let rx = Self::axis(0, x);
        let ry = Self::axis(1, y);
        let rz = Self::axis(2, z);
        rx.then(&ry).then(&rz)
    }

    fn axis(axis: usize, angle: f64) -> Self {
        let (s, c) = angle.sin_cos();
        let mut out = Self::IDENTITY;
        let (a, b) = match axis {
            0 => (1, 2),
            1 => (2, 0),
            _ => (0, 1),
        };
        // Row-vector convention: p' = p * M, so the rotation is transposed.
        out.m[a][a] = c;
        out.m[a][b] = s;
        out.m[b][a] = -s;
        out.m[b][b] = c;
        out
    }

    /// `self` first, then `next`.
    pub fn then(&self, next: &Self) -> Self {
        let mut out = Self::IDENTITY;
        for row in 0..4 {
            for col in 0..3 {
                let mut v = 0.0;
                for k in 0..3 {
                    v += self.m[row][k] * next.m[k][col];
                }
                if row == 3 {
                    v += next.m[3][col];
                }
                out.m[row][col] = v;
            }
        }
        out
    }

    pub fn apply(&self, p: Vec3) -> Vec3 {
        let m = &self.m;
        [
            p[0] * m[0][0] + p[1] * m[1][0] + p[2] * m[2][0] + m[3][0],
            p[0] * m[0][1] + p[1] * m[1][1] + p[2] * m[2][1] + m[3][1],
            p[0] * m[0][2] + p[1] * m[1][2] + p[2] * m[2][2] + m[3][2],
        ]
    }

    /// The transform that undoes this one, when it is not singular.
    pub fn inverse(&self) -> Option<Self> {
        let d = self.determinant();
        if d.abs() < 1e-12 {
            return None;
        }
        let m = &self.m;
        let mut inv = Self::IDENTITY;
        for r in 0..3 {
            for c in 0..3 {
                let (r1, r2) = ((c + 1) % 3, (c + 2) % 3);
                let (c1, c2) = ((r + 1) % 3, (r + 2) % 3);
                inv.m[r][c] = (m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]) / d;
            }
        }
        let t = m[3];
        for c in 0..3 {
            inv.m[3][c] = -(t[0] * inv.m[0][c] + t[1] * inv.m[1][c] + t[2] * inv.m[2][c]);
        }
        Some(inv)
    }

    pub fn determinant(&self) -> f64 {
        let m = &self.m;
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    pub fn is_identity(&self) -> bool {
        self == &Self::IDENTITY
    }

    /// The 3MF attribute text: twelve numbers, row by row.
    pub fn to_3mf(&self) -> String {
        self.m
            .iter()
            .flatten()
            .map(|v| format_number(*v))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn from_3mf(text: &str) -> Option<Self> {
        let values: Vec<f64> = text
            .split_ascii_whitespace()
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        if values.len() != 12 {
            return None;
        }
        let mut out = Self::IDENTITY;
        for (i, v) in values.into_iter().enumerate() {
            out.m[i / 3][i % 3] = v;
        }
        Some(out)
    }
}

/// A number in its shortest form, rounded to 9 decimals.
pub fn format_number(v: f64) -> String {
    let r = (v * 1e9).round() / 1e9;
    if r == 0.0 {
        "0".into()
    } else {
        format!("{r}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9)
    }

    #[test]
    fn rotation_about_z_turns_x_into_y() {
        let r = Transform::rotation_deg([0.0, 0.0, 90.0]);
        assert!(close(r.apply([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]));
        assert!((r.determinant() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn then_applies_left_first() {
        let t = Transform::scale([2.0, 2.0, 2.0]).then(&Transform::translation([1.0, 0.0, 0.0]));
        assert!(close(t.apply([1.0, 1.0, 1.0]), [3.0, 2.0, 2.0]));
    }

    #[test]
    fn inverse_undoes() {
        let t = Transform::rotation_deg([10.0, 20.0, 30.0])
            .then(&Transform::scale([2.0, 1.0, 0.5]))
            .then(&Transform::translation([5.0, -6.0, 7.0]));
        let back = t.then(&t.inverse().unwrap()).apply([1.0, 2.0, 3.0]);
        assert!(close(back, [1.0, 2.0, 3.0]), "{back:?}");
        assert!(Transform::scale([0.0, 1.0, 1.0]).inverse().is_none());
    }

    #[test]
    fn transform_text_round_trips() {
        let t = Transform::rotation_deg([10.0, 20.0, 30.0])
            .then(&Transform::translation([5.0, 6.0, 7.0]));
        let back = Transform::from_3mf(&t.to_3mf()).unwrap();
        let (a, b) = (back.apply([1.0, 2.0, 3.0]), t.apply([1.0, 2.0, 3.0]));
        assert!((0..3).all(|i| (a[i] - b[i]).abs() < 1e-7));
        assert_eq!(Transform::IDENTITY.to_3mf(), "1 0 0 0 1 0 0 0 1 0 0 0");
    }
}
