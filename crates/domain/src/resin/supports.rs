//! Resin supports: where a model needs holding up, and the trees that hold
//! it.
//!
//! The approach follows the one PrusaSlicer's SLA supports describe, written
//! afresh: support points where the model starts in mid-air (local minima,
//! and islands found by slicing, followed upward), over overhanging faces
//! (densest on the flattest, sparser up to 75 degrees, and along their
//! outlines), never where solid lies under the surface; a head at each
//! point (a cone whose thin end touches the model, searched for within 45
//! degrees of straight down); then a tree, built from the highest node
//! down, in which branches merge where their downward cones meet (shortest
//! legs first), thicken as they get longer, step aside around the model,
//! and stand on the model only when nothing else reaches and the load is
//! small; trunks stand on a pad.
//!
//! Every piece is a closed mesh. The pieces overlap and are never joined:
//! the rasteriser fills their union.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::geometry::{closest_on_triangle, cross, dot, length, sub, Vec3};
use crate::mesh::{topology, Mesh};

/// How supports are made. Lengths in millimetres, angles in degrees.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SupportSettings {
    /// Diameter where a tip touches the model.
    pub tip_diameter: f64,
    /// Length of a head, from the model to where its branch starts.
    pub tip_length: f64,
    /// How far a tip reaches into the model, so it holds.
    pub penetration: f64,
    /// Diameter of a branch; trunks grow up to `max_diameter` as branches join and lengthen.
    pub pillar_diameter: f64,
    /// The thickest a trunk grows.
    pub max_diameter: f64,
    /// Diameter of a trunk's foot on the pad.
    pub base_diameter: f64,
    /// Distance between support points on the flattest overhanging faces; steeper faces get them further apart.
    pub spacing: f64,
    /// Faces flatter than this, from horizontal, facing down, get support points at `spacing`; faces up to 75 degrees get sparser ones.
    pub overhang_angle: f64,
    /// Branches lean at most this far from vertical.
    pub branch_angle: f64,
    /// The longest leg of a join between two branches.
    pub merge_distance: f64,
    /// Gap kept between a branch and the model.
    pub clearance: f64,
    /// Height of the model's lowest point above the pad.
    pub lift: f64,
    /// Pad thickness; 0 means no pad, trunks stand on the plate.
    pub pad_thickness: f64,
    /// How far the pad reaches past the outermost trunk feet.
    pub pad_margin: f64,
    /// Sides of a branch's cross-section.
    pub sides: usize,
}

/// Settings for a kind of model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportPreset {
    /// Small, delicate models: thin tips far apart.
    Light,
    #[default]
    Medium,
    /// Big, heavy parts: thick tips close together.
    Heavy,
}

impl Default for SupportSettings {
    fn default() -> Self {
        Self::preset(SupportPreset::default())
    }
}

/// The steepest faces, from horizontal, that get support points.
const STEEP: f64 = 75.0;
/// How much a branch's radius grows per millimetre of its length.
const WIDENING: f64 = 0.02;
/// A branch carrying more heads than this does not stand on the model
/// while a way down can be found.
const MODEL_LOAD: usize = 10;
/// The longest leaning branch a detour may make, mm.
const MAX_BRIDGE: f64 = 15.0;
/// Positions listed in the stats, at most.
const LISTED: usize = 50;

impl SupportSettings {
    pub fn preset(preset: SupportPreset) -> Self {
        let (tip, pillar, spacing, angle) = match preset {
            SupportPreset::Light => (0.3, 0.8, 2.6, 35.0),
            SupportPreset::Medium => (0.4, 1.1, 2.0, 40.0),
            SupportPreset::Heavy => (0.55, 1.5, 1.5, 45.0),
        };
        Self {
            tip_diameter: tip,
            tip_length: 2.0,
            penetration: 0.2,
            pillar_diameter: pillar,
            max_diameter: pillar * 2.0,
            base_diameter: pillar * 3.5,
            spacing,
            overhang_angle: angle,
            branch_angle: 40.0,
            merge_distance: 6.0,
            clearance: 0.6,
            lift: 5.0,
            pad_thickness: 1.2,
            pad_margin: 2.0,
            sides: 8,
        }
    }

    /// Set one value by name, as `resin_supports set` takes it. Setting
    /// `pillar_diameter` scales `max_diameter` and `base_diameter` with it;
    /// set those after it to change them too.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let mut next = self.clone();
        next.apply(key, value)?;
        next.check()?;
        *self = next;
        Ok(())
    }

    fn apply(&mut self, key: &str, value: &str) -> Result<(), String> {
        let v: f64 = value
            .trim()
            .parse()
            .map_err(|_| format!("{key} = '{value}' is not a number"))?;
        if !v.is_finite() {
            return Err(format!("{key} = '{value}' is not a finite number"));
        }
        let slot = match key {
            "tip_diameter" => &mut self.tip_diameter,
            "tip_length" => &mut self.tip_length,
            "penetration" => &mut self.penetration,
            "pillar_diameter" => {
                if self.pillar_diameter > 0.0 && v > 0.0 {
                    let k = v / self.pillar_diameter;
                    self.max_diameter *= k;
                    self.base_diameter *= k;
                }
                &mut self.pillar_diameter
            }
            "max_diameter" => &mut self.max_diameter,
            "base_diameter" => &mut self.base_diameter,
            "spacing" => &mut self.spacing,
            "overhang_angle" => &mut self.overhang_angle,
            "branch_angle" => &mut self.branch_angle,
            "merge_distance" => &mut self.merge_distance,
            "clearance" => &mut self.clearance,
            "lift" => &mut self.lift,
            "pad_thickness" => &mut self.pad_thickness,
            "pad_margin" => &mut self.pad_margin,
            "sides" => {
                self.sides = (v.round().max(0.0) as usize).clamp(4, 32);
                return Ok(());
            }
            other => return Err(format!(
                "unknown support setting '{other}'. Settings: tip_diameter, tip_length, penetration, pillar_diameter, max_diameter, base_diameter, spacing, overhang_angle, branch_angle, merge_distance, clearance, lift, pad_thickness, pad_margin, sides"
            )),
        };
        *slot = v;
        Ok(())
    }

    /// The lowest `lift` that leaves room under the model for a head and a
    /// trunk's foot.
    pub fn min_lift(&self) -> f64 {
        // The shortest head, a trunk's foot, and the branch's radius.
        self.tip_length * 0.6 + self.base_diameter * 0.4 + self.pillar_diameter / 2.0
    }

    pub fn check(&self) -> Result<(), String> {
        let all = [
            ("tip_diameter", self.tip_diameter),
            ("tip_length", self.tip_length),
            ("penetration", self.penetration),
            ("pillar_diameter", self.pillar_diameter),
            ("max_diameter", self.max_diameter),
            ("base_diameter", self.base_diameter),
            ("spacing", self.spacing),
            ("overhang_angle", self.overhang_angle),
            ("branch_angle", self.branch_angle),
            ("merge_distance", self.merge_distance),
            ("clearance", self.clearance),
            ("lift", self.lift),
            ("pad_thickness", self.pad_thickness),
            ("pad_margin", self.pad_margin),
        ];
        for (k, v) in all {
            if !v.is_finite() {
                return Err(format!("{k} must be a finite number"));
            }
        }
        for (k, v) in [
            ("tip_diameter", self.tip_diameter),
            ("tip_length", self.tip_length),
            ("pillar_diameter", self.pillar_diameter),
            ("merge_distance", self.merge_distance),
        ] {
            if v <= 0.0 {
                return Err(format!("{k} must be above 0"));
            }
        }
        if self.spacing < 0.3 {
            return Err("spacing must be at least 0.3 mm".into());
        }
        if self.tip_diameter > self.pillar_diameter {
            return Err("tip_diameter cannot be larger than pillar_diameter".into());
        }
        if self.max_diameter < self.pillar_diameter || self.base_diameter < self.pillar_diameter {
            return Err("max_diameter and base_diameter cannot be below pillar_diameter".into());
        }
        if !(5.0..=80.0).contains(&self.branch_angle) {
            return Err("branch_angle must be 5 to 80 degrees".into());
        }
        if !(0.0..=STEEP).contains(&self.overhang_angle) {
            return Err(format!("overhang_angle must be 0 to {STEEP} degrees"));
        }
        if self.penetration < 0.0
            || self.pad_thickness < 0.0
            || self.clearance < 0.0
            || self.pad_margin < 0.0
        {
            return Err(
                "penetration, pad_thickness, pad_margin, and clearance cannot be negative".into(),
            );
        }
        if self.lift < self.min_lift() {
            return Err(format!(
                "lift {} leaves no room for a head and a foot under the model: at least {:.2} mm with these settings",
                self.lift,
                self.min_lift()
            ));
        }
        Ok(())
    }

    fn pillar_r(&self) -> f64 {
        self.pillar_diameter / 2.0
    }
}

