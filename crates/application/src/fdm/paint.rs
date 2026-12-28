//! Painting a scene with a list of ops, applied in order, later over
//! earlier.
//!
//! Each solid part is prepared once for the whole list: its vertices in
//! plate coordinates, a grid of its triangles for finding what a region
//! touches, and its paint as one compact state per triangle (decoded only
//! where an op touches it). Ops run over the triangles their region can
//! reach, in parallel; at the end only touched parts get new paint codes.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use slicecraft_domain::fdm::paint::{
    leaf_code, paint_over, Brush, Coverage, PaintTree, Region, MAX_STATE,
};
use slicecraft_domain::fdm::region::{
    All, BoxRegion, Capsule, DepthMap, Ellipsoid, Mask2D, Prism, Slab, Visible,
};
use slicecraft_domain::fdm::surface;
use slicecraft_domain::geometry::{cross, dot, length, sub, widen, Bounds, Transform, Vec3};
use slicecraft_domain::mesh::{topology, Mesh};
use slicecraft_domain::scene::{Painted, Scene};
use slicecraft_domain::view::{View, ViewFrame};

/// Which way triangles face.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Facing {
    #[default]
    Any,
    Up,
    Down,
    Side,
}

impl Facing {
    fn accepts(self, normal_z: f64) -> bool {
        match self {
            Self::Any => true,
            Self::Up => normal_z > 0.7,
            Self::Down => normal_z < -0.7,
            Self::Side => normal_z.abs() <= 0.7,
        }
    }
}

/// The shape of a view selection in the view's plane.
#[derive(Debug, Clone)]
pub enum ViewShape {
    /// Everything the view's other limits allow.
    Everything,
    /// A polygon in view millimetres (u, v).
    Polygon(Vec<[f64; 2]>),
    /// The pixels of a label picture whose label is the given one.
    Labels {
        frame: ViewFrame,
        labels: Arc<Vec<u8>>,
        label: u8,
    },
}

/// A selection made in a view.
#[derive(Debug, Clone)]
pub struct ViewSelect {
    /// One of the six axis views.
    pub view: View,
    pub shape: ViewShape,
    /// Only what the view sees (else every depth).
    pub visible: bool,
    /// A range along the view's plate axis (front and back: Y; left and
    /// right: X; top and bottom: Z), mm.
    pub depth_range: Option<[f64; 2]>,
    /// The largest angle between a triangle's normal and the direction
    /// towards the viewer, degrees.
    pub max_angle: Option<f64>,
}

/// A shell: by number within its object, or the one nearest a point.
#[derive(Debug, Clone, Copy)]
pub enum ShellPick {
    Index(usize),
    At(Vec3),
}

/// A bucket fill from the triangle nearest `seed`.
#[derive(Debug, Clone, Copy)]
pub struct FillSpec {
    pub seed: Vec3,
    /// Largest angle between neighbouring triangles' normals, degrees.
    pub max_angle: f64,
    /// Largest angle between a triangle's normal and the seed triangle's,
    /// degrees: keeps a fill from creeping round gently curved surfaces.
    pub seed_angle: f64,
    /// Stop at triangles of another slot than the seed's.
    pub stop_at_paint: bool,
}

/// What a painting op selects. Everything given must hold.
#[derive(Debug, Clone, Default)]
pub struct Select {
    /// Z band FROM..TO.
    pub z: Option<[f64; 2]>,
    /// X0, Y0, Z0, X1, Y1, Z1.
    pub boxed: Option<[f64; 6]>,
    pub facing: Facing,
    /// X, Y, Z, R.
    pub sphere: Option<[f64; 4]>,
    /// X, Y, Z, RX, RY, RZ.
    pub ellipsoid: Option<[f64; 6]>,
    /// X0, Y0, Z0, X1, Y1, Z1, R: a capsule along a segment.
    pub cylinder: Option<[f64; 7]>,
    pub view: Option<ViewSelect>,
    pub shell: Option<ShellPick>,
    pub fill: Option<FillSpec>,
    /// Paint only over these slots (unpainted counts as its part's slot).
    pub only: Vec<u32>,
    /// Never paint over these slots.
    pub except: Vec<u32>,
}

impl Select {
    pub fn is_empty(&self) -> bool {
        self.z.is_none()
            && self.boxed.is_none()
            && self.facing == Facing::Any
            && self.sphere.is_none()
            && self.ellipsoid.is_none()
            && self.cylinder.is_none()
            && self.view.is_none()
            && self.shell.is_none()
            && self.fill.is_none()
            && self.only.is_empty()
            && self.except.is_empty()
    }
}

/// What an op does.
#[derive(Debug, Clone)]
pub enum OpKind {
    /// Paint the selection with a slot; slot 0 erases.
    Paint { slot: u32, select: Select },
    /// Islands of paint smaller than `area` mm² take the slot around them.
    Despeckle { area: f64 },
    /// Spread a slot over the surface by `distance` mm.
    Grow {
        slot: u32,
        distance: f64,
        select: Select,
    },
    /// Pull a slot back by `distance` mm; the slots around it take its place.
    Shrink {
        slot: u32,
        distance: f64,
        select: Select,
    },
}

/// Which of the slicer's per-triangle paintings an op changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Layer {
    /// Filament colours (`paint_color`): states are slots.
    #[default]
    Color,
    /// Support painting (`paint_supports`): 1 enforces, 2 blocks.
    Supports,
    /// Seam painting (`paint_seam`): 1 enforces, 2 blocks.
    Seam,
}

/// The state that asks for supports or a seam.
pub const ENFORCE: u32 = 1;
/// The state that forbids them.
pub const BLOCK: u32 = 2;

impl Layer {
    /// The part's `other_paint` name, for the layers kept there.
    pub fn attribute(self) -> Option<&'static str> {
        match self {
            Self::Color => None,
            Self::Supports => Some("paint_supports"),
            Self::Seam => Some("paint_seam"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Color => "color",
            Self::Supports => "supports",
            Self::Seam => "seam",
        }
    }

    /// An op's state as reports say it.
    fn state_name(self, state: u32) -> String {
        match (self, state) {
            (Self::Color, s) => format!("slot {s}"),
            (_, ENFORCE) => format!("{} enforce", self.name()),
            (_, BLOCK) => format!("{} block", self.name()),
            (_, _) => format!("{} none", self.name()),
        }
    }
}

/// The painting `layer` of a part.
pub fn layer_paint(part: &slicecraft_domain::scene::Part, layer: Layer) -> Arc<Painted> {
    match layer.attribute() {
        None => part.paint.clone(),
        Some(name) => Arc::new(
            part.other_paint
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, p)| p.clone())
                .unwrap_or_default(),
        ),
    }
}

/// One op.
#[derive(Debug, Clone)]
pub struct OpSpec {
    /// Objects to paint; `None` is every object.
    pub objects: Option<Vec<usize>>,
    /// The painting it changes; despeckle, grow, and shrink work on colours.
    pub layer: Layer,
    pub kind: OpKind,
    /// Split triangles crossing the region's edge down to this many mm;
    /// defaults to a quarter of the region (0.2 to 2 mm).
    pub subdivide: Option<f64>,
}

