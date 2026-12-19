//! A z-buffered, flat-shaded software renderer. Enough for previews and
//! 144 px thumbnails without a GPU.

use slicecraft_application::ports::PreviewRenderer;
use slicecraft_domain::geometry::{cross, dot, length, sub, widen, Vec3};
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::Preview;

/// Where the camera looks from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    /// From the front-right, above.
    #[default]
    Iso,
    Top,
    Front,
    Right,
}

impl View {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "iso" => Some(Self::Iso),
            "top" => Some(Self::Top),
            "front" => Some(Self::Front),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    /// Camera axes: right, up, and towards the viewer.
    fn axes(self) -> (Vec3, Vec3, Vec3) {
        let norm = |v: Vec3| {
            let l = length(v);
            [v[0] / l, v[1] / l, v[2] / l]
        };
        let toward = match self {
            View::Iso => norm([1.0, -1.0, 0.8]),
            View::Top => [0.0, 0.0, 1.0],
            View::Front => [0.0, -1.0, 0.0],
            View::Right => [1.0, 0.0, 0.0],
        };
        let world_up = if self == View::Top {
            [0.0, 1.0, 0.0]
        } else {
            [0.0, 0.0, 1.0]
        };
        let right = norm(cross(world_up, toward));
        let up = cross(toward, right);
        (right, up, toward)
    }
}

/// Renders with a fixed colour and view.
#[derive(Debug, Clone, Copy)]
pub struct SoftwareRenderer {
    pub view: View,
    pub color: [u8; 3],
    pub background: [u8; 3],
}

impl Default for SoftwareRenderer {
    fn default() -> Self {
        Self {
            view: View::Iso,
            color: [90, 170, 230],
            background: [0, 0, 0],
        }
    }
}

impl SoftwareRenderer {
    pub fn render_mesh(&self, mesh: &Mesh, width: u32, height: u32) -> Preview {
        render(mesh, width, height, self, None)
    }
}

impl PreviewRenderer for SoftwareRenderer {
    fn render(&self, mesh: &Mesh, width: u32, height: u32) -> Preview {
        render(mesh, width, height, self, None)
    }
}

/// Render `mesh`. `colors`, when given, has a colour per triangle.
pub fn render(
    mesh: &Mesh,
    width: u32,
    height: u32,
    r: &SoftwareRenderer,
    colors: Option<&[[u8; 3]]>,
) -> Preview {
    let mut out = Preview::blank(width, height);
    for px in out.rgb.chunks_exact_mut(3) {
        px.copy_from_slice(&r.background);
    }
    if mesh.is_empty() || width == 0 || height == 0 {
        return out;
    }
    let (right, up, toward) = r.view.axes();
    let project = |p: Vec3| [dot(p, right), dot(p, up), dot(p, toward)];
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for v in &mesh.vertices {
        let p = project(widen(*v));
        for i in 0..2 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    let margin = 0.06;
    let span = [(hi[0] - lo[0]).max(1e-9), (hi[1] - lo[1]).max(1e-9)];
    let scale = (f64::from(width) * (1.0 - 2.0 * margin) / span[0])
        .min(f64::from(height) * (1.0 - 2.0 * margin) / span[1]);
    let cx = (lo[0] + hi[0]) / 2.0;
    let cy = (lo[1] + hi[1]) / 2.0;
    let screen = |p: Vec3| -> [f64; 3] {
        [
            f64::from(width) / 2.0 + (p[0] - cx) * scale,
            f64::from(height) / 2.0 - (p[1] - cy) * scale,
            p[2],
        ]
    };
    let light = {
        let l = [0.4, 0.3, 1.0];
        let n = length(l);
        [l[0] / n, l[1] / n, l[2] / n]
    };
    let mut depth = vec![f64::NEG_INFINITY; (width * height) as usize];
    for (t, tri) in mesh.triangles.iter().enumerate() {
        let w = tri.map(|i| widen(mesh.vertices[i as usize]));
        let n = cross(sub(w[1], w[0]), sub(w[2], w[0]));
        let nl = length(n);
        if nl == 0.0 {
            continue;
        }
        let n = [n[0] / nl, n[1] / nl, n[2] / nl];
        let facing = dot(n, toward);
        // Two-sided: inward-facing triangles still show, darker.
        let lambert = dot(n, light).abs() * if facing < 0.0 { 0.6 } else { 1.0 };
        let shade = 0.25 + 0.75 * lambert;
        let base = colors.and_then(|c| c.get(t)).copied().unwrap_or(r.color);
        let rgb = base.map(|c| (f64::from(c) * shade).round().clamp(0.0, 255.0) as u8);
        let p = w.map(|v| screen(project(v)));
        fill_triangle(&p, width, height, &mut depth, &mut out.rgb, rgb);
    }
    out
}

fn fill_triangle(
    p: &[[f64; 3]; 3],
    width: u32,
    height: u32,
    depth: &mut [f64],
    rgb: &mut [u8],
    color: [u8; 3],
) {
    let min_x = p
        .iter()
        .map(|v| v[0])
        .fold(f64::INFINITY, f64::min)
        .floor()
        .max(0.0) as i64;
    let max_x = p
        .iter()
        .map(|v| v[0])
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        .min(f64::from(width) - 1.0) as i64;
    let min_y = p
        .iter()
        .map(|v| v[1])
        .fold(f64::INFINITY, f64::min)
        .floor()
        .max(0.0) as i64;
    let max_y = p
        .iter()
        .map(|v| v[1])
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        .min(f64::from(height) - 1.0) as i64;
    let area =
        (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
    if area.abs() < 1e-12 {
        return;
    }
    for y in min_y..=max_y {
        let py = y as f64 + 0.5;
        for x in min_x..=max_x {
            let px = x as f64 + 0.5;
            let w0 = ((p[1][0] - px) * (p[2][1] - py) - (p[2][0] - px) * (p[1][1] - py)) / area;
            let w1 = ((p[2][0] - px) * (p[0][1] - py) - (p[0][0] - px) * (p[2][1] - py)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1e-9 || w1 < -1e-9 || w2 < -1e-9 {
                continue;
            }
            let z = w0 * p[0][2] + w1 * p[1][2] + w2 * p[2][2];
            let i = (y as u32 * width + x as u32) as usize;
            if z > depth[i] {
                depth[i] = z;
                rgb[i * 3..i * 3 + 3].copy_from_slice(&color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cube_fills_the_middle_and_leaves_the_corners() {
        let mesh = Mesh::cuboid([0.0; 3], [10.0; 3]);
        let p = SoftwareRenderer::default().render(&mesh, 64, 64);
        assert_ne!(p.pixel(32, 32), [0, 0, 0]);
        assert_eq!(p.pixel(0, 0), [0, 0, 0]);
        let top = render(
            &mesh,
            32,
            32,
            &SoftwareRenderer {
                view: View::Top,
                ..Default::default()
            },
            None,
        );
        assert_ne!(top.pixel(3, 3), [0, 0, 0]);
    }
}
