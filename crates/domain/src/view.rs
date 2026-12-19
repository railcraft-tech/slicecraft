//! Views: the directions pictures are taken from and view-based painting
//! looks along, and how view coordinates map to the pixels of a picture.
//!
//! A view has three axes: `right` (u, to the right in the picture), `up`
//! (v, up in the picture), and `toward` (w, towards the viewer). Bigger w is
//! nearer the viewer.

use serde::{Deserialize, Serialize};

use crate::geometry::{cross, dot, length, Vec3};

/// Where the camera looks from.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum View {
    /// From the front-right, above.
    #[default]
    Iso,
    /// From above: u is plate X, v is plate Y.
    Top,
    /// From below: u is -X, v is Y.
    Bottom,
    /// From the front (-Y): u is X, v is Z.
    Front,
    /// From the back (+Y): u is -X, v is Z.
    Back,
    /// From the left (-X): u is -Y, v is Z.
    Left,
    /// From the right (+X): u is Y, v is Z.
    Right,
}

impl View {
    pub const NAMES: &'static str = "iso, top, bottom, front, back, left, or right";

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "iso" => Self::Iso,
            "top" => Self::Top,
            "bottom" => Self::Bottom,
            "front" => Self::Front,
            "back" => Self::Back,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Iso => "iso",
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Front => "front",
            Self::Back => "back",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// Camera axes: right, up, and towards the viewer, all unit length.
    pub fn axes(self) -> (Vec3, Vec3, Vec3) {
        let norm = |v: Vec3| {
            let l = length(v);
            [v[0] / l, v[1] / l, v[2] / l]
        };
        let toward = match self {
            Self::Iso => norm([1.0, -1.0, 0.8]),
            Self::Top => [0.0, 0.0, 1.0],
            Self::Bottom => [0.0, 0.0, -1.0],
            Self::Front => [0.0, -1.0, 0.0],
            Self::Back => [0.0, 1.0, 0.0],
            Self::Left => [-1.0, 0.0, 0.0],
            Self::Right => [1.0, 0.0, 0.0],
        };
        let world_up = if matches!(self, Self::Top | Self::Bottom) {
            [0.0, 1.0, 0.0]
        } else {
            [0.0, 0.0, 1.0]
        };
        let right = norm(cross(world_up, toward));
        let up = cross(toward, right);
        (right, up, toward)
    }

    /// `p` as (u, v, w).
    pub fn project(self, p: Vec3) -> Vec3 {
        let (r, u, t) = self.axes();
        [dot(p, r), dot(p, u), dot(p, t)]
    }

    /// The plate axis (0 X, 1 Y, 2 Z) the view looks along, for the six
    /// axis views.
    pub fn depth_axis(self) -> Option<usize> {
        match self {
            Self::Iso => None,
            Self::Top | Self::Bottom => Some(2),
            Self::Front | Self::Back => Some(1),
            Self::Left | Self::Right => Some(0),
        }
    }

    /// How the picture's axes read in plate terms, for reports.
    pub fn axis_names(self) -> (&'static str, &'static str) {
        match self {
            Self::Iso => ("iso right", "iso up"),
            Self::Top => ("X", "Y"),
            Self::Bottom => ("-X", "Y"),
            Self::Front => ("X", "Z"),
            Self::Back => ("-X", "Z"),
            Self::Left => ("-Y", "Z"),
            Self::Right => ("Y", "Z"),
        }
    }
}

/// How view coordinates map to the pixels of a picture: pixel (x, y) has its
/// top-left corner at `u = origin[0] + x * mm_per_px`,
/// `v = origin[1] - y * mm_per_px`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ViewFrame {
    /// The view the picture is taken from.
    pub view: View,
    /// View coordinates (u, v), mm, of the top-left corner of pixel (0, 0).
    pub origin: [f64; 2],
    /// Millimetres per pixel.
    pub mm_per_px: f64,
    /// Picture width, pixels.
    pub width: u32,
    /// Picture height, pixels.
    pub height: u32,
}

impl ViewFrame {
    /// A frame that fits view coordinates from `lo` to `hi` into the
    /// picture with `margin` (a fraction of the side) on every side.
    pub fn fit(
        view: View,
        lo: [f64; 2],
        hi: [f64; 2],
        width: u32,
        height: u32,
        margin: f64,
    ) -> Self {
        let span = [(hi[0] - lo[0]).max(1e-9), (hi[1] - lo[1]).max(1e-9)];
        let scale = (f64::from(width) * (1.0 - 2.0 * margin) / span[0])
            .min(f64::from(height) * (1.0 - 2.0 * margin) / span[1]);
        let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        Self {
            view,
            origin: [
                c[0] - f64::from(width) / 2.0 / scale,
                c[1] + f64::from(height) / 2.0 / scale,
            ],
            mm_per_px: 1.0 / scale,
            width,
            height,
        }
    }

    /// Picture coordinates (x right, y down, in pixels) of view point (u, v).
    pub fn to_pixel(&self, u: f64, v: f64) -> [f64; 2] {
        [
            (u - self.origin[0]) / self.mm_per_px,
            (self.origin[1] - v) / self.mm_per_px,
        ]
    }

    /// View coordinates of picture point (x, y).
    pub fn to_view(&self, x: f64, y: f64) -> [f64; 2] {
        [
            self.origin[0] + x * self.mm_per_px,
            self.origin[1] - y * self.mm_per_px,
        ]
    }

    /// One line for reports.
    pub fn describe(&self) -> String {
        let (u, v) = self.view.axis_names();
        let far = self.to_view(f64::from(self.width), f64::from(self.height));
        format!(
            "frame: {} view, {}x{} px, {:.4} mm/px, origin [{:.3}, {:.3}]; left to right {u} {:.2}..{:.2}, top to bottom {v} {:.2}..{:.2}",
            self.view.name(),
            self.width,
            self.height,
            self.mm_per_px,
            self.origin[0],
            self.origin[1],
            self.origin[0],
            far[0],
            self.origin[1],
            far[1],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_have_the_documented_axes() {
        let p = [1.0, 2.0, 3.0];
        assert_eq!(View::Front.project(p)[..2], [1.0, 3.0]);
        let b = View::Back.project(p);
        assert!((b[0] + 1.0).abs() < 1e-12 && (b[1] - 3.0).abs() < 1e-12);
        let r = View::Right.project(p);
        assert!((r[0] - 2.0).abs() < 1e-12 && (r[1] - 3.0).abs() < 1e-12);
        let l = View::Left.project(p);
        assert!((l[0] + 2.0).abs() < 1e-12);
        let t = View::Top.project(p);
        assert!((t[0] - 1.0).abs() < 1e-12 && (t[1] - 2.0).abs() < 1e-12);
        let bo = View::Bottom.project(p);
        assert!((bo[0] + 1.0).abs() < 1e-12 && (bo[1] - 2.0).abs() < 1e-12);
        // Towards the viewer: the front view sees low Y nearest.
        assert!(View::Front.project([0.0, -5.0, 0.0])[2] > View::Front.project([0.0, 5.0, 0.0])[2]);
    }

    #[test]
    fn a_frame_maps_both_ways() {
        let f = ViewFrame::fit(View::Front, [0.0, 0.0], [100.0, 50.0], 200, 200, 0.0);
        assert!((f.mm_per_px - 0.5).abs() < 1e-12);
        let [x, y] = f.to_pixel(100.0, 50.0);
        assert!((x - 200.0).abs() < 1e-9, "{x}");
        let [u, v] = f.to_view(x, y);
        assert!((u - 100.0).abs() < 1e-9 && (v - 50.0).abs() < 1e-9);
    }
}