/// What one op changed.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct OpReport {
    /// The op's place in the list, from 0.
    pub op: usize,
    /// The slot it painted, when it paints colours.
    pub slot: Option<u32>,
    /// What it painted: color, supports, or seam, and for supports and seam the state (enforce, block, none).
    pub painted: String,
    /// Triangles painted whole.
    pub whole: usize,
    /// Triangles split at the region's edge.
    pub split: usize,
    /// Triangles crossing the edge whose earlier paint has a split slicecraft does not model (one or two sides, from a slicer), left alone.
    pub kept: usize,
    /// Surface that changed slot, mm².
    pub area: f64,
}

/// A slot's share of the surface.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SlotArea {
    /// Filament slot, 1-based.
    pub slot: u32,
    /// Surface printed in this slot, painted or not, mm².
    pub area: f64,
}

/// A slot's share of the surface, and its specks.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SlotSummary {
    /// Filament slot, 1-based.
    pub slot: u32,
    /// Surface printed in this slot, painted or not, mm².
    pub area: f64,
    /// Islands of this slot smaller than 1 mm² on painted parts: specks that cost filament changes. fdm_paint despeckle removes them.
    pub small_islands: usize,
}

/// What `fdm_paint` changed.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct PaintReport {
    /// Triangles painted whole, all ops.
    pub whole: usize,
    /// Triangles split at a region's edge, all ops.
    pub split: usize,
    /// Triangles left alone because of a split slicecraft does not model, all ops.
    pub kept: usize,
    /// Per op, in order.
    pub ops: Vec<OpReport>,
    /// Surface per slot over the whole plate after painting.
    pub slots: Vec<SlotArea>,
    /// Ops that matched nothing, and other things to check.
    pub warnings: Vec<String>,
}

/// How a triangle's paint is held while ops run: a leaf state, an index
/// into the part's original codes (decoded when touched), or an index into
/// new trees.
const TAG: u32 = 0xC000_0000;
const LEAF: u32 = 0;
const ORIG: u32 = 0x4000_0000;
const TREE: u32 = 0x8000_0000;
const PAYLOAD: u32 = !TAG;

struct Grid {
    cells: Vec<(Bounds, u32, u32)>,
    order: Vec<u32>,
}

impl Grid {
    fn build(world: &[Vec3], triangles: &[[u32; 3]]) -> Self {
        let mut b = Bounds::EMPTY;
        for p in world {
            b.add(*p);
        }
        let n = triangles.len().max(1);
        let size = b.size().map(|s| s.max(1e-6));
        // About 32 triangles per cell.
        let target = (n as f64 / 32.0).max(1.0);
        let k = (target / (size[0] * size[1] * size[2])).cbrt();
        let dims = size.map(|s| ((s * k).round() as usize).clamp(1, 256));
        let cell_of = |t: &[u32; 3]| -> usize {
            let mut idx = [0usize; 3];
            for i in 0..3 {
                let c =
                    (world[t[0] as usize][i] + world[t[1] as usize][i] + world[t[2] as usize][i])
                        / 3.0;
                let f = ((c - b.min[i]) / size[i] * dims[i] as f64).floor();
                idx[i] = (f.max(0.0) as usize).min(dims[i] - 1);
            }
            (idx[2] * dims[1] + idx[1]) * dims[0] + idx[0]
        };
        let count = dims[0] * dims[1] * dims[2];
        let mut start = vec![0u32; count + 1];
        let cell: Vec<u32> = triangles
            .iter()
            .map(|t| {
                let c = cell_of(t);
                start[c + 1] += 1;
                c as u32
            })
            .collect();
        for i in 0..count {
            start[i + 1] += start[i];
        }
        let mut fill = start.clone();
        let mut order = vec![0u32; triangles.len()];
        let mut bounds = vec![Bounds::EMPTY; count];
        for (t, &c) in cell.iter().enumerate() {
            order[fill[c as usize] as usize] = t as u32;
            fill[c as usize] += 1;
            for &v in &triangles[t] {
                bounds[c as usize].add(world[v as usize]);
            }
        }
        let cells = (0..count)
            .filter(|&c| start[c + 1] > start[c])
            .map(|c| (bounds[c], start[c], start[c + 1]))
            .collect();
        Self { cells, order }
    }

    fn query(&self, region: &Bounds, out: &mut Vec<u32>) {
        for (b, s, e) in &self.cells {
            if (0..3).all(|i| b.max[i] >= region.min[i] && b.min[i] <= region.max[i]) {
                out.extend_from_slice(&self.order[*s as usize..*e as usize]);
            }
        }
    }
}

/// What a part's mesh in its place on the plate gives, worked out once and
/// kept for later calls on the same shared mesh (a memory project painted
/// op by op): plate vertices, the triangle grid, normals, neighbours, and
/// shells.
struct Derived {
    mesh: Weak<Mesh>,
    transform: Transform,
    world: Vec<Vec3>,
    grid: OnceLock<Grid>,
    normals: OnceLock<Vec<Vec3>>,
    neighbours: OnceLock<Vec<[u32; 3]>>,
    shells: OnceLock<(Vec<u32>, usize)>,
}

/// Meshes whose derived data a cache keeps, newest last.
const DERIVED_KEPT: usize = 4;

/// What painting works out about meshes, kept between calls by whoever
/// owns it (a script run): plate vertices, triangle grids, neighbours, and
/// shells of the last few meshes painted. A call without one starts empty.
#[derive(Default)]
pub struct PaintCache {
    kept: Mutex<Vec<Arc<Derived>>>,
}

fn derived(cache: &PaintCache, mesh: &Arc<Mesh>, transform: Transform) -> Arc<Derived> {
    let mut kept = cache.kept.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|d| d.mesh.strong_count() > 0);
    if let Some(d) = kept.iter().find(|d| {
        d.transform == transform && d.mesh.upgrade().is_some_and(|m| Arc::ptr_eq(&m, mesh))
    }) {
        return d.clone();
    }
    let d = Arc::new(Derived {
        mesh: Arc::downgrade(mesh),
        transform,
        world: mesh
            .vertices
            .iter()
            .map(|v| transform.apply(widen(*v)))
            .collect(),
        grid: OnceLock::new(),
        normals: OnceLock::new(),
        neighbours: OnceLock::new(),
        shells: OnceLock::new(),
    });
    kept.push(d.clone());
    if kept.len() > DERIVED_KEPT {
        kept.remove(0);
    }
    d
}

/// One solid part while ops run.
struct PartWork {
    object: usize,
    part: usize,
    /// The slot unpainted triangles print with.
    base: u32,
    derived: Arc<Derived>,
    triangles: Arc<Mesh>,
    original: Arc<Painted>,
    cells: Vec<u32>,
    trees: Vec<PaintTree>,
    touched: bool,
}

impl PartWork {
    fn world(&self) -> &[Vec3] {
        &self.derived.world
    }

    fn corners(&self, t: usize) -> [Vec3; 3] {
        self.triangles.triangles[t].map(|v| self.derived.world[v as usize])
    }

    fn tree(&self, t: usize) -> Option<PaintTree> {
        let c = self.cells[t];
        match c & TAG {
            LEAF => Some(PaintTree::Leaf(c & PAYLOAD)),
            ORIG => PaintTree::decode(&self.original[(c & PAYLOAD) as usize].1).ok(),
            _ => Some(self.trees[(c & PAYLOAD) as usize].clone()),
        }
    }

    /// The state that covers most of triangle `t`.
    fn dominant(&self, t: usize) -> u32 {
        let c = self.cells[t];
        match c & TAG {
            LEAF => c & PAYLOAD,
            _ => self.tree(t).map_or(0, |tree| tree.dominant()),
        }
    }