/// Why a support point is where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PointKind {
    /// A point lower than everything around it.
    Minimum,
    /// An island the slicing found.
    Island,
    /// Spread over an overhanging face.
    Overhang,
    /// Given by the caller.
    Given,
}

impl PointKind {
    fn slot(self) -> usize {
        match self {
            Self::Minimum => 0,
            Self::Island => 1,
            Self::Overhang => 2,
            Self::Given => 3,
        }
    }
}

/// A support point on the model's surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SupportPoint {
    pub at: Vec3,
    /// The surface's outward normal there.
    pub normal: Vec3,
    pub kind: PointKind,
}

/// What a support run made.
#[derive(Debug, Clone, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct SupportStats {
    /// Support points that got a support, all kinds.
    pub points: usize,
    /// Of those, at local minima.
    pub minima: usize,
    /// Of those, at islands found by slicing.
    pub islands: usize,
    /// Of those, spread over overhangs.
    pub overhangs: usize,
    /// Of those, given by the caller.
    pub given: usize,
    /// Points dropped because no head fits there (in a narrow gap).
    pub dropped: usize,
    /// Places where two branches join.
    pub merges: usize,
    /// Trunks standing on the pad (or plate).
    pub trunks: usize,
    /// Branches that end on the model, because nothing else reaches.
    pub on_model: usize,
    /// Branches that stepped aside around the model.
    pub detours: usize,
    /// Branches that touch the model on their way down (stand on what is below, or reach the pad) because no clear way was found.
    pub forced: usize,
    /// Triangles of the support mesh.
    pub triangles: usize,
    /// Where points were dropped, plate mm, at most 50.
    pub dropped_at: Vec<Vec3>,
    /// Where branches stand on the model, plate mm, at most 50.
    pub on_model_at: Vec<Vec3>,
}

fn note(list: &mut Vec<Vec3>, p: Vec3) {
    if list.len() < LISTED {
        list.push(p.map(|c| (c * 100.0).round() / 100.0));
    }
}

/// Support points for `mesh`: the `must` points first (kept unless solid
/// lies under them, except given ones), then points along the outlines of
/// overhanging regions, then inside them, lowest first. A face facing down
/// flatter than `angle` degrees from horizontal gets points `spacing`
/// apart; steeper faces, up to 75 degrees, get them up to three times
/// further apart. A point is never closer to an earlier one than its own
/// spacing (a quarter of it for `must` points). Once `stop` says so it
/// returns with the points it has.
pub fn support_points(
    index: &ModelIndex<'_>,
    must: &[SupportPoint],
    spacing: f64,
    angle: f64,
    stop: &dyn Fn() -> bool,
) -> Vec<SupportPoint> {
    let mesh = index.mesh;
    let flat_cos = angle.clamp(0.0, STEEP).to_radians().cos();
    let steep_cos = STEEP.to_radians().cos();
    let mut rng = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    // Each overhanging triangle and the spacing its slope asks for, in the
    // mesh's order: the points drawn below must be the same every run.
    let mut overhang: Vec<(u32, f64)> = Vec::new();
    for t in 0..mesh.triangles.len() {
        let p = mesh.corners(t);
        let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let l = length(n);
        if l == 0.0 {
            continue;
        }
        let down = -n[2] / l;
        if down <= steep_cos {
            continue;
        }
        // 0 at the flat limit (or flatter), 1 at 75 degrees.
        let k = if down >= flat_cos {
            0.0
        } else {
            (flat_cos - down) / (flat_cos - steep_cos)
        };
        overhang.push((t as u32, spacing * (1.0 + 2.0 * k)));
    }
    let normal_of = |t: usize| {
        let p = mesh.corners(t);
        let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let l = length(n).max(1e-12);
        n.map(|c| c / l)
    };
    // Outlines: edges of overhanging triangles not shared with another one.
    let mut outline = Vec::new();
    for (a, b, t) in topology::outline(&mesh.triangles, overhang.iter().map(|o| o.0)) {
        let at = overhang
            .binary_search_by_key(&t, |o| o.0)
            .expect("an outline edge is an overhanging triangle's");
        let sp = overhang[at].1;
        let (pa, pb) = (
            mesh.vertices[a as usize].map(f64::from),
            mesh.vertices[b as usize].map(f64::from),
        );
        let c = {
            let q = mesh.corners(t as usize);
            [0, 1, 2].map(|i| (q[0][i] + q[1][i] + q[2][i]) / 3.0)
        };
        let len = length(sub(pb, pa));
        let steps = (len / (sp * 0.6)).ceil().max(1.0) as usize;
        for k in 0..=steps {
            let e = [0, 1, 2].map(|i| pa[i] + (pb[i] - pa[i]) * k as f64 / steps as f64);
            // A little inside the outline, towards the triangle's middle.
            let to_c = sub(c, e);
            let d = length(to_c);
            let step = 0.3f64.min(d * 0.5);
            let at = if d > 0.0 {
                [0, 1, 2].map(|i| e[i] + to_c[i] / d * step)
            } else {
                e
            };
            outline.push((
                SupportPoint {
                    at,
                    normal: normal_of(t as usize),
                    kind: PointKind::Overhang,
                },
                sp,
            ));
        }
    }
    // Inside: about four candidates per spacing square, so greedy picking
    // spreads them evenly.
    let mut inner = Vec::new();
    for &(t, sp) in &overhang {
        let p = mesh.corners(t as usize);
        let area = length(cross(sub(p[1], p[0]), sub(p[2], p[0]))) / 2.0;
        let expected = area * 4.0 / (sp * sp);
        let mut count = expected.floor() as usize;
        if random() < expected.fract() {
            count += 1;
        }
        let normal = normal_of(t as usize);
        for _ in 0..count {
            let (mut u, mut v) = (random(), random());
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            let at = [0, 1, 2].map(|i| p[0][i] + (p[1][i] - p[0][i]) * u + (p[2][i] - p[0][i]) * v);
            inner.push((
                SupportPoint {
                    at,
                    normal,
                    kind: PointKind::Overhang,
                },
                sp,
            ));
        }
    }
    let by_z = |a: &(SupportPoint, f64), b: &(SupportPoint, f64)| a.0.at[2].total_cmp(&b.0.at[2]);
    outline.sort_by(by_z);
    inner.sort_by(by_z);
    // Over solid (a dimple in a top face, a shell inside another) a point
    // holds nothing up.
    let open = |p: &SupportPoint| {
        p.kind == PointKind::Given || !index.inside([p.at[0], p.at[1], p.at[2] - 0.05])
    };
    let cell = spacing * 3.0;
    let key = |p: Vec3| p.map(|c| (c / cell).floor() as i64);
    let mut grid: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    let mut taken: Vec<SupportPoint> = Vec::new();
    let near = |grid: &HashMap<[i64; 3], Vec<usize>>, taken: &[SupportPoint], p: Vec3, d: f64| {
        let c = key(p);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = grid.get(&[c[0] + dx, c[1] + dy, c[2] + dz]) {
                        if list.iter().any(|&i| length(sub(taken[i].at, p)) < d) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    };
    let musts = must.iter().map(|p| (*p, spacing * 0.25));
    for (p, d) in musts.chain(outline).chain(inner) {
        if stop() {
            break;
        }
        if near(&grid, &taken, p.at, d) || !open(&p) {
            continue;
        }
        grid.entry(key(p.at)).or_default().push(taken.len());
        taken.push(p);
    }
    taken
}

/// Triangles by the cells of a grid over XY, each cell's sorted by their
/// lowest Z, for asking what is near a line or a point at some height.
pub struct ModelIndex<'m> {
    mesh: &'m Mesh,
    lo: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    start: Vec<u32>,
    items: Vec<u32>,
    /// The lowest Z of `items`, alongside.
    item_zmin: Vec<f32>,
    /// The tallest triangle in each cell.
    span: Vec<f32>,
    zmax: Vec<f32>,
}

