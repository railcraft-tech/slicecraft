//! How big something should become: a factor, a size along one axis, the
//! longest side, or a box to fit into, and the point that stays put.

use crate::geometry::{Bounds, Transform, Vec3};

const AXES: [&str; 3] = ["X", "Y", "Z"];

/// A wanted size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Resize {
    /// Factors along X, Y, Z. Equal factors keep proportions.
    Factors(Vec3),
    /// This many millimetres along `axis` (0 X, 1 Y, 2 Z); the other axes
    /// follow.
    Axis { axis: usize, mm: f64 },
    /// The longest side becomes this many millimetres.
    Longest(f64),
    /// The largest uniform scale that fits a box of this size.
    Fit(Vec3),
}

impl Resize {
    /// The factors along X, Y, Z that make something of `size` mm the
    /// wanted size.
    pub fn factors(&self, size: Vec3) -> Result<Vec3, String> {
        let positive = |v: f64, what: &str| {
            if v.is_finite() && v > 0.0 {
                Ok(v)
            } else {
                Err(format!("{what} must be above 0, not {v}"))
            }
        };
        match *self {
            Self::Factors(f) => {
                for v in f {
                    positive(v, "a scale factor")?;
                }
                Ok(f)
            }
            Self::Axis { axis, mm } => {
                let mm = positive(mm, "the size")?;
                let along = size[axis];
                if along <= 1e-9 {
                    return Err(format!(
                        "it is flat along {} ({along:.3} mm), so a size along {} cannot be reached by scaling",
                        AXES[axis], AXES[axis]
                    ));
                }
                Ok([mm / along; 3])
            }
            Self::Longest(mm) => {
                let mm = positive(mm, "the size")?;
                let longest = size.iter().fold(0.0f64, |a, v| a.max(*v));
                if longest <= 1e-9 {
                    return Err("it has no size to scale".into());
                }
                Ok([mm / longest; 3])
            }
            Self::Fit(bx) => {
                for v in bx {
                    positive(v, "a box side")?;
                }
                let (f, _) = max_scale(size, bx).ok_or("it has no size to scale")?;
                Ok([f; 3])
            }
        }
    }
}

/// The largest uniform scale at which something of `size` fits in a box of
/// `volume`, and the axis that limits it. `None` for something of no size.
pub fn max_scale(size: Vec3, volume: Vec3) -> Option<(f64, usize)> {
    (0..3)
        .filter(|&a| size[a] > 1e-9)
        .map(|a| (volume[a] / size[a], a))
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// The axis name: X, Y, or Z.
pub fn axis_name(axis: usize) -> &'static str {
    AXES[axis]
}

/// The point that stays where it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pivot {
    /// The middle of the bottom: XY centre, lowest Z. What stands on the bed
    /// stays on the bed, in its place.
    #[default]
    Bottom,
    /// The centre of the bounding box.
    Center,
}

impl Pivot {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim() {
            "bottom" => Ok(Self::Bottom),
            "center" | "centre" => Ok(Self::Center),
            other => Err(format!("pivot '{other}': use bottom or center")),
        }
    }

    pub fn point(self, b: &Bounds) -> Vec3 {
        let c = b.center();
        match self {
            Self::Bottom => [c[0], c[1], b.min[2]],
            Self::Center => c,
        }
    }

    /// The plate transform that scales `b` by `factors` about this pivot.
    pub fn scale(self, b: &Bounds, factors: Vec3) -> Transform {
        Transform::scale_about(self.point(b), factors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factors_keep_proportions_unless_given_three() {
        let size = [142.437, 107.288, 150.0];
        let f = Resize::Axis { axis: 2, mm: 100.0 }.factors(size).unwrap();
        assert!(f.iter().all(|v| (v - 100.0 / 150.0).abs() < 1e-12));
        let f = Resize::Longest(75.0).factors(size).unwrap();
        assert!((f[0] - 0.5).abs() < 1e-12 && f[0] == f[2]);
        // The Saturn 4 Ultra 16K plate: Y limits.
        let f = Resize::Fit([211.68, 118.37, 220.0]).factors(size).unwrap();
        assert!((f[0] - 118.37 / 107.288).abs() < 1e-12);
        assert_eq!(max_scale(size, [211.68, 118.37, 220.0]).unwrap().1, 1);
        assert_eq!(
            Resize::Factors([1.0, 1.0, 2.0]).factors(size).unwrap(),
            [1.0, 1.0, 2.0]
        );
        assert!(Resize::Factors([0.0; 3]).factors(size).is_err());
        let flat = Resize::Axis { axis: 2, mm: 5.0 }
            .factors([10.0, 10.0, 0.0])
            .unwrap_err();
        assert!(flat.contains("flat along Z"), "{flat}");
        assert!(Resize::Longest(5.0).factors([0.0; 3]).is_err());
    }

    #[test]
    fn the_bottom_pivot_keeps_the_footprint_centre_and_the_floor() {
        let b = Bounds {
            min: [10.0, 20.0, 0.0],
            max: [30.0, 40.0, 10.0],
        };
        let after = b.transformed(&Pivot::Bottom.scale(&b, [2.0; 3]));
        assert_eq!(after.min, [0.0, 10.0, 0.0]);
        assert_eq!(after.max, [40.0, 50.0, 20.0]);
        let after = b.transformed(&Pivot::Center.scale(&b, [0.5; 3]));
        assert_eq!(after.center(), b.center());
        assert_eq!(Pivot::parse("centre"), Ok(Pivot::Center));
        assert!(Pivot::parse("top").is_err());
    }
}