    fn effective(&self, state: u32) -> u32 {
        if state == 0 {
            self.base
        } else {
            state
        }
    }

    fn set(&mut self, t: usize, tree: PaintTree) {
        self.touched = true;
        match tree {
            PaintTree::Leaf(s) => self.cells[t] = LEAF | s,
            tree => {
                let c = self.cells[t];
                if c & TAG == TREE {
                    self.trees[(c & PAYLOAD) as usize] = tree;
                } else {
                    self.cells[t] = TREE | self.trees.len() as u32;
                    self.trees.push(tree);
                }
            }
        }
    }

    fn grid(&self) -> &Grid {
        self.derived
            .grid
            .get_or_init(|| Grid::build(self.world(), &self.triangles.triangles))
    }

    fn normals(&self) -> &[Vec3] {
        self.derived.normals.get_or_init(|| {
            (0..self.triangles.triangles.len())
                .map(|t| topology::normal(&self.corners(t)))
                .collect()
        })
    }

    fn neighbours(&self) -> &[[u32; 3]] {
        self.derived.neighbours.get_or_init(|| {
            topology::edge_neighbours(&self.triangles.triangles, self.triangles.vertices.len())
        })
    }

    fn shells(&self) -> &(Vec<u32>, usize) {
        self.derived.shells.get_or_init(|| {
            topology::shells(&self.triangles.triangles, self.triangles.vertices.len())
        })
    }

    fn area(&self, t: usize) -> f64 {
        let p = self.corners(t);
        length(cross(sub(p[1], p[0]), sub(p[2], p[0]))) / 2.0
    }

    fn centre(&self, t: usize) -> Vec3 {
        let p = self.corners(t);
        [
            (p[0][0] + p[1][0] + p[2][0]) / 3.0,
            (p[0][1] + p[1][1] + p[2][1]) / 3.0,
            (p[0][2] + p[1][2] + p[2][2]) / 3.0,
        ]
    }

    /// The part's new paint codes.
    fn finish(&self) -> Painted {
        let codes: Vec<Option<Box<str>>> = (0..=MAX_STATE + 17)
            .map(|s| leaf_code(s).map(Into::into))
            .collect();
        let mut out = Vec::new();
        for (t, &c) in self.cells.iter().enumerate() {
            let code: Option<Box<str>> = match c & TAG {
                LEAF => {
                    let s = (c & PAYLOAD) as usize;
                    match codes.get(s) {
                        Some(code) => code.clone(),
                        None => leaf_code(s as u32).map(Into::into),
                    }
                }
                ORIG => Some(self.original[(c & PAYLOAD) as usize].1.clone()),
                _ => self.trees[(c & PAYLOAD) as usize].encode().map(Into::into),
            };
            if let Some(code) = code {
                out.push((t as u32, code));
            }
        }
        out
    }
}

struct Work {
    parts: Vec<PartWork>,
    depth: HashMap<View, Arc<DepthMap>>,
    threads: usize,
}

impl Work {
    fn new(scene: &Scene, threads: usize, cache: &PaintCache, layer: Layer) -> Self {
        let mut parts = Vec::new();
        for (i, o) in scene.objects.iter().enumerate() {
            for (k, part) in o.parts.iter().enumerate() {
                if !part.kind.is_solid() {
                    continue;
                }
                let t = part.transform.then(&o.transform);
                let original = layer_paint(part, layer);
                let mut cells = vec![LEAF; part.mesh.triangles.len()];
                for (j, (tri, _)) in original.iter().enumerate() {
                    if let Some(c) = cells.get_mut(*tri as usize) {
                        *c = ORIG | j as u32;
                    }
                }
                parts.push(PartWork {
                    object: i,
                    part: k,
                    base: if layer == Layer::Color {
                        o.part_slot(k)
                    } else {
                        0
                    },
                    derived: derived(cache, &part.mesh, t),
                    triangles: part.mesh.clone(),
                    original,
                    cells,
                    trees: Vec::new(),
                    touched: false,
                });
            }
        }
        Self {
            parts,
            depth: HashMap::new(),
            threads: threads.max(1),
        }
    }

    fn depth_map(&mut self, view: View) -> Arc<DepthMap> {
        if let Some(d) = self.depth.get(&view) {
            return d.clone();
        }
        let mut bounds = Bounds::EMPTY;
        for p in &self.parts {
            for v in p.world() {
                bounds.add(*v);
            }
        }
        let meshes: Vec<(&[Vec3], &[[u32; 3]])> = self
            .parts
            .iter()
            .map(|p| (p.world(), p.triangles.triangles.as_slice()))
            .collect();
        let d = Arc::new(DepthMap::render(
            view,
            &bounds,
            &meshes,
            2048,
            0.02,
            self.threads,
        ));
        self.depth.insert(view, d.clone());
        d
    }

    /// The part work of the solid parts of `objects`.
    fn targets(&self, objects: &Option<Vec<usize>>) -> Vec<usize> {
        (0..self.parts.len())
            .filter(|&w| {
                objects
                    .as_ref()
                    .is_none_or(|o| o.contains(&self.parts[w].object))
            })
            .collect()
    }

    /// The triangle nearest `point` among `targets`: (part work, triangle);
    /// of several as near (they share the edge or corner), the first.
    fn nearest(&self, targets: &[usize], point: Vec3) -> Option<(usize, usize)> {
        let mut best: Option<(f64, usize, usize)> = None;
        for &w in targets {
            let p = &self.parts[w];
            let grid = p.grid();
            let away: Vec<f64> = grid
                .cells
                .iter()
                .map(|(b, _, _)| b.distance(point))
                .collect();
            let closest = (0..away.len()).min_by(|&a, &b| away[a].total_cmp(&away[b]));
            // The closest cell first: its triangles rule nearly every other
            // cell out.
            for c in closest.into_iter().chain(0..away.len()) {
                // A little slack, for rounding.
                if best.is_some_and(|(b, _, _)| away[c] > b + 1e-9) {
                    continue;
                }
                let (_, s, e) = grid.cells[c];
                for &t in &grid.order[s as usize..e as usize] {
                    let t = t as usize;
                    let d =
                        slicecraft_domain::geometry::point_triangle_distance(point, &p.corners(t));
                    if best.is_none_or(|b| (d, w, t) < b) {
                        best = Some((d, w, t));
                    }
                }
            }
        }
        best.map(|(_, w, t)| (w, t))
    }
}

/// A selection's regions as one (none: everything), the box they stay
/// inside, and the split size their extent suggests.
type Regions = (Option<Box<dyn Region + Send>>, Bounds, Option<f64>);

