//! A z-buffered, flat-shaded software renderer. Enough for previews and
//! 144 px thumbnails without a GPU.
//!
//! Each vertex is projected once. Rows are shared between threads, each
//! drawing every triangle that reaches its band, so no thread needs a
//! picture of its own.

use slicecraft_application::ports::PreviewRenderer;
use slicecraft_domain::geometry::{dot, length, widen, Transform};
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::Preview;
pub use slicecraft_domain::view::View;
use slicecraft_domain::view::ViewFrame;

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

/// One mesh to draw: placed by `transform`, with a colour per triangle or
/// the renderer's colour.
pub struct Item<'a> {
    pub mesh: &'a Mesh,
    pub transform: Transform,
    pub colors: Option<&'a [[u8; 3]]>,
    /// Triangles not to draw (another item draws them in pieces).
    pub hidden: Option<&'a [bool]>,
}

/// Render `mesh`. `colors`, when given, has a colour per triangle.
pub fn render(
    mesh: &Mesh,
    width: u32,
    height: u32,
    r: &SoftwareRenderer,
    colors: Option<&[[u8; 3]]>,
) -> Preview {
    render_items(
        &[Item {
            mesh,
            transform: Transform::IDENTITY,
            colors,
            hidden: None,
        }],
        width,
        height,
        r,
        None,
    )
    .0
}

/// Render `items` in `frame`, or fitted into the picture with a margin
/// when there is none. Returns the picture and the frame it used.
pub fn render_items(
    items: &[Item<'_>],
    width: u32,
    height: u32,
    r: &SoftwareRenderer,
    frame: Option<ViewFrame>,
) -> (Preview, ViewFrame) {
    let mut out = Preview::blank(width, height);
    for px in out.rgb.chunks_exact_mut(3) {
        px.copy_from_slice(&r.background);
    }
    let view = r.view;
    // View coordinates of every vertex, once.
    let projected: Vec<Vec<[f32; 3]>> = items
        .iter()
        .map(|item| {
            let t = &item.transform;
            item.mesh
                .vertices
                .iter()
                .map(|v| {
                    let p = view.project(t.apply(widen(*v)));
                    [p[0] as f32, p[1] as f32, p[2] as f32]
                })
                .collect()
        })
        .collect();
    let frame = frame.unwrap_or_else(|| {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in projected.iter().flatten() {
            for i in 0..2 {
                lo[i] = lo[i].min(f64::from(p[i]));
                hi[i] = hi[i].max(f64::from(p[i]));
            }
        }
        if lo[0] > hi[0] {
            (lo, hi) = ([0.0; 2], [1.0; 2]);
        }
        ViewFrame::fit(view, lo, hi, width, height, 0.06)
    });
    if width == 0 || height == 0 || items.iter().all(|i| i.mesh.is_empty()) {
        return (out, frame);
    }
    let light = {
        let l = [0.4, 0.3, 1.0];
        let n = length(l);
        let world = [l[0] / n, l[1] / n, l[2] / n];
        let (right, up, toward) = view.axes();
        [dot(world, right), dot(world, up), dot(world, toward)]
    };
    let (w, h) = (width as usize, height as usize);
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 16)
        .min(h);
    let band = h.div_ceil(threads);
    let mut depth = vec![f32::NEG_INFINITY; w * h];
    let scale = 1.0 / frame.mm_per_px;
    let (ou, ov) = (frame.origin[0], frame.origin[1]);
    std::thread::scope(|scope| {
        for (k, (rgb, depth)) in out
            .rgb
            .chunks_mut(band * w * 3)
            .zip(depth.chunks_mut(band * w))
            .enumerate()
        {
            let projected = &projected;
            scope.spawn(move || {
                let y0 = k * band;
                let y1 = y0 + depth.len() / w;
                for (item, points) in items.iter().zip(projected) {
                    for (t, tri) in item.mesh.triangles.iter().enumerate() {
                        if item.hidden.is_some_and(|h| h.get(t) == Some(&true)) {
                            continue;
                        }
                        let q = tri.map(|i| points[i as usize]);
                        let p = q.map(|v| {
                            [
                                ((f64::from(v[0]) - ou) * scale) as f32,
                                ((ov - f64::from(v[1])) * scale) as f32,
                                v[2],
                            ]
                        });
                        let min_y = p[0][1].min(p[1][1]).min(p[2][1]);
                        let max_y = p[0][1].max(p[1][1]).max(p[2][1]);
                        if max_y < y0 as f32 || min_y >= y1 as f32 {
                            continue;
                        }
                        // The normal in view coordinates.
                        let a = [q[1][0] - q[0][0], q[1][1] - q[0][1], q[1][2] - q[0][2]];
                        let b = [q[2][0] - q[0][0], q[2][1] - q[0][1], q[2][2] - q[0][2]];
                        let n = [
                            f64::from(a[1] * b[2] - a[2] * b[1]),
                            f64::from(a[2] * b[0] - a[0] * b[2]),
                            f64::from(a[0] * b[1] - a[1] * b[0]),
                        ];
                        let nl = length(n);
                        if nl == 0.0 {
                            continue;
                        }
                        let n = [n[0] / nl, n[1] / nl, n[2] / nl];
                        // Two-sided: inward-facing triangles still show, darker.
                        let lambert = dot(n, light).abs() * if n[2] < 0.0 { 0.6 } else { 1.0 };
                        let shade = 0.25 + 0.75 * lambert;
                        let base = item
                            .colors
                            .and_then(|c| c.get(t))
                            .copied()
                            .unwrap_or(r.color);
                        let color =
                            base.map(|c| (f64::from(c) * shade).round().clamp(0.0, 255.0) as u8);
                        fill_triangle(&p, w, y0, y1, depth, rgb, color);
                    }
                }
            });
        }
    });
    (out, frame)
}