impl<'m> ModelIndex<'m> {
    pub fn new(mesh: &'m Mesh) -> Self {
        let b = mesh.bounds();
        let span_xy = (b.max[0] - b.min[0]).max(b.max[1] - b.min[1]).max(1e-3);
        let cell = (span_xy / 512.0).max(0.5);
        let nx = ((b.max[0] - b.min[0]) / cell).ceil() as usize + 1;
        let ny = ((b.max[1] - b.min[1]) / cell).ceil() as usize + 1;
        let lo = [b.min[0], b.min[1]];
        let range = |t: &[u32; 3]| {
            let p = t.map(|i| mesh.vertices[i as usize]);
            let (x0, x1) = (
                p[0][0].min(p[1][0]).min(p[2][0]),
                p[0][0].max(p[1][0]).max(p[2][0]),
            );
            let (y0, y1) = (
                p[0][1].min(p[1][1]).min(p[2][1]),
                p[0][1].max(p[1][1]).max(p[2][1]),
            );
            let c = |v: f32, o: f64, n: usize| {
                (((f64::from(v) - o) / cell).floor().max(0.0) as usize).min(n - 1)
            };
            (
                c(x0, lo[0], nx),
                c(x1, lo[0], nx),
                c(y0, lo[1], ny),
                c(y1, lo[1], ny),
            )
        };
        let mut zmin = Vec::with_capacity(mesh.triangles.len());
        let mut zmax = Vec::with_capacity(mesh.triangles.len());
        for t in &mesh.triangles {
            let z = t.map(|i| mesh.vertices[i as usize][2]);
            zmin.push(z[0].min(z[1]).min(z[2]));
            zmax.push(z[0].max(z[1]).max(z[2]));
        }
        let mut count = vec![0u32; nx * ny + 1];
        for t in &mesh.triangles {
            let (x0, x1, y0, y1) = range(t);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    count[y * nx + x + 1] += 1;
                }
            }
        }
        for i in 0..nx * ny {
            count[i + 1] += count[i];
        }
        let start = count.clone();
        let mut fill = count;
        let mut items = vec![0u32; *start.last().unwrap_or(&0) as usize];
        for (k, t) in mesh.triangles.iter().enumerate() {
            let (x0, x1, y0, y1) = range(t);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let c = y * nx + x;
                    items[fill[c] as usize] = k as u32;
                    fill[c] += 1;
                }
            }
        }
        let mut span = vec![0f32; nx * ny];
        for c in 0..nx * ny {
            let cell_items = &mut items[start[c] as usize..start[c + 1] as usize];
            cell_items.sort_unstable_by(|a, b| zmin[*a as usize].total_cmp(&zmin[*b as usize]));
            span[c] = cell_items
                .iter()
                .map(|&t| zmax[t as usize] - zmin[t as usize])
                .fold(0.0, f32::max);
        }
        let item_zmin = items.iter().map(|&t| zmin[t as usize]).collect();
        Self {
            mesh,
            lo,
            cell,
            nx,
            ny,
            start,
            items,
            item_zmin,
            span,
            zmax,
        }
    }

    pub fn mesh(&self) -> &Mesh {
        self.mesh
    }

    /// Triangles whose cells come within `r` of (x, y) and whose Z range
    /// meets `zlo..=zhi`. `f` returns true to stop.
    fn around(
        &self,
        x: f64,
        y: f64,
        r: f64,
        zlo: f64,
        zhi: f64,
        mut f: impl FnMut(u32) -> bool,
    ) -> bool {
        if x + r < self.lo[0]
            || y + r < self.lo[1]
            || x - r > self.lo[0] + self.cell * self.nx as f64
            || y - r > self.lo[1] + self.cell * self.ny as f64
        {
            return false;
        }
        let c = |v: f64, o: f64, n: usize| {
            ((v - o) / self.cell).floor().clamp(0.0, (n - 1) as f64) as usize
        };
        let (x0, x1) = (c(x - r, self.lo[0], self.nx), c(x + r, self.lo[0], self.nx));
        let (y0, y1) = (c(y - r, self.lo[1], self.ny), c(y + r, self.lo[1], self.ny));
        let (zlo32, zhi32) = (zlo.max(-1e30) as f32, zhi.min(1e30) as f32);
        for cy in y0..=y1 {
            for cx in x0..=x1 {
                let i = cy * self.nx + cx;
                let (s, e) = (self.start[i] as usize, self.start[i + 1] as usize);
                let zs = &self.item_zmin[s..e];
                let from = zs.partition_point(|&z| z < zlo32 - self.span[i]);
                for (k, &z) in zs.iter().enumerate().skip(from) {
                    if z > zhi32 {
                        break;
                    }
                    let t = self.items[s + k];
                    if self.zmax[t as usize] < zlo32 {
                        continue;
                    }
                    if f(t) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// The highest point of the model within `r` of the vertical line at
    /// (x, y), between `low` and `high`.
    pub fn highest_below(&self, x: f64, y: f64, high: f64, low: f64, r: f64) -> Option<f64> {
        let mut best: Option<f64> = None;
        self.around(x, y, r, low, high, |t| {
            if let Some((zl, zh)) = disk_z_range(&self.mesh.corners(t as usize), x, y, r) {
                if zl <= high && zh >= low {
                    let top = zh.min(high);
                    if best.is_none_or(|b| top > b) {
                        best = Some(top);
                    }
                }
            }
            false
        });
        best
    }

    /// Whether the model comes within `r` of the vertical line at (x, y)
    /// between `low` and `high`: [`Self::highest_below`] that stops at the
    /// first hit.
    pub fn blocked(&self, x: f64, y: f64, high: f64, low: f64, r: f64) -> bool {
        self.around(x, y, r, low, high, |t| {
            disk_z_range(&self.mesh.corners(t as usize), x, y, r)
                .is_some_and(|(zl, zh)| zl <= high && zh >= low)
        })
    }

    /// Whether the segment `a`..`b`, thickened to radius `r`, stays clear of
    /// the model.
    pub fn clear(&self, a: Vec3, b: Vec3, r: f64) -> bool {
        let d = sub(b, a);
        let len = length(d);
        if len < 1e-9 {
            return !self.around(a[0], a[1], r, a[2] - r, a[2] + r, |t| {
                length(sub(
                    a,
                    closest_on_triangle(a, &self.mesh.corners(t as usize)),
                )) < r
            });
        }
        // A vertical segment: exactly, by the triangle's heights over the disk.
        if d[0].abs() < 1e-9 && d[1].abs() < 1e-9 {
            let (low, high) = (a[2].min(b[2]), a[2].max(b[2]));
            return !self.blocked(a[0], a[1], high, low, r);
        }
        let steps = (len / (r * 0.75).max(0.05)).ceil().max(1.0) as usize;
        for k in 0..=steps {
            let t = k as f64 / steps as f64;
            let q = [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t];
            let hit = self.around(q[0], q[1], r, q[2] - r, q[2] + r, |tri| {
                length(sub(
                    q,
                    closest_on_triangle(q, &self.mesh.corners(tri as usize)),
                )) < r
            });
            if hit {
                return false;
            }
        }
        true
    }

    /// The first surface straight below `p`: its height.
    pub fn down(&self, p: Vec3) -> Option<f64> {
        let mut best: Option<f64> = None;
        self.around(p[0], p[1], 0.0, f64::NEG_INFINITY, p[2], |t| {
            if let Some(z) = vertical_hit(p[0], p[1], &self.mesh.corners(t as usize)) {
                if z <= p[2] && best.is_none_or(|b| z > b) {
                    best = Some(z);
                }
            }
            false
        });
        best
    }

    /// Whether `p` is inside the model: surfaces crossed straight down from
    /// it, those facing down counted in, those facing up out, add up to
    /// more than nothing.
    pub fn inside(&self, p: Vec3) -> bool {
        // Off any vertex or edge the line would cross twice.
        let (x, y) = (p[0] + 1.37e-5, p[1] + 2.11e-5);
        let mut winding = 0i32;
        self.around(x, y, 0.0, f64::NEG_INFINITY, p[2], |t| {
            let q = self.mesh.corners(t as usize);
            if let Some(z) = vertical_hit(x, y, &q) {
                if z < p[2] {
                    let nz = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1])
                        - (q[1][1] - q[0][1]) * (q[2][0] - q[0][0]);
                    winding += if nz < 0.0 { 1 } else { -1 };
                }
            }
            false
        });
        winding > 0
    }

    /// The first surface straight above `p` (x, y), from `p`'s height up:
    /// the point and the face's outward normal.
    pub fn up(&self, p: Vec3) -> Option<(Vec3, Vec3)> {
        let mut best: Option<(f64, Vec3)> = None;
        self.around(p[0], p[1], 0.0, p[2], f64::INFINITY, |t| {
            let q = self.mesh.corners(t as usize);
            if let Some(z) = vertical_hit(p[0], p[1], &q) {
                if z >= p[2] && best.is_none_or(|(b, _)| z < b) {
                    let n = cross(sub(q[1], q[0]), sub(q[2], q[0]));
                    let l = length(n).max(1e-12);
                    best = Some((z, [n[0] / l, n[1] / l, n[2] / l]));
                }
            }
            false
        });
        best.map(|(z, n)| ([p[0], p[1], z], n))
    }
}

/// The lowest and highest Z of triangle `t` over the disk of radius `r`
/// around (x, y), when they meet. Z is linear over the triangle, so the
/// extremes lie at corners inside the disk, where an edge crosses the
/// circle, or on the circle where the slope points.
fn disk_z_range(t: &[Vec3; 3], x: f64, y: f64, r: f64) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut add = |z: f64| {
        lo = lo.min(z);
        hi = hi.max(z);
    };
    let r2 = r * r;
    for q in t {
        let (dx, dy) = (q[0] - x, q[1] - y);
        if dx * dx + dy * dy <= r2 {
            add(q[2]);
        }
    }
    // Edges crossing the circle.
    for k in 0..3 {
        let (a, b) = (t[k], t[(k + 1) % 3]);
        let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
        let (fx, fy) = (a[0] - x, a[1] - y);
        let qa = ex * ex + ey * ey;
        if qa < 1e-18 {
            continue;
        }
        let qb = 2.0 * (fx * ex + fy * ey);
        let qc = fx * fx + fy * fy - r2;
        let disc = qb * qb - 4.0 * qa * qc;
        if disc < 0.0 {
            continue;
        }
        let sq = disc.sqrt();
        for s in [(-qb - sq) / (2.0 * qa), (-qb + sq) / (2.0 * qa)] {
            if (0.0..=1.0).contains(&s) {
                add(a[2] + (b[2] - a[2]) * s);
            }
        }
    }
    // The plane z = z0 + gx (x - x0) + gy (y - y0) over the triangle.
    let det = (t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]);
    if det.abs() > 1e-12 {
        let gx = ((t[1][2] - t[0][2]) * (t[2][1] - t[0][1])
            - (t[2][2] - t[0][2]) * (t[1][1] - t[0][1]))
            / det;
        let gy = ((t[2][2] - t[0][2]) * (t[1][0] - t[0][0])
            - (t[1][2] - t[0][2]) * (t[2][0] - t[0][0]))
            / det;
        let g = (gx * gx + gy * gy).sqrt();
        let dirs: &[(f64, f64)] = if g > 1e-12 {
            &[(gx / g, gy / g), (-gx / g, -gy / g)]
        } else {
            &[(0.0, 0.0)]
        };
        for &(ux, uy) in dirs {
            let (px, py) = (x + ux * r, y + uy * r);
            if let Some(z) = vertical_hit(px, py, t) {
                add(z);
            }
        }
    }
    (lo <= hi).then_some((lo, hi))
}