/// The geometric regions of a selection, and the box they stay inside.
fn regions(select: &Select, work: &mut Work) -> Result<Regions> {
    let mut list: Vec<Box<dyn Region + Send>> = Vec::new();
    let mut b = Bounds {
        min: [f64::NEG_INFINITY; 3],
        max: [f64::INFINITY; 3],
    };
    // The smallest extent, for the default split size.
    let mut extent = f64::INFINITY;
    let clip = |b: &mut Bounds, lo: Vec3, hi: Vec3| {
        for i in 0..3 {
            b.min[i] = b.min[i].max(lo[i]);
            b.max[i] = b.max[i].min(hi[i]);
        }
    };
    let inf = f64::INFINITY;
    if let Some([lo, hi]) = select.z {
        if hi <= lo {
            bail!("z {lo}-{hi}: FROM must be below TO");
        }
        list.push(Box::new(Slab {
            axis: [0.0, 0.0, 1.0],
            lo,
            hi,
        }));
        clip(&mut b, [-inf, -inf, lo], [inf, inf, hi]);
        extent = extent.min(hi - lo);
    }
    if let Some(x) = select.boxed {
        let (lo, hi) = ([x[0], x[1], x[2]], [x[3], x[4], x[5]]);
        if (0..3).any(|i| hi[i] < lo[i]) {
            bail!("box {x:?}: give X0,Y0,Z0 below X1,Y1,Z1");
        }
        list.push(Box::new(BoxRegion(Bounds { min: lo, max: hi })));
        clip(&mut b, lo, hi);
        extent = extent.min((0..3).map(|i| hi[i] - lo[i]).fold(inf, f64::min));
    }
    let mut ellipsoid = |c: Vec3, r: Vec3, b: &mut Bounds| -> Result<()> {
        if r.iter().any(|r| *r <= 0.0) {
            bail!("radii must be above 0");
        }
        list.push(Box::new(Ellipsoid {
            centre: c,
            radii: r,
        }));
        clip(
            b,
            [c[0] - r[0], c[1] - r[1], c[2] - r[2]],
            [c[0] + r[0], c[1] + r[1], c[2] + r[2]],
        );
        extent = extent.min(2.0 * r.iter().copied().fold(inf, f64::min));
        Ok(())
    };
    if let Some([x, y, z, r]) = select.sphere {
        ellipsoid([x, y, z], [r; 3], &mut b)?;
    }
    if let Some([x, y, z, rx, ry, rz]) = select.ellipsoid {
        ellipsoid([x, y, z], [rx, ry, rz], &mut b)?;
    }
    if let Some([x0, y0, z0, x1, y1, z1, r]) = select.cylinder {
        if r <= 0.0 {
            bail!("cylinder radius must be above 0");
        }
        let (a, c) = ([x0, y0, z0], [x1, y1, z1]);
        list.push(Box::new(Capsule { a, b: c, radius: r }));
        clip(
            &mut b,
            [0, 1, 2].map(|i| a[i].min(c[i]) - r),
            [0, 1, 2].map(|i| a[i].max(c[i]) + r),
        );
        extent = extent.min(2.0 * r);
    }
    if let Some(v) = &select.view {
        let axis = v.view.depth_axis().ok_or_else(|| {
            anyhow::anyhow!(
                "paint from front, back, left, right, top, or bottom, not {}",
                v.view.name()
            )
        })?;
        let (right, up, _) = v.view.axes();
        match &v.shape {
            ViewShape::Everything => {}
            ViewShape::Polygon(points) => {
                if points.len() < 3 {
                    bail!("a polygon needs at least 3 points");
                }
                let mask = Mask2D::polygon(points.clone(), 1024);
                let (mut lo, mut hi) = ([inf; 2], [-inf; 2]);
                for p in points {
                    for i in 0..2 {
                        lo[i] = lo[i].min(p[i]);
                        hi[i] = hi[i].max(p[i]);
                    }
                }
                extent = extent.min((hi[0] - lo[0]).min(hi[1] - lo[1]));
                // u and v run along plate axes, possibly reversed.
                let mut blo = [-inf; 3];
                let mut bhi = [inf; 3];
                for (dir, (l, h)) in [(right, (lo[0], hi[0])), (up, (lo[1], hi[1]))] {
                    let i = (0..3).find(|&i| dir[i].abs() > 0.5).expect("an axis view");
                    let (a, c) = (l * dir[i], h * dir[i]);
                    blo[i] = a.min(c);
                    bhi[i] = a.max(c);
                }
                clip(&mut b, blo, bhi);
                list.push(Box::new(Prism { view: v.view, mask }));
            }
            ViewShape::Labels {
                frame,
                labels,
                label,
            } => {
                if frame.view != v.view {
                    bail!("the picture's frame is for the {} view", frame.view.name());
                }
                list.push(Box::new(Prism {
                    view: v.view,
                    mask: Mask2D::labels(frame, labels.clone(), *label),
                }));
            }
        }
        if let Some([lo, hi]) = v.depth_range {
            if hi <= lo {
                bail!("depth_range {lo}..{hi}: FROM must be below TO");
            }
            let mut d = [0.0; 3];
            d[axis] = 1.0;
            list.push(Box::new(Slab {
                axis: d,
                lo,
                hi: hi + 1e-9,
            }));
            let (mut blo, mut bhi) = ([-inf; 3], [inf; 3]);
            blo[axis] = lo;
            bhi[axis] = hi;
            clip(&mut b, blo, bhi);
        }
        if v.visible {
            list.push(Box::new(Visible {
                depth: work.depth_map(v.view),
            }));
        }
    }
    let default_edge = if extent.is_finite() {
        Some((extent / 4.0).clamp(0.2, 2.0))
    } else {
        None
    };
    let region: Option<Box<dyn Region + Send>> = match list.len() {
        0 => None,
        1 => list.pop(),
        _ => Some(Box::new(All(list))),
    };
    Ok((region, b, default_edge))
}

/// Paint `scene` with `ops`, in order. `threads` share the work; `cache`
/// keeps what is worked out about the meshes for the next call.
pub fn paint(
    scene: &mut Scene,
    ops: &[OpSpec],
    threads: usize,
    cache: &PaintCache,
) -> Result<PaintReport> {
    for op in ops {
        if let Some(objects) = &op.objects {
            if let Some(bad) = objects.iter().find(|&&o| o >= scene.objects.len()) {
                bail!("no object {bad}");
            }
        }
        if let Some(s) = op.subdivide {
            if s.is_nan() || s <= 0.0 {
                bail!("subdivide must be above 0 mm");
            }
        }
    }
    // One work per painting the ops change, made when first needed.
    let mut works: Vec<(Layer, Work)> = Vec::new();
    let mut report = PaintReport::default();
    for (i, op) in ops.iter().enumerate() {
        if op.layer != Layer::Color && !matches!(op.kind, OpKind::Paint { .. }) {
            bail!("op {i}: despeckle, grow, and shrink work on colours only");
        }
        let at = match works.iter().position(|(l, _)| *l == op.layer) {
            Some(at) => at,
            None => {
                works.push((op.layer, Work::new(scene, threads, cache, op.layer)));
                works.len() - 1
            }
        };
        let mut r = run_op(&mut works[at].1, op, i)?;
        if op.layer != Layer::Color {
            r.slot = None;
        }
        report.whole += r.whole;
        report.split += r.split;
        report.kept += r.kept;
        let label = match op.kind {
            OpKind::Paint { slot, .. } => format!("op {i} ({})", op.layer.state_name(slot)),
            OpKind::Despeckle { .. } => format!("op {i} (despeckle)"),
            OpKind::Grow { slot, .. } => format!("op {i} (grow slot {slot})"),
            OpKind::Shrink { slot, .. } => format!("op {i} (shrink slot {slot})"),
        };
        if r.whole + r.split == 0 {
            report.warnings.push(format!(
                "{label} changed nothing: no triangle matched, or they already had that slot"
            ));
        }
        if r.kept > 0 {
            report.warnings.push(format!(
                "{label}: {} triangle(s) on the edge have a slicer-made split slicecraft cannot repaint; left as they were",
                r.kept
            ));
        }
        report.ops.push(r);
    }
    // New codes for the parts that changed.
    for (layer, work) in &works {
        for w in work.parts.iter().filter(|w| w.touched) {
            let painted = w.finish();
            let part = &mut scene.objects[w.object].parts[w.part];
            match layer.attribute() {
                None => part.paint = Arc::new(painted),
                Some(name) => {
                    part.other_paint.retain(|(n, _)| n != name);
                    if !painted.is_empty() {
                        part.other_paint.push((name.to_string(), painted));
                    }
                }
            }
        }
    }
    if let Some((_, work)) = works.iter().find(|(l, _)| *l == Layer::Color) {
        report.slots = slot_areas(work);
    }
    Ok(report)
}