fn fill_triangle(
    p: &[[f32; 3]; 3],
    width: usize,
    y0: usize,
    y1: usize,
    depth: &mut [f32],
    rgb: &mut [u8],
    color: [u8; 3],
) {
    let min_x = p[0][0].min(p[1][0]).min(p[2][0]).floor().max(0.0);
    let max_x = p[0][0]
        .max(p[1][0])
        .max(p[2][0])
        .ceil()
        .min(width as f32 - 1.0);
    let min_y = p[0][1].min(p[1][1]).min(p[2][1]).floor().max(y0 as f32);
    let max_y = p[0][1]
        .max(p[1][1])
        .max(p[2][1])
        .ceil()
        .min(y1 as f32 - 1.0);
    if min_x > max_x || min_y > max_y {
        return;
    }
    let area =
        (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
    // Written so that NaN fails it too: its box clamps to the whole band.
    if !(area.abs() >= 1e-12 && area.is_finite()) {
        return;
    }
    for y in min_y as usize..=max_y as usize {
        let py = y as f32 + 0.5;
        for x in min_x as usize..=max_x as usize {
            let px = x as f32 + 0.5;
            let w0 = ((p[1][0] - px) * (p[2][1] - py) - (p[2][0] - px) * (p[1][1] - py)) / area;
            let w1 = ((p[2][0] - px) * (p[0][1] - py) - (p[0][0] - px) * (p[2][1] - py)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1e-6 || w1 < -1e-6 || w2 < -1e-6 {
                continue;
            }
            let z = w0 * p[0][2] + w1 * p[1][2] + w2 * p[2][2];
            let i = (y - y0) * width + x;
            if z > depth[i] {
                depth[i] = z;
                rgb[i * 3..i * 3 + 3].copy_from_slice(&color);
            }
        }
    }
}

/// `p` shrunk to `width` x `height` by averaging the pixels under each
/// new one.
#[allow(clippy::needless_range_loop)]
pub fn downscale(p: &Preview, width: u32, height: u32) -> Preview {
    let mut out = Preview::blank(width, height);
    if p.width == 0 || p.height == 0 || width == 0 || height == 0 {
        return out;
    }
    let fx = f64::from(p.width) / f64::from(width);
    let fy = f64::from(p.height) / f64::from(height);
    for y in 0..height {
        let sy0 = (f64::from(y) * fy) as u32;
        let sy1 = ((f64::from(y + 1) * fy).ceil() as u32).clamp(sy0 + 1, p.height);
        for x in 0..width {
            let sx0 = (f64::from(x) * fx) as u32;
            let sx1 = ((f64::from(x + 1) * fx).ceil() as u32).clamp(sx0 + 1, p.width);
            let mut sum = [0u32; 3];
            let mut n = 0;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let c = p.pixel(sx, sy);
                    for i in 0..3 {
                        sum[i] += u32::from(c[i]);
                    }
                    n += 1;
                }
            }
            let i = ((y * width + x) * 3) as usize;
            for k in 0..3 {
                out.rgb[i + k] = ((sum[k] + n / 2) / n) as u8;
            }
        }
    }
    out
}