/// Where the vertical line at (x, y) crosses triangle `t`, if it does.
fn vertical_hit(x: f64, y: f64, t: &[Vec3; 3]) -> Option<f64> {
    let (a, b, c) = (t[0], t[1], t[2]);
    let det = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
    if det.abs() < 1e-12 {
        return None;
    }
    let u = ((x - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (y - a[1])) / det;
    let v = ((b[0] - a[0]) * (y - a[1]) - (x - a[0]) * (b[1] - a[1])) / det;
    if u < -1e-9 || v < -1e-9 || u + v > 1.0 + 1e-9 {
        return None;
    }
    Some(a[2] + (b[2] - a[2]) * u + (c[2] - a[2]) * v)
}

/// Appends closed shapes to a mesh.
struct Builder {
    mesh: Mesh,
    sides: usize,
}

impl Builder {
    fn vertex(&mut self, p: Vec3) -> u32 {
        self.mesh
            .vertices
            .push([p[0] as f32, p[1] as f32, p[2] as f32]);
        (self.mesh.vertices.len() - 1) as u32
    }

    /// A closed cone frustum from `a` (radius `ra`) to `b` (radius `rb`).
    fn frustum(&mut self, a: Vec3, b: Vec3, ra: f64, rb: f64) {
        let axis = sub(b, a);
        let len = length(axis);
        if len < 1e-6 {
            return;
        }
        let w = axis.map(|c| c / len);
        let helper = if w[2].abs() < 0.9 {
            [0.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let u = {
            let c = cross(w, helper);
            let l = length(c);
            c.map(|x| x / l)
        };
        let v = cross(w, u);
        let n = self.sides;
        let ring = |b: &mut Self, centre: Vec3, r: f64| -> u32 {
            let first = b.mesh.vertices.len() as u32;
            for k in 0..n {
                let ang = std::f64::consts::TAU * k as f64 / n as f64;
                let (s, c) = ang.sin_cos();
                b.vertex([0, 1, 2].map(|i| centre[i] + (u[i] * c + v[i] * s) * r));
            }
            first
        };
        let ia = ring(self, a, ra);
        let ib = ring(self, b, rb);
        let ca = self.vertex(a);
        let cb = self.vertex(b);
        let n = n as u32;
        for k in 0..n {
            let k1 = (k + 1) % n;
            // u, v, w is right-handed: rings run counter-clockwise seen from b.
            self.mesh.triangles.push([ia + k, ia + k1, ib + k1]);
            self.mesh.triangles.push([ia + k, ib + k1, ib + k]);
            self.mesh.triangles.push([ca, ia + k1, ia + k]);
            self.mesh.triangles.push([cb, ib + k, ib + k1]);
        }
    }

    /// A ball that holds every branch end of radius `r` meeting at `c`:
    /// an octahedron split once, with shared vertices, whose flat faces
    /// still reach `r`.
    fn ball(&mut self, c: Vec3, r: f64) {
        let r = r * 1.25;
        let ax: [Vec3; 6] = [
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ];
        let faces = [
            [0, 2, 4],
            [2, 1, 4],
            [1, 3, 4],
            [3, 0, 4],
            [2, 0, 5],
            [1, 2, 5],
            [3, 1, 5],
            [0, 3, 5],
        ];
        let base = self.mesh.vertices.len() as u32;
        for q in ax {
            self.vertex([0, 1, 2].map(|i| c[i] + q[i] * r));
        }
        let mut mids: Vec<((usize, usize), u32)> = Vec::new();
        let mut mid = |b: &mut Self, i: usize, j: usize| -> u32 {
            let key = (i.min(j), i.max(j));
            if let Some((_, v)) = mids.iter().find(|(k, _)| *k == key) {
                return *v;
            }
            let m = [0, 1, 2].map(|k| ax[i][k] + ax[j][k]);
            let l = length(m);
            let v = b.vertex([0, 1, 2].map(|k| c[k] + m[k] / l * r));
            mids.push((key, v));
            v
        };
        for f in faces {
            let [i, j, k] = f;
            let (mij, mjk, mki) = (mid(self, i, j), mid(self, j, k), mid(self, k, i));
            let (vi, vj, vk) = (base + i as u32, base + j as u32, base + k as u32);
            self.mesh.triangles.push([vi, mij, mki]);
            self.mesh.triangles.push([mij, vj, mjk]);
            self.mesh.triangles.push([mki, mjk, vk]);
            self.mesh.triangles.push([mij, mjk, mki]);
        }
    }

    /// A slab from z0 to z1 over the convex `hull` grown by `r_bottom` at
    /// the bottom and `r_top` at the top (a chamfered pad).
    fn pad(&mut self, hull: &[[f64; 2]], z0: f64, z1: f64, r_bottom: f64, r_top: f64) {
        let bottom = round_outline(hull, r_bottom);
        let top = round_outline(hull, r_top);
        let n = bottom.len() as u32;
        let ib = self.mesh.vertices.len() as u32;
        for p in &bottom {
            self.vertex([p[0], p[1], z0]);
        }
        let it = self.mesh.vertices.len() as u32;
        for p in &top {
            self.vertex([p[0], p[1], z1]);
        }
        let cb = self.vertex(centroid(&bottom, z0));
        let ct = self.vertex(centroid(&top, z1));
        for k in 0..n {
            let k1 = (k + 1) % n;
            self.mesh.triangles.push([ib + k, ib + k1, it + k1]);
            self.mesh.triangles.push([ib + k, it + k1, it + k]);
            self.mesh.triangles.push([cb, ib + k1, ib + k]);
            self.mesh.triangles.push([ct, it + k, it + k1]);
        }
    }

    fn flush(&mut self, pieces: &[Piece]) {
        for p in pieces {
            match *p {
                Piece::Frustum(a, b, ra, rb) => self.frustum(a, b, ra, rb),
                Piece::Ball(c, r) => self.ball(c, r),
            }
        }
    }
}

fn centroid(points: &[[f64; 2]], z: f64) -> Vec3 {
    let n = points.len().max(1) as f64;
    let (sx, sy) = points
        .iter()
        .fold((0.0, 0.0), |s, p| (s.0 + p[0], s.1 + p[1]));
    [sx / n, sy / n, z]
}

/// The convex hull of `points`, counter-clockwise.
fn hull(mut points: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
    if points.len() < 3 {
        return points;
    }
    let turn = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut lower: Vec<[f64; 2]> = Vec::new();
    for p in &points {
        while lower.len() >= 2 && turn(lower[lower.len() - 2], lower[lower.len() - 1], *p) <= 0.0 {
            lower.pop();
        }
        lower.push(*p);
    }
    let mut upper: Vec<[f64; 2]> = Vec::new();
    for p in points.iter().rev() {
        while upper.len() >= 2 && turn(upper[upper.len() - 2], upper[upper.len() - 1], *p) <= 0.0 {
            upper.pop();
        }
        upper.push(*p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// A convex outline grown by `r` with rounded corners: the same number of
/// points for any `r`, so a top and a bottom outline pair up.
fn round_outline(hull: &[[f64; 2]], r: f64) -> Vec<[f64; 2]> {
    const ARC: usize = 6;
    let n = hull.len();
    let mut out = Vec::new();
    if n == 0 {
        return out;
    }
    if n == 1 {
        for k in 0..ARC * 4 {
            let a = std::f64::consts::TAU * k as f64 / (ARC * 4) as f64;
            out.push([hull[0][0] + r * a.cos(), hull[0][1] + r * a.sin()]);
        }
        return out;
    }
    let normal = |a: [f64; 2], b: [f64; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = (dx * dx + dy * dy).sqrt().max(1e-12);
        (dy / l, -dx / l)
    };
    for i in 0..n {
        let prev = hull[(i + n - 1) % n];
        let here = hull[i];
        let next = hull[(i + 1) % n];
        let (a0, mut a1) = {
            let n0 = normal(prev, here);
            let n1 = normal(here, next);
            (n0.1.atan2(n0.0), n1.1.atan2(n1.0))
        };
        while a1 < a0 {
            a1 += std::f64::consts::TAU;
        }
        if n == 2 && a1 - a0 < 1e-9 {
            a1 += std::f64::consts::PI;
        }
        for k in 0..=ARC {
            let a = a0 + (a1 - a0) * k as f64 / ARC as f64;
            out.push([here[0] + r * a.cos(), here[1] + r * a.sin()]);
        }
    }
    out
}

/// A piece of support waiting for its branch to reach something.
#[derive(Debug, Clone, Copy)]
enum Piece {
    Frustum(Vec3, Vec3, f64, f64),
    Ball(Vec3, f64),
}

/// A node of the tree: where a branch is, how thick, the heads it carries
/// (by kind), and the pieces built for it so far, kept until the branch
/// reaches the pad or the model.
#[derive(Debug, Clone)]
struct Node {
    at: Vec3,
    r: f64,
    heads: usize,
    kinds: [usize; 4],
    pieces: Vec<Piece>,
}

/// The point `t` of the way from `a` to `b`.
fn lerp(a: Vec3, b: Vec3, t: f64) -> Vec3 {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// Directions for a head: `along` first, then others within 45 degrees of
/// straight down, nearest `along` first.
fn head_directions(along: Vec3) -> Vec<Vec3> {
    let mut out = vec![along, [0.0, 0.0, -1.0]];
    for polar in [22.5f64, 45.0] {
        let (s, c) = polar.to_radians().sin_cos();
        for k in 0..12 {
            let az = std::f64::consts::TAU * k as f64 / 12.0;
            out.push([s * az.cos(), s * az.sin(), -c]);
        }
    }
    out[1..].sort_by(|a, b| dot(*b, along).total_cmp(&dot(*a, along)));
    out
}

/// Supports for the model `index` covers (in plate coordinates, already
/// lifted above the pad) at `points`. Returns the support mesh and what was
/// made; once `stop` says so, only what it has by then, which is no use to
/// print.
pub fn build_supports(
    index: &ModelIndex<'_>,
    points: &[SupportPoint],
    s: &SupportSettings,
    stop: &dyn Fn() -> bool,
) -> (Mesh, SupportStats) {
    let mut b = Builder {
        mesh: Mesh::default(),
        sides: s.sides.max(4),
    };
    let mut stats = SupportStats::default();
    let pr = s.pillar_r();
    let max_r = s.max_diameter / 2.0;
    let tip_r = s.tip_diameter / 2.0;
    let pad_top = s.pad_thickness;
    let tan = s.branch_angle.to_radians().tan();
    let lean = 45f64.to_radians();
    let foot = pad_top + s.base_diameter * 0.4;
    let clear_r = |r: f64| r + s.clearance;
    let widen = |r: f64, len: f64| (r + WIDENING * len).min(max_r).max(r);
    // A leaning path is checked from a little way out, so a node that
    // starts close to the model can still leave it.
    let leaves = |from: Vec3, to: Vec3, r: f64| {
        let d = length(sub(to, from));
        let skip = if d > 0.0 { (r / d).min(0.5) } else { 0.0 };
        index.clear(lerp(from, to, skip), to, r)
    };
    let mut kinds = [0usize; 4];
    let mut open: Vec<Node> = Vec::new();
    let mut feet: Vec<[f64; 2]> = Vec::new();
    for p in points {
        if stop() {
            break;
        }
        // Along the normal, leaning at most 45 degrees from straight down.
        let mut along = p.normal;
        let h = (along[0] * along[0] + along[1] * along[1]).sqrt();
        if dot(along, [0.0, 0.0, -1.0]) < lean.cos() {
            along = if h < 1e-6 {
                [0.0, 0.0, -1.0]
            } else {
                [
                    along[0] / h * lean.sin(),
                    along[1] / h * lean.sin(),
                    -lean.cos(),
                ]
            };
        }
        let fits = |d: Vec3, len: f64, r: f64| {
            let end = [0, 1, 2].map(|i| p.at[i] + d[i] * len);
            end[2] >= foot + r
                && !index.inside(end)
                && index.clear(
                    [0, 1, 2].map(|i| p.at[i] + d[i] * (tip_r + r).min(len * 0.5)),
                    end,
                    r * 0.8,
                )
        };
        // Within the 45 degree cone, full length, then shorter, then thin.
        let thin = (pr * 0.5).max(tip_r).min(pr);
        let mut chosen = None;
        'search: for (len, r) in [
            (s.tip_length, pr),
            (s.tip_length * 0.6, pr),
            (s.tip_length * 0.6, thin),
        ] {
            for d in head_directions(along) {
                if fits(d, len, r) {
                    chosen = Some((d, len, r));
                    break 'search;
                }
            }
        }
        let Some((d, len, r)) = chosen else {
            // A narrow gap over more of the model: a short column with a
            // tip at each end, straight across it.
            match index.down([p.at[0], p.at[1], p.at[2] - s.penetration - 1e-3]) {
                Some(z) if p.at[2] - z <= 2.0 * s.tip_length && p.at[2] - z > 0.0 => {
                    let mid = [p.at[0], p.at[1], (p.at[2] + z) / 2.0];
                    let r = (pr * 0.6).max(tip_r);
                    b.frustum([p.at[0], p.at[1], p.at[2] + s.penetration], mid, tip_r, r);
                    b.frustum(mid, [p.at[0], p.at[1], z - s.penetration], r, tip_r);
                    kinds[p.kind.slot()] += 1;
                    stats.on_model += 1;
                    note(&mut stats.on_model_at, [p.at[0], p.at[1], z]);
                }
                _ => {
                    stats.dropped += 1;
                    note(&mut stats.dropped_at, p.at);
                }
            }
            continue;
        };
        let start = [0, 1, 2].map(|i| p.at[i] - d[i] * s.penetration);
        let end = [0, 1, 2].map(|i| p.at[i] + d[i] * len);
        let mut k = [0usize; 4];
        k[p.kind.slot()] = 1;
        open.push(Node {
            at: end,
            r,
            heads: 1,
            kinds: k,
            pieces: vec![Piece::Frustum(start, end, tip_r, r), Piece::Ball(end, r)],
        });
    }
    // The tree, highest node first.
    while !open.is_empty() && !stop() {
        let hi = (0..open.len())
            .max_by(|&i, &j| open[i].at[2].total_cmp(&open[j].at[2]))
            .expect("not empty");
        let mut a = open.swap_remove(hi);
        // Joins with nodes whose cones meet this one's above the pad, legs
        // no longer than merge_distance, shortest first.
        let mut joins: Vec<(f64, usize, Vec3)> = Vec::new();
        for (j, o) in open.iter().enumerate() {
            let dx = o.at[0] - a.at[0];
            let dy = o.at[1] - a.at[1];
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > s.merge_distance * 2.0 {
                continue;
            }
            let h = a.at[2] - o.at[2];
            let m = if dist <= h * tan {
                // The other node is inside this one's cone: go to it.
                o.at
            } else {
                let da = (dist + h * tan) / 2.0;
                let f = if dist > 0.0 { da / dist } else { 0.0 };
                [a.at[0] + dx * f, a.at[1] + dy * f, a.at[2] - da / tan]
            };
            let legs = (length(sub(a.at, m)), length(sub(o.at, m)));
            if m[2] < foot + 1.0 || legs.0.max(legs.1) > s.merge_distance {
                continue;
            }
            joins.push((legs.0 + legs.1, j, m));
        }
        joins.sort_by(|x, y| x.0.total_cmp(&y.0));
        // The nearest few: past them a join is no better than going down.
        let joined = joins.into_iter().take(8).find(|(_, j, m)| {
            let o = &open[*j];
            let r = clear_r(a.r.max(o.r));
            leaves(a.at, *m, r) && (length(sub(o.at, *m)) < 1e-6 || leaves(o.at, *m, r))
        });
        if let Some((_, j, m)) = joined {
            let o = open.swap_remove(j);
            let la = length(sub(a.at, m));
            let lo = length(sub(o.at, m));
            let r = (widen(a.r, la).powi(2) + widen(o.r, lo).powi(2))
                .sqrt()
                .min(max_r);
            let mut pieces = std::mem::take(&mut a.pieces);
            pieces.extend(o.pieces);
            pieces.push(Piece::Frustum(a.at, m, a.r, r));
            if lo > 1e-6 {
                pieces.push(Piece::Frustum(o.at, m, o.r, r));
            }
            pieces.push(Piece::Ball(m, r));
            stats.merges += 1;
            let mut kinds_m = a.kinds;
            for (x, y) in kinds_m.iter_mut().zip(o.kinds) {
                *x += y;
            }
            open.push(Node {
                at: m,
                r,
                heads: a.heads + o.heads,
                kinds: kinds_m,
                pieces,
            });
            continue;
        }
        let down_clear = |at: Vec3, r: f64| !index.blocked(at[0], at[1], at[2], foot, r);
        let mut done = |b: &mut Builder, a: &Node, feet: &mut Vec<[f64; 2]>| {
            for (x, y) in kinds.iter_mut().zip(a.kinds) {
                *x += y;
            }
            b.flush(&a.pieces);
            feet.push(trunk(b, a, foot, pad_top, s));
        };
        // Down to the pad, if the way is clear.
        if down_clear(a.at, clear_r(a.r)) {
            done(&mut b, &a, &mut feet);
            stats.trunks += 1;
            continue;
        }
        // Step aside: the shortest leaning branch to a clear way down,
        // further for a heavy branch before it may stand on the model.
        let rings = if a.heads > MODEL_LOAD { 16 } else { 8 };
        let mut aside: Option<Vec3> = None;
        'search: for ring in 1..=rings {
            let reach = ring as f64 * (a.r * 2.0 + s.clearance);
            let drop = reach / tan;
            // No longer than PrusaSlicer's longest bridge.
            if a.at[2] - drop < foot + 1.0 || length([reach, 0.0, drop]) > MAX_BRIDGE {
                break;
            }
            for k in 0..12 {
                let ang = std::f64::consts::TAU * k as f64 / 12.0;
                let q = [
                    a.at[0] + reach * ang.cos(),
                    a.at[1] + reach * ang.sin(),
                    a.at[2] - drop,
                ];
                // The cheap test first.
                if down_clear(q, clear_r(a.r)) && leaves(a.at, q, clear_r(a.r)) {
                    aside = Some(q);
                    break 'search;
                }
            }
        }
        if let Some(q) = aside {
            let r = widen(a.r, length(sub(q, a.at)));
            a.pieces.push(Piece::Frustum(a.at, q, a.r, r));
            a.pieces.push(Piece::Ball(q, r));
            let moved = Node { at: q, r, ..a };
            done(&mut b, &moved, &mut feet);
            stats.detours += 1;
            stats.trunks += 1;
            continue;
        }
        // Straight down after all, touching the clearance but not the model.
        if down_clear(a.at, a.r) {
            done(&mut b, &a, &mut feet);
            stats.trunks += 1;
            continue;
        }
        // Stand on the surface below: a pillar down to it, then a cone
        // into it, if nothing beside the way down is in the way (what is
        // there within a head's length of the landing is the landing).
        let below = index.down([a.at[0], a.at[1], a.at[2]]);
        let block = index.highest_below(a.at[0], a.at[1], a.at[2], foot, a.r);
        let landing = below.filter(|&z| z > foot && block.is_none_or(|bz| bz <= z + s.tip_length));
        if let Some(z) = landing {
            for (x, y) in kinds.iter_mut().zip(a.kinds) {
                *x += y;
            }
            b.flush(&a.pieces);
            let top = (z + s.tip_length).min(a.at[2]);
            if top < a.at[2] - 1e-6 {
                b.frustum(a.at, [a.at[0], a.at[1], top], a.r, a.r);
            }
            b.frustum(
                [a.at[0], a.at[1], top],
                [a.at[0], a.at[1], z - s.penetration],
                a.r,
                tip_r,
            );
            stats.on_model += 1;
            note(&mut stats.on_model_at, [a.at[0], a.at[1], z]);
            continue;
        }
        // Something beside the way down is in the way higher up: go down
        // to just above it and try again from there (join, step aside, or
        // stand), while that gets anywhere.
        if let Some(bz) = block {
            let z = bz + a.r + s.clearance;
            if z < a.at[2] - 0.5 && z > foot + 1.0 {
                let to = [a.at[0], a.at[1], z];
                let r = widen(a.r, a.at[2] - z);
                a.pieces.push(Piece::Frustum(a.at, to, a.r, r));
                a.pieces.push(Piece::Ball(to, r));
                open.push(Node { at: to, r, ..a });
                continue;
            }
        }
        // No clear way at all: stand on what is below, or go down to the
        // pad, touching the model on the way. A mark more on the model is
        // better than heads hanging in mid-air.
        for (x, y) in kinds.iter_mut().zip(a.kinds) {
            *x += y;
        }
        b.flush(&a.pieces);
        stats.forced += 1;
        match below.filter(|&z| z > foot) {
            Some(z) => {
                let top = (z + s.tip_length).min(a.at[2]);
                if top < a.at[2] - 1e-6 {
                    b.frustum(a.at, [a.at[0], a.at[1], top], a.r, a.r);
                }
                b.frustum(
                    [a.at[0], a.at[1], top],
                    [a.at[0], a.at[1], z - s.penetration],
                    a.r,
                    tip_r,
                );
                stats.on_model += 1;
                note(&mut stats.on_model_at, [a.at[0], a.at[1], z]);
            }
            None => {
                feet.push(trunk(&mut b, &a, foot, pad_top, s));
                stats.trunks += 1;
            }
        }
    }
    // The pad under every trunk foot.
    if s.pad_thickness > 0.0 && !feet.is_empty() {
        let h = hull(feet);
        b.pad(
            &h,
            0.0,
            pad_top,
            s.pad_margin + s.pad_thickness,
            s.pad_margin.max(0.01),
        );
    }
    stats.minima = kinds[0];
    stats.islands = kinds[1];
    stats.overhangs = kinds[2];
    stats.given = kinds[3];
    stats.points = kinds.iter().sum();
    stats.triangles = b.mesh.triangles.len();
    (b.mesh, stats)
}

/// A trunk from `a` straight down: a pillar to `foot`, thickening with its
/// length, then a widening foot into the pad (or onto the plate). Returns
/// the outline of the foot on the pad: points around its edge.
fn trunk(b: &mut Builder, a: &Node, foot: f64, pad_top: f64, s: &SupportSettings) -> [f64; 2] {
    let [x, y, _] = a.at;
    let r = (a.r + WIDENING * (a.at[2] - foot))
        .min(s.max_diameter / 2.0)
        .max(a.r);
    b.frustum(a.at, [x, y, foot], a.r, r);
    let bottom = if s.pad_thickness > 0.0 {
        pad_top - 0.2
    } else {
        0.0
    };
    let base = (s.base_diameter / 2.0).max(r * 1.3);
    b.frustum([x, y, foot], [x, y, bottom], r, base);
    [x, y]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resin::project::PieceKind;

    #[test]
    fn pieces_are_closed_and_face_outward() {
        let mut b = Builder {
            mesh: Mesh::default(),
            sides: 8,
        };
        b.frustum([0.0, 0.0, 0.0], [1.0, 2.0, 5.0], 1.0, 0.5);
        b.ball([3.0, 0.0, 0.0], 1.0);
        b.pad(
            &hull(vec![[0.0, 0.0], [10.0, 0.0], [5.0, 8.0], [5.0, 2.0]]),
            0.0,
            1.0,
            3.0,
            2.0,
        );
        let stats = b.mesh.stats();
        assert!(stats.topology.open_edges == 0, "{:?}", stats.topology);
        assert!(b.mesh.signed_volume() > 0.0);
        let mut f = Builder {
            mesh: Mesh::default(),
            sides: 64,
        };
        f.frustum([0.0; 3], [0.0, 0.0, 3.0], 1.0, 1.0);
        let v = f.mesh.signed_volume();
        assert!((v - std::f64::consts::PI * 3.0).abs() < 0.1, "{v}");
    }

    #[test]
    fn a_floating_plate_gets_trunks_on_a_pad() {
        // A 20 x 20 x 2 plate 15 mm up.
        let model = Mesh::cuboid([0.0, 0.0, 15.0], [20.0, 20.0, 17.0]);
        let index = ModelIndex::new(&model);
        let s = SupportSettings::default();
        let points = support_points(&index, &[], s.spacing, s.overhang_angle, &|| false);
        assert!(points.len() > 50, "{}", points.len());
        assert!(points.iter().all(|p| (p.at[2] - 15.0).abs() < 1e-6));
        let (mesh, stats) = build_supports(&index, &points, &s, &|| false);
        assert_eq!(stats.dropped, 0);
        assert_eq!(stats.points, points.len(), "{stats:?}");
        assert!(
            stats.trunks > 0 && stats.trunks <= stats.points,
            "{stats:?}"
        );
        assert!(stats.merges > 0, "neighbours join: {stats:?}");
        assert_eq!(stats.on_model, 0);
        let b = mesh.bounds();
        assert!(
            b.min[2] >= -1e-6 && b.max[2] <= 15.0 + s.penetration + 1e-6,
            "{b:?}"
        );
        // Taken apart again: a tip per point, a base per trunk, one pad,
        // and every triangle in exactly one piece.
        let pieces = crate::resin::project::pieces(&mesh);
        let count = |k: PieceKind| pieces.iter().filter(|p| p.kind == k).count();
        assert_eq!(count(PieceKind::Tip), stats.points);
        assert_eq!(count(PieceKind::Base), stats.trunks);
        assert_eq!(count(PieceKind::Pad), 1);
        assert_eq!(count(PieceKind::Other), 0);
        assert_eq!(count(PieceKind::StandTip), 0);
        assert!(count(PieceKind::Joint) > 0 && count(PieceKind::Pillar) > 0);
        let triangles: usize = pieces.iter().map(|p| p.mesh.triangles.len()).sum();
        assert_eq!(triangles, mesh.triangles.len());
        for p in &pieces {
            assert!(p.top[2] >= p.bottom[2], "{p:?}");
            assert!(p.mesh.signed_volume() > 0.0, "{:?}", p.kind);
        }
        let tip = pieces.iter().find(|p| p.kind == PieceKind::Tip).unwrap();
        assert!(
            (tip.top_radius - s.tip_diameter / 2.0).abs() < 1e-4,
            "{tip:?}"
        );
        assert!(
            (tip.top[2] - (15.0 + s.penetration)).abs() < 1e-4,
            "{tip:?}"
        );
    }

    #[test]
    fn every_piece_the_builder_makes_is_known_again() {
        let mut b = Builder {
            mesh: Mesh::default(),
            sides: 8,
        };
        b.frustum([0.0, 0.0, 10.0], [0.0, 0.0, 8.0], 0.2, 0.5);
        b.ball([0.0, 0.0, 8.0], 0.5);
        b.frustum([0.0, 0.0, 8.0], [1.0, 0.0, 3.0], 0.5, 0.6);
        b.frustum([1.0, 0.0, 3.0], [1.0, 0.0, 1.0], 0.6, 1.5);
        b.frustum([3.0, 0.0, 9.0], [3.0, 0.0, 6.8], 0.5, 0.2);
        b.pad(
            &hull(vec![[0.0, 0.0], [5.0, 0.0], [2.0, 4.0]]),
            0.0,
            1.2,
            3.2,
            2.0,
        );
        let p = crate::resin::project::pieces(&b.mesh);
        let kinds: Vec<PieceKind> = p.iter().map(|p| p.kind).collect();
        use PieceKind::*;
        assert_eq!(kinds, [Tip, Joint, Pillar, Base, StandTip, Pad]);
        // A ball's radius is its own (1.25 times the branch's), as CHITUBOX's are.
        assert!((p[1].top[2] - 8.625).abs() < 1e-5 && (p[1].top_radius - 0.625).abs() < 1e-5);
        assert!((p[2].bottom[0] - 1.0).abs() < 1e-5 && (p[2].bottom_radius - 0.6).abs() < 1e-5);
        assert!((p[4].bottom_radius - 0.2).abs() < 1e-5 && (p[4].bottom[2] - 6.8).abs() < 1e-5);
        assert!((p[5].top[2] - 1.2).abs() < 1e-5 && p[5].bottom[2].abs() < 1e-5);
        // Through a soup and back (an STL welds), the pieces that touch
        // merge: none is taken for something it is not.
        let mut welded = crate::mesh::MeshBuilder::default();
        for t in &b.mesh.triangles {
            welded.triangle(t.map(|i| b.mesh.vertices[i as usize]));
        }
        let w = crate::resin::project::pieces(&welded.finish());
        assert!(w.len() < p.len(), "{}", w.len());
        let triangles: usize = w.iter().map(|p| p.mesh.triangles.len()).sum();
        assert_eq!(triangles, b.mesh.triangles.len());
    }

    #[test]
    fn a_branch_under_a_roof_stands_on_the_shelf_below() {
        let mut model = Mesh::cuboid([0.0, 0.0, 20.0], [10.0, 10.0, 22.0]);
        model.append(&Mesh::cuboid([-25.0, -25.0, 8.0], [35.0, 35.0, 10.0]));
        let index = ModelIndex::new(&model);
        let s = SupportSettings::default();
        let roof: Vec<SupportPoint> =
            support_points(&index, &[], s.spacing, s.overhang_angle, &|| false)
                .into_iter()
                .filter(|p| p.at[2] > 15.0)
                .collect();
        let (_, stats) = build_supports(&index, &roof, &s, &|| false);
        assert!(
            stats.on_model > 0,
            "the roof stands on the shelf: {stats:?}"
        );
        assert!(!stats.on_model_at.is_empty());
    }

    #[test]
    fn points_over_solid_are_left_out_and_steep_faces_get_some() {
        // A box with a dimple-like shell inside another: the inner box's
        // bottom is over solid.
        let mut model = Mesh::cuboid([0.0, 0.0, 10.0], [20.0, 20.0, 20.0]);
        model.append(&Mesh::cuboid([5.0, 5.0, 14.0], [15.0, 15.0, 18.0]));
        let index = ModelIndex::new(&model);
        let pts = support_points(&index, &[], 2.0, 40.0, &|| false);
        assert!(
            pts.iter().all(|p| p.at[2] < 10.5),
            "{:?}",
            pts.iter().find(|p| p.at[2] > 10.5)
        );
        assert!(index.inside([10.0, 10.0, 15.0]));
        assert!(!index.inside([10.0, 10.0, 25.0]));
        // An upside-down pyramid with 50 degree faces gets more than its tip.
        let mut m = Mesh::default();
        let v = [
            [0.0, 0.0, 10.0],
            [-10.0, -10.0, 22.0],
            [10.0, -10.0, 22.0],
            [10.0, 10.0, 22.0],
            [-10.0, 10.0, 22.0],
        ];
        m.vertices = v.iter().map(|p: &[f64; 3]| p.map(|c| c as f32)).collect();
        m.triangles = vec![
            [0, 2, 1],
            [0, 3, 2],
            [0, 4, 3],
            [0, 1, 4],
            [1, 2, 3],
            [1, 3, 4],
        ];
        let index = ModelIndex::new(&m);
        let pts = support_points(&index, &[], 2.0, 40.0, &|| false);
        assert!(pts.len() > 8, "{}", pts.len());
    }

    #[test]
    fn a_sloped_triangle_far_above_does_not_block_a_trunk() {
        // One big ramp from z 10 at x 0 to z 40 at x 30: a line at x 25 is
        // clear below z 30.
        let ramp = Mesh {
            vertices: vec![
                [0.0, -20.0, 10.0],
                [30.0, -20.0, 40.0],
                [30.0, 20.0, 40.0],
                [0.0, 20.0, 10.0],
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        let index = ModelIndex::new(&ramp);
        assert!(index.highest_below(25.0, 0.0, 30.0, 0.0, 1.0).is_none());
        let hit = index.highest_below(25.0, 0.0, 40.0, 0.0, 1.0).unwrap();
        assert!((hit - 36.0).abs() < 1e-6, "{hit}");
    }

    #[test]
    fn settings_are_checked() {
        let mut s = SupportSettings::preset(SupportPreset::Light);
        s.set("tip_diameter", "0.35").unwrap();
        assert_eq!(s.tip_diameter, 0.35);
        assert!(s.set("tip_diameter", "-1").is_err());
        assert!(s.set("nope", "1").is_err());
        assert!(s.clone().set("lift", "nan").is_err());
        assert!(s.clone().set("lift", "1").is_err());
        assert!(s.clone().set("spacing", "0.01").is_err());
        assert!(s.clone().set("max_diameter", "-1").is_err());
        let mut t = s.clone();
        t.set("pillar_diameter", "1.6").unwrap();
        assert!((t.max_diameter - 3.2).abs() < 1e-9);
    }
}