struct Candidate {
    t: u32,
    tree: PaintTree,
    whole: bool,
    area: f64,
}

fn run_op(work: &mut Work, op: &OpSpec, index: usize) -> Result<OpReport> {
    let targets = work.targets(&op.objects);
    let mut report = OpReport {
        op: index,
        painted: match &op.kind {
            OpKind::Paint { slot, .. } => op.layer.state_name(*slot),
            OpKind::Despeckle { .. } => "despeckle".into(),
            OpKind::Grow { slot, .. } => format!("grow slot {slot}"),
            OpKind::Shrink { slot, .. } => format!("shrink slot {slot}"),
        },
        ..OpReport::default()
    };
    match &op.kind {
        OpKind::Paint { slot, select } => {
            report.slot = Some(*slot);
            paint_op(work, op, &targets, *slot, select, &mut report)?;
        }
        OpKind::Despeckle { area } => {
            for &w in &targets {
                let part = &mut work.parts[w];
                let states: Vec<u32> = (0..part.cells.len())
                    .map(|t| part.effective(part.dominant(t)))
                    .collect();
                let areas: Vec<f64> = (0..part.cells.len()).map(|t| part.area(t)).collect();
                let changes =
                    surface::despeckle(&states, &areas, part.neighbours(), *area, &|_| false);
                apply_leaves(part, &changes, &areas, &mut report);
            }
        }
        OpKind::Grow {
            slot,
            distance,
            select,
        }
        | OpKind::Shrink {
            slot,
            distance,
            select,
        } => {
            let grow = matches!(op.kind, OpKind::Grow { .. });
            report.slot = Some(*slot);
            for &w in &targets {
                let part = &mut work.parts[w];
                let states: Vec<u32> = (0..part.cells.len())
                    .map(|t| part.effective(part.dominant(t)))
                    .collect();
                let centres: Vec<Vec3> = (0..part.cells.len()).map(|t| part.centre(t)).collect();
                let areas: Vec<f64> = (0..part.cells.len()).map(|t| part.area(t)).collect();
                let neighbours = part.neighbours();
                let border = |t: usize, inside: bool| {
                    (states[t] == *slot) == inside
                        && neighbours[t].iter().any(|&m| {
                            m != topology::NONE && (states[m as usize] == *slot) != inside
                        })
                };
                let over = mask(select);
                let changes = if grow {
                    let sources: Vec<(u32, u32)> = (0..states.len())
                        .filter(|&t| border(t, true))
                        .map(|t| (t as u32, *slot))
                        .collect();
                    surface::spread(&sources, &centres, neighbours, *distance, &|t| {
                        states[t as usize] != *slot && over(states[t as usize])
                    })
                } else {
                    let sources: Vec<(u32, u32)> = (0..states.len())
                        .filter(|&t| border(t, false))
                        .map(|t| (t as u32, states[t]))
                        .collect();
                    surface::spread(&sources, &centres, neighbours, *distance, &|t| {
                        states[t as usize] == *slot
                    })
                };
                apply_leaves(part, &changes, &areas, &mut report);
            }
        }
    }
    Ok(report)
}

/// Whether a slot may be painted over under `only` and `except`.
fn mask(select: &Select) -> impl Fn(u32) -> bool + Sync + '_ {
    move |slot: u32| {
        (select.only.is_empty() || select.only.contains(&slot)) && !select.except.contains(&slot)
    }
}

/// Set whole triangles to effective slots.
fn apply_leaves(part: &mut PartWork, changes: &[(u32, u32)], areas: &[f64], r: &mut OpReport) {
    for &(t, slot) in changes {
        let state = if slot == part.base { 0 } else { slot };
        part.set(t as usize, PaintTree::Leaf(state));
        r.whole += 1;
        r.area += areas[t as usize];
    }
}