/// 3 x 5 digits, a minus sign and a point, one row per byte (bit 2 left).
fn glyph(c: char) -> Option<[u8; 5]> {
    Some(match c {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 1, 1],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        '-' => [0, 0, 7, 0, 0],
        '.' => [0, 0, 0, 0, 2],
        _ => return None,
    })
}

#[allow(clippy::needless_range_loop)]
fn blend(p: &mut Preview, x: i64, y: i64, color: [u8; 3], alpha: f64) {
    if x < 0 || y < 0 || x >= i64::from(p.width) || y >= i64::from(p.height) {
        return;
    }
    let i = ((y as u32 * p.width + x as u32) * 3) as usize;
    for k in 0..3 {
        let old = f64::from(p.rgb[i + k]);
        p.rgb[i + k] = (old + (f64::from(color[k]) - old) * alpha).round() as u8;
    }
}

fn text(p: &mut Preview, x: i64, y: i64, s: &str, scale: i64) {
    let mut cx = x;
    for c in s.chars() {
        if let Some(g) = glyph(c) {
            // A light box behind, then the glyph.
            for (row, bits) in g.iter().enumerate() {
                for col in 0..3 {
                    let on = bits >> (2 - col) & 1 == 1;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let (px, py) = (cx + col * scale + dx, y + row as i64 * scale + dy);
                            if on {
                                blend(p, px, py, [20, 20, 120], 1.0);
                            } else {
                                blend(p, px, py, [255, 255, 255], 0.7);
                            }
                        }
                    }
                }
            }
        }
        cx += 4 * scale;
    }
}

fn label(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map_or(s.clone(), str::to_string)
}

/// Lines every `spacing` mm of view coordinates, labelled in millimetres
/// along the top (u) and the left (v) edge.
pub fn draw_grid(p: &mut Preview, frame: &ViewFrame, spacing: f64) {
    if spacing <= 0.0 || frame.mm_per_px <= 0.0 {
        return;
    }
    // At least 6 px between lines.
    let spacing = spacing.max(frame.mm_per_px * 6.0);
    let scale = (i64::from(p.width.max(p.height)) / 400).clamp(1, 4);
    let line = [40, 60, 200];
    let far = frame.to_view(f64::from(p.width), f64::from(p.height));
    let (u0, u1) = (frame.origin[0], far[0]);
    let mut u = (u0 / spacing).ceil() * spacing;
    while u <= u1 {
        let x = frame.to_pixel(u, 0.0)[0].floor() as i64;
        for y in 0..i64::from(p.height) {
            blend(p, x, y, line, 0.35);
        }
        text(p, x + 2, 2, &label(u), scale);
        u += spacing;
    }
    let (v1, v0) = (frame.origin[1], far[1]);
    let mut v = (v0 / spacing).ceil() * spacing;
    while v <= v1 {
        let y = frame.to_pixel(0.0, v)[1].floor() as i64;
        for x in 0..i64::from(p.width) {
            blend(p, x, y, line, 0.35);
        }
        text(p, 2, y + 2, &label(v), scale);
        v += spacing;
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

    #[test]
    fn a_given_frame_puts_the_model_where_it_says() {
        // A 10 mm cube seen from the front in a frame of 0.5 mm per pixel
        // whose origin is (-5, 15): the cube spans pixels 10..30.
        let mesh = Mesh::cuboid([0.0; 3], [10.0; 3]);
        let frame = ViewFrame {
            view: View::Front,
            origin: [-5.0, 15.0],
            mm_per_px: 0.5,
            width: 40,
            height: 40,
        };
        let r = SoftwareRenderer {
            view: View::Front,
            ..Default::default()
        };
        let (p, used) = render_items(
            &[Item {
                mesh: &mesh,
                transform: Transform::IDENTITY,
                colors: None,
                hidden: None,
            }],
            40,
            40,
            &r,
            Some(frame),
        );
        assert_eq!(used, frame);
        assert_ne!(p.pixel(11, 11), [0, 0, 0]);
        assert_ne!(p.pixel(28, 28), [0, 0, 0]);
        assert_eq!(p.pixel(9, 20), [0, 0, 0]);
        assert_eq!(p.pixel(31, 20), [0, 0, 0]);
        let small = downscale(&p, 10, 10);
        assert_eq!(small.width, 10);
        let mut gridded = p.clone();
        draw_grid(&mut gridded, &frame, 5.0);
        assert_ne!(gridded.rgb, p.rgb);
    }
}