fn paint_op(
    work: &mut Work,
    op: &OpSpec,
    targets: &[usize],
    slot: u32,
    select: &Select,
    report: &mut OpReport,
) -> Result<()> {
    let (region, bounds, default_edge) = regions(select, work)?;
    let max_edge = op.subdivide.or(default_edge).unwrap_or(1.0);
    // Triangle-level picks: a shell, a fill.
    let mut shell_pick: Option<(usize, u32)> = None;
    let mut shell_index: Option<usize> = None;
    match select.shell {
        Some(ShellPick::At(p)) => {
            let (w, t) = work
                .nearest(targets, p)
                .ok_or_else(|| anyhow::anyhow!("no triangles to find a shell in"))?;
            let id = work.parts[w].shells().0[t];
            shell_pick = Some((w, id));
        }
        Some(ShellPick::Index(n)) => shell_index = Some(n),
        None => {}
    }
    let mut fill_pick: Option<(usize, Vec<bool>)> = None;
    if let Some(f) = select.fill {
        let (w, seed) = work
            .nearest(targets, f.seed)
            .ok_or_else(|| anyhow::anyhow!("no triangles to fill"))?;
        let part = &work.parts[w];
        let seed_state = part.effective(part.dominant(seed));
        let normals = part.normals();
        let seed_normal = normals[seed];
        let cone = f.seed_angle.clamp(0.0, 180.0).to_radians().cos();
        let accept = |t: u32| {
            select.facing.accepts(normals[t as usize][2])
                && dot(normals[t as usize], seed_normal) >= cone
                && (!f.stop_at_paint || part.effective(part.dominant(t as usize)) == seed_state)
        };
        let set = surface::fill(
            seed as u32,
            part.neighbours(),
            normals,
            f.max_angle,
            &accept,
        );
        fill_pick = Some((w, set));
    }
    // Shell numbers run over an object's solid parts in order.
    let mut shell_offsets: HashMap<usize, usize> = HashMap::new();
    if shell_index.is_some() {
        let mut next: HashMap<usize, usize> = HashMap::new();
        for w in 0..work.parts.len() {
            let o = work.parts[w].object;
            let count = work.parts[w].shells().1;
            let at = next.entry(o).or_insert(0);
            shell_offsets.insert(w, *at);
            *at += count;
        }
    }
    let toward_limit = select.view.as_ref().and_then(|v| {
        let (_, _, toward) = v.view.axes();
        let angle = v.max_angle.or(v.visible.then_some(89.0))?;
        Some((toward, angle.clamp(0.0, 180.0).to_radians().cos()))
    });
    let over_slot = mask(select);
    for &w in targets {
        if let Some((pw, _)) = shell_pick {
            if pw != w {
                continue;
            }
        }
        if let Some((pw, _)) = &fill_pick {
            if *pw != w {
                continue;
            }
        }
        let shell_local: Option<u32> = match (shell_pick, shell_index) {
            (Some((_, id)), _) => Some(id),
            (None, Some(n)) => {
                let off = shell_offsets[&w];
                let count = work.parts[w].shells().1;
                if n < off || n >= off + count {
                    continue;
                }
                Some((n - off) as u32)
            }
            _ => None,
        };
        let part_tris = work.parts[w].triangles.triangles.len();
        let mut candidates: Vec<u32> = Vec::new();
        let bounded = bounds.min.iter().chain(&bounds.max).any(|v| v.is_finite());
        if bounded {
            work.parts[w].grid().query(&bounds, &mut candidates);
        } else {
            candidates = (0..part_tris as u32).collect();
        }
        if let Some(local) = shell_local {
            let ids = &work.parts[w].shells().0;
            candidates.retain(|&t| ids[t as usize] == local);
        }
        if let Some((_, set)) = &fill_pick {
            candidates.retain(|&t| set[t as usize]);
        }
        if candidates.is_empty() {
            continue;
        }
        let part = &work.parts[w];
        let base = part.base;
        let effective = |s: u32| if s == 0 { base } else { s };
        let over = |s: u32| over_slot(effective(s));
        let region = region.as_deref();
        let compute = |chunk: &[u32]| -> (Vec<Candidate>, usize) {
            let mut out = Vec::new();
            let mut kept = 0;
            for &t in chunk {
                let p = part.corners(t as usize);
                let n = topology::normal(&p);
                if n == [0.0; 3] || !select.facing.accepts(n[2]) {
                    continue;
                }
                if let Some((toward, min_cos)) = toward_limit {
                    if dot(n, toward) < min_cos {
                        continue;
                    }
                }
                let coverage = region.map_or(Coverage::Inside, |r| r.classify(&p));
                if coverage == Coverage::Outside {
                    continue;
                }
                let Some(existing) = part.tree(t as usize) else {
                    kept += 1;
                    continue;
                };
                let new = if let (Coverage::Inside, PaintTree::Leaf(s)) = (coverage, &existing) {
                    if !over(*s) || *s == slot {
                        continue;
                    }
                    PaintTree::Leaf(slot)
                } else {
                    let everywhere =
                        slicecraft_domain::fdm::paint::FnRegion(|_: &[Vec3; 3]| Coverage::Inside);
                    let r: &dyn Region = match region {
                        Some(r) => r,
                        None => &everywhere,
                    };
                    match paint_over(
                        p,
                        &existing,
                        &Brush {
                            state: slot,
                            region: r,
                            normal: n,
                            max_edge,
                            max_depth: 8,
                            over: &over,
                        },
                    ) {
                        Ok(tree) => tree,
                        Err(_) => {
                            kept += 1;
                            continue;
                        }
                    }
                };
                if new == existing {
                    continue;
                }
                let area = slot_area(&new, &p, slot) - slot_area(&existing, &p, slot);
                out.push(Candidate {
                    t,
                    whole: matches!(new, PaintTree::Leaf(_)),
                    tree: new,
                    area: area.abs(),
                });
            }
            (out, kept)
        };
        let threads = work.threads;
        let results: Vec<(Vec<Candidate>, usize)> = if candidates.len() < 20_000 || threads == 1 {
            vec![compute(&candidates)]
        } else {
            let size = candidates.len().div_ceil(threads * 4);
            let chunks: Vec<&[u32]> = candidates.chunks(size).collect();
            let next = std::sync::atomic::AtomicUsize::new(0);
            let mut all: Vec<(usize, (Vec<Candidate>, usize))> = std::thread::scope(|s| {
                let handles: Vec<_> = (0..threads)
                    .map(|_| {
                        s.spawn(|| {
                            let mut mine = Vec::new();
                            loop {
                                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                if i >= chunks.len() {
                                    break;
                                }
                                mine.push((i, compute(chunks[i])));
                            }
                            mine
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .flat_map(|h| h.join().expect("a paint worker panicked"))
                    .collect()
            });
            all.sort_by_key(|(i, _)| *i);
            all.into_iter().map(|(_, r)| r).collect()
        };
        let part = &mut work.parts[w];
        for (list, kept) in results {
            report.kept += kept;
            for c in list {
                if c.whole {
                    report.whole += 1;
                } else {
                    report.split += 1;
                }
                report.area += c.area;
                part.set(c.t as usize, c.tree);
            }
        }
    }
    Ok(())
}

fn slot_area(tree: &PaintTree, p: &[Vec3; 3], state: u32) -> f64 {
    if let PaintTree::Leaf(s) = tree {
        return if *s == state {
            length(cross(sub(p[1], p[0]), sub(p[2], p[0]))) / 2.0
        } else {
            0.0
        };
    }
    let mut out = Vec::new();
    tree.areas(p, &mut out);
    out.into_iter()
        .filter(|(s, _)| *s == state)
        .map(|(_, a)| a)
        .sum()
}

/// Surface per slot over every solid part.
fn slot_areas(work: &Work) -> Vec<SlotArea> {
    let mut out: Vec<SlotArea> = Vec::new();
    let mut add = |slot: u32, area: f64| match out.iter_mut().find(|s| s.slot == slot) {
        Some(s) => s.area += area,
        None => out.push(SlotArea { slot, area }),
    };
    let mut areas = Vec::new();
    for part in &work.parts {
        for t in 0..part.cells.len() {
            let c = part.cells[t];
            if c & TAG == LEAF {
                add(part.effective(c & PAYLOAD), part.area(t));
            } else if let Some(tree) = part.tree(t) {
                areas.clear();
                tree.areas(&part.corners(t), &mut areas);
                for (s, a) in &areas {
                    add(part.effective(*s), *a);
                }
            }
        }
    }
    out.sort_by_key(|s| s.slot);
    for s in &mut out {
        s.area = (s.area * 100.0).round() / 100.0;
    }
    out
}

/// Surface per slot and islands smaller than 1 mm² per slot, for every
/// solid part of `scene`: what `fdm_info` reports about paint.
pub fn paint_summary(scene: &Scene) -> Vec<SlotSummary> {
    let work = Work::new(scene, 1, &PaintCache::default(), Layer::Color);
    let mut out: Vec<SlotSummary> = slot_areas(&work)
        .into_iter()
        .map(|a| SlotSummary {
            slot: a.slot,
            area: a.area,
            small_islands: 0,
        })
        .collect();
    for part in work.parts.iter().filter(|p| !p.original.is_empty()) {
        let states: Vec<u32> = (0..part.cells.len())
            .map(|t| part.effective(part.dominant(t)))
            .collect();
        let neighbours = part.neighbours();
        let mut seen = vec![false; states.len()];
        let mut stack = Vec::new();
        for start in 0..states.len() {
            if seen[start] {
                continue;
            }
            let s = states[start];
            seen[start] = true;
            stack.push(start as u32);
            let mut area = 0.0;
            while let Some(t) = stack.pop() {
                area += part.area(t as usize);
                for &m in &neighbours[t as usize] {
                    if m != topology::NONE && !seen[m as usize] && states[m as usize] == s {
                        seen[m as usize] = true;
                        stack.push(m);
                    }
                }
            }
            if area < 1.0 {
                match out.iter_mut().find(|x| x.slot == s) {
                    Some(x) => x.small_islands += 1,
                    None => out.push(SlotSummary {
                        slot: s,
                        area: 0.0,
                        small_islands: 1,
                    }),
                }
            }
        }
    }
    out
}

/// Painted triangles of a scene, split pieces counted one by one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaintCounts {
    /// `(slot, triangles)`, by slot.
    pub slots: Vec<(u32, usize)>,
    /// `(kind, triangles)` of support and seam paint, for example
    /// `supports enforce`.
    pub other: Vec<(String, usize)>,
}

/// Count the colour, support, and seam paint of a scene.
pub fn paint_counts(scene: &Scene) -> PaintCounts {
    let states = |code: &str| {
        let mut states = Vec::new();
        if let Ok(tree) = PaintTree::decode(code) {
            tree.states(&mut states);
        }
        states
    };
    let mut slots: BTreeMap<u32, usize> = BTreeMap::new();
    let mut other: BTreeMap<String, usize> = BTreeMap::new();
    for part in scene.objects.iter().flat_map(|o| &o.parts) {
        for slot in part.paint.iter().flat_map(|(_, code)| states(code)) {
            if slot > 0 {
                *slots.entry(slot).or_default() += 1;
            }
        }
        for (name, list) in &part.other_paint {
            let Some(layer) = [Layer::Supports, Layer::Seam]
                .into_iter()
                .find(|l| l.attribute() == Some(name))
            else {
                continue;
            };
            for state in list.iter().flat_map(|(_, code)| states(code)) {
                let what = match state {
                    ENFORCE => "enforce",
                    BLOCK => "block",
                    _ => continue,
                };
                *other.entry(format!("{} {what}", layer.name())).or_default() += 1;
            }
        }
    }
    PaintCounts {
        slots: slots.into_iter().collect(),
        other: other.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::geometry::Transform;
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::Object;

    fn paint_(s: &mut Scene, ops: &[OpSpec], threads: usize) -> Result<PaintReport> {
        paint(s, ops, threads, &PaintCache::default())
    }

    fn op(slot: u32, select: Select) -> OpSpec {
        OpSpec {
            objects: None,
            layer: Layer::Color,
            kind: OpKind::Paint { slot, select },
            subdivide: None,
        }
    }

    fn cube() -> Scene {
        let mut o = Object::from_mesh("c", Mesh::cuboid([0.0; 3], [40.0, 30.0, 10.0]));
        o.transform = Transform::translation([-100.0, 0.0, 7.0]);
        Scene {
            objects: vec![o],
            ..Scene::default()
        }
    }

    #[test]
    fn the_nearest_triangle_is_the_one_a_full_search_finds() {
        let mut scene = cube();
        let ball = Mesh::cylinder([5.0, 5.0], 9.0, 0.0, 30.0, 600);
        scene.objects.push(Object::from_mesh("round", ball));
        let cache = PaintCache::default();
        let work = Work::new(&scene, 1, &cache, Layer::Color);
        let targets = [0, 1];
        let full = |p: Vec3| {
            let mut best = (f64::INFINITY, 0, 0);
            for w in targets {
                for t in 0..work.parts[w].triangles.triangles.len() {
                    let d = slicecraft_domain::geometry::point_triangle_distance(
                        p,
                        &work.parts[w].corners(t),
                    );
                    if d < best.0 {
                        best = (d, w, t);
                    }
                }
            }
            (best.1, best.2)
        };
        for i in 0..200 {
            let f = f64::from(i);
            let p = [
                (f * 37.7) % 160.0 - 120.0,
                (f * 11.3) % 60.0 - 20.0,
                (f * 5.9) % 50.0 - 10.0,
            ];
            assert_eq!(work.nearest(&targets, p), Some(full(p)), "{p:?}");
        }
        assert_eq!(work.nearest(&[], [0.0; 3]), None);
    }

    #[test]
    fn bands_and_facing_paint_whole_and_split_triangles() {
        let mut s = cube();
        // The cube spans z 7..17: top faces inside, sides cross the band.
        let band = Select {
            z: Some([12.0, 20.0]),
            ..Select::default()
        };
        let mut o = op(2, band);
        o.subdivide = Some(1.0);
        let r = paint_(&mut s, &[o], 2).unwrap();
        assert_eq!((r.whole, r.split), (2, 8), "{r:?}");
        let up = Select {
            facing: Facing::Up,
            ..Select::default()
        };
        let r = paint_(&mut s, &[op(4, up)], 2).unwrap();
        assert_eq!(r.whole, 2);
        let total: f64 = r.slots.iter().map(|s| s.area).sum();
        assert!(
            (total - 2.0 * (1200.0 + 400.0 + 300.0)).abs() < 0.1,
            "{r:?}"
        );
    }

    #[test]
    fn touching_boxes_leave_no_seam() {
        let mut s = Scene {
            objects: vec![Object::from_mesh(
                "box",
                Mesh::cuboid([0.0; 3], [40.0, 30.0, 20.0]),
            )],
            ..Scene::default()
        };
        let left = Select {
            boxed: Some([-1.0, -1.0, -1.0, 20.0, 31.0, 21.0]),
            ..Select::default()
        };
        let right = Select {
            boxed: Some([20.0, -1.0, -1.0, 41.0, 31.0, 21.0]),
            ..Select::default()
        };
        let r = paint_(&mut s, &[op(2, left), op(2, right)], 1).unwrap();
        assert_eq!(r.kept, 0);
        // Every triangle ends whole in slot 2.
        let p = &s.objects[0].parts[0].paint;
        assert_eq!(p.len(), 12, "{p:?}");
        assert!(p.iter().all(|(_, c)| &**c == "8"), "{p:?}");
    }

    #[test]
    fn a_front_polygon_paints_the_front_only_and_masks_hold() {
        let mut s = Scene {
            objects: vec![Object::from_mesh(
                "box",
                Mesh::cuboid([0.0; 3], [10.0, 10.0, 10.0]),
            )],
            ..Scene::default()
        };
        let front = Select {
            view: Some(ViewSelect {
                view: View::Front,
                shape: ViewShape::Polygon(vec![
                    [-1.0, -1.0],
                    [11.0, -1.0],
                    [11.0, 11.0],
                    [-1.0, 11.0],
                ]),
                visible: true,
                depth_range: None,
                max_angle: None,
            }),
            ..Select::default()
        };
        let r = paint_(&mut s, &[op(3, front)], 2).unwrap();
        assert_eq!(r.whole, 2, "the front face only: {r:?}");
        // Recolour slot 3 to 4 everywhere; slot 1 stays.
        let recolor = Select {
            only: vec![3],
            ..Select::default()
        };
        let r = paint_(&mut s, &[op(4, recolor)], 2).unwrap();
        assert_eq!(r.whole, 2);
        let s4 = r.slots.iter().find(|a| a.slot == 4).unwrap();
        assert!((s4.area - 100.0).abs() < 1e-6);
    }

    #[test]
    fn a_label_picture_paints_its_slots_from_the_front() {
        // A 10 mm cube seen from the front in a 10 x 10 picture of 1 mm
        // pixels: the left half is label 0 (slot 2), the right half label 1
        // (slot 3).
        let mut s = Scene {
            objects: vec![Object::from_mesh(
                "box",
                Mesh::cuboid([0.0; 3], [10.0, 10.0, 10.0]),
            )],
            ..Scene::default()
        };
        let frame = ViewFrame {
            view: View::Front,
            origin: [0.0, 10.0],
            mm_per_px: 1.0,
            width: 10,
            height: 10,
        };
        let labels: Arc<Vec<u8>> =
            Arc::new((0..100).map(|i| if i % 10 < 5 { 0 } else { 1 }).collect());
        let label = |label: u8, slot: u32| {
            op(
                slot,
                Select {
                    view: Some(ViewSelect {
                        view: View::Front,
                        shape: ViewShape::Labels {
                            frame,
                            labels: labels.clone(),
                            label,
                        },
                        visible: true,
                        depth_range: None,
                        max_angle: None,
                    }),
                    ..Select::default()
                },
            )
        };
        let mut o2 = label(0, 2);
        o2.subdivide = Some(0.5);
        let r = paint_(&mut s, &[o2, label(1, 3)], 1).unwrap();
        let area = |slot| {
            r.slots
                .iter()
                .find(|a| a.slot == slot)
                .map_or(0.0, |a| a.area)
        };
        assert!((area(2) - 50.0).abs() < 1.0, "{r:?}");
        assert!((area(3) - 50.0).abs() < 1.0, "{r:?}");
        assert!((area(1) - 500.0).abs() < 1.0, "the other faces: {r:?}");
    }

    #[test]
    fn shells_fill_and_cleanup() {
        let mut m = Mesh::cuboid([0.0; 3], [10.0; 3]);
        m.append(&Mesh::cuboid([20.0, 0.0, 0.0], [30.0, 10.0, 10.0]));
        let mut s = Scene {
            objects: vec![Object::from_mesh("two", m)],
            ..Scene::default()
        };
        let second = Select {
            shell: Some(ShellPick::Index(1)),
            ..Select::default()
        };
        let r = paint_(&mut s, &[op(2, second)], 1).unwrap();
        assert_eq!(r.whole, 12);
        let near = Select {
            shell: Some(ShellPick::At([-5.0, 5.0, 5.0])),
            ..Select::default()
        };
        let r = paint_(&mut s, &[op(3, near)], 1).unwrap();
        assert_eq!(r.whole, 12);
        // A fill from the top of the first box stops at its edges.
        let fill = Select {
            fill: Some(FillSpec {
                seed: [5.0, 5.0, 10.0],
                max_angle: 30.0,
                seed_angle: 180.0,
                stop_at_paint: true,
            }),
            ..Select::default()
        };
        let r = paint_(&mut s, &[op(4, fill)], 1).unwrap();
        assert_eq!(r.whole, 2);
        // Despeckle: the 100 mm² top is not a speck at 50 mm², is at 150.
        let small = OpSpec {
            objects: None,
            layer: Layer::Color,
            kind: OpKind::Despeckle { area: 50.0 },
            subdivide: None,
        };
        assert_eq!(paint_(&mut s, &[small], 1).unwrap().ops[0].whole, 0);
        let big = OpSpec {
            objects: None,
            layer: Layer::Color,
            kind: OpKind::Despeckle { area: 150.0 },
            subdivide: None,
        };
        assert_eq!(paint_(&mut s, &[big], 1).unwrap().ops[0].whole, 2);
        // Erase: slot 0 everywhere leaves no paint.
        let all = Select {
            facing: Facing::Any,
            only: vec![1, 2, 3, 4],
            ..Select::default()
        };
        paint_(&mut s, &[op(0, all)], 1).unwrap();
        assert!(s.objects[0].parts[0].paint.is_empty());
    }

    #[test]
    fn support_paint_goes_to_its_own_layer() {
        let mut s = cube();
        let mut enforce = op(
            ENFORCE,
            Select {
                facing: Facing::Down,
                ..Select::default()
            },
        );
        enforce.layer = Layer::Supports;
        let mut block = op(
            BLOCK,
            Select {
                facing: Facing::Up,
                ..Select::default()
            },
        );
        block.layer = Layer::Supports;
        let r = paint_(
            &mut s,
            &[
                enforce,
                block,
                op(
                    3,
                    Select {
                        facing: Facing::Up,
                        ..Select::default()
                    },
                ),
            ],
            1,
        )
        .unwrap();
        assert_eq!(r.ops[0].painted, "supports enforce");
        assert_eq!(r.ops[0].slot, None);
        let part = &s.objects[0].parts[0];
        let supports = &part
            .other_paint
            .iter()
            .find(|(n, _)| n == "paint_supports")
            .unwrap()
            .1;
        assert_eq!(supports.len(), 4, "{supports:?}");
        assert_eq!(part.paint.len(), 2, "colours apart");
        // Clearing every support state removes the attribute.
        let mut none = op(
            0,
            Select {
                facing: Facing::Any,
                only: vec![1, 2],
                ..Select::default()
            },
        );
        none.layer = Layer::Supports;
        paint_(&mut s, &[none], 1).unwrap();
        assert!(s.objects[0].parts[0].other_paint.is_empty());
    }

    #[test]
    fn a_band_narrower_than_the_triangles_still_paints_every_wall() {
        // A 40 x 30 x 20 box: each wall is two triangles from z 0 to 20, so no
        // corner and no centre is in the band 4..6.
        let mut s = Scene {
            objects: vec![Object::from_mesh(
                "box",
                Mesh::cuboid([0.0; 3], [40.0, 30.0, 20.0]),
            )],
            ..Scene::default()
        };
        let band = Select {
            z: Some([4.0, 6.0]),
            ..Select::default()
        };
        let r = paint_(&mut s, &[op(2, band)], 1).unwrap();
        assert_eq!((r.whole, r.split), (0, 8), "{r:?}");
        assert_eq!(s.objects[0].parts[0].paint.len(), 8);
    }

    #[test]
    fn grow_and_shrink_move_a_border() {
        // A strip of squares along X.
        let mut m = Mesh::default();
        for x in 0..=20 {
            m.vertices.push([x as f32, 0.0, 0.0]);
            m.vertices.push([x as f32, 1.0, 0.0]);
        }
        for x in 0..20u32 {
            let (a, b, c, d) = (2 * x, 2 * x + 2, 2 * x + 3, 2 * x + 1);
            m.triangles.push([a, b, c]);
            m.triangles.push([a, c, d]);
        }
        let mut s = Scene {
            objects: vec![Object::from_mesh("strip", m)],
            ..Scene::default()
        };
        let half = Select {
            boxed: Some([-1.0, -1.0, -1.0, 10.0, 2.0, 1.0]),
            ..Select::default()
        };
        paint_(&mut s, &[op(2, half)], 1).unwrap();
        let grow = OpSpec {
            objects: None,
            layer: Layer::Color,
            kind: OpKind::Grow {
                slot: 2,
                distance: 2.0,
                select: Select::default(),
            },
            subdivide: None,
        };
        let r = paint_(&mut s, &[grow], 1).unwrap();
        let s2 = r.slots.iter().find(|a| a.slot == 2).unwrap().area;
        assert!(s2 > 10.5 && s2 < 13.5, "{r:?}");
        let shrink = OpSpec {
            objects: None,
            layer: Layer::Color,
            kind: OpKind::Shrink {
                slot: 2,
                distance: 4.0,
                select: Select::default(),
            },
            subdivide: None,
        };
        let r = paint_(&mut s, &[shrink], 1).unwrap();
        let s2 = r.slots.iter().find(|a| a.slot == 2).unwrap().area;
        assert!(s2 < 10.0, "{r:?}");
    }
}
