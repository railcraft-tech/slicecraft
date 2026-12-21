//! A scene as a resin slicer's project: one model per printed object, and
//! slicecraft's supports taken apart into pieces, each tree of pieces given
//! to the model its tips hold.

use std::collections::HashMap;

use anyhow::{bail, Result};
use serde::Serialize;
use slicecraft_domain::geometry::{Bounds, Vec3};
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::project::{
    pieces, PieceKind, ProjectModel, ResinProject, SupportPiece,
};
use slicecraft_domain::resin::Plate;
use slicecraft_domain::scene::Scene;

use super::cavities::{cavities, CavityReport};
use super::supports::is_supports;
use crate::ports::{PreviewRenderer, ResinProjects};

/// Thumbnail size, pixels.
pub const THUMBNAIL: (u32, u32) = (640, 480);

/// One model of a project, as reported.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ModelSummary {
    /// The object's name.
    pub name: String,
    /// Where it is: the centre of its box in X and Y, and its bottom in Z, plate mm (the plate centre is X = Y = 0).
    pub position: Vec3,
    /// Its size, mm.
    pub size: Vec3,
    /// Triangles of the model.
    pub triangles: usize,
    /// Its support pieces by kind.
    pub supports: Vec<PieceCount>,
    /// Empty space the model and its supports close in on every side, where resin is trapped (CHITUBOX warns of it); none when not checked.
    pub cavities: Option<CavityReport>,
}

/// How many support pieces of one kind.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct PieceCount {
    /// The kind of piece.
    pub kind: PieceKind,
    /// How many.
    pub count: usize,
}

/// Distance from `p` to the box `b`, 0 inside.
fn box_distance(b: &Bounds, p: Vec3) -> f64 {
    let d: [f64; 3] = [0, 1, 2].map(|i| (b.min[i] - p[i]).max(p[i] - b.max[i]).max(0.0));
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// The model whose box is nearest `p`; of boxes `p` is in (a part under
/// an arch, inside a ring), the smallest; then the first.
fn nearest(boxes: &[Bounds], p: Vec3) -> usize {
    let volume = |b: &Bounds| {
        let s = b.size();
        s[0] * s[1] * s[2]
    };
    let mut best = (f64::INFINITY, f64::INFINITY, 0);
    for (k, b) in boxes.iter().enumerate() {
        let d = box_distance(b, p);
        let v = volume(b);
        if d < best.0 || (d == best.0 && v < best.1) {
            best = (d, v, k);
        }
    }
    best.2
}

/// Where a piece joins others: the ends of a cone, the centre of a ball.
fn joints(p: &SupportPiece) -> Vec<Vec3> {
    match p.kind {
        PieceKind::Tip | PieceKind::StandTip | PieceKind::Pillar | PieceKind::Base => {
            vec![p.top, p.bottom]
        }
        PieceKind::Joint => vec![[0, 1, 2].map(|i| (p.top[i] + p.bottom[i]) / 2.0)],
        PieceKind::Pad | PieceKind::Other => Vec::new(),
    }
}

/// Trees of pieces: pieces that meet at a joint (within 0.01 mm) share a
/// tree. Returns each piece's tree.
fn trees(supports: &[SupportPiece]) -> Vec<usize> {
    const CELL: f64 = 0.01;
    let mut parent: Vec<usize> = (0..supports.len()).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let key = |p: Vec3| p.map(|c| (c / CELL).floor() as i64);
    let mut grid: HashMap<[i64; 3], Vec<(Vec3, usize)>> = HashMap::new();
    for (k, piece) in supports.iter().enumerate() {
        for j in joints(piece) {
            let c = key(j);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        let Some(near) = grid.get(&[c[0] + dx, c[1] + dy, c[2] + dz]) else {
                            continue;
                        };
                        for &(q, other) in near {
                            let d = [0, 1, 2].map(|i| q[i] - j[i]);
                            if d.iter().all(|x| x.abs() <= CELL) {
                                let (a, b) = (find(&mut parent, k), find(&mut parent, other));
                                parent[a] = b;
                            }
                        }
                    }
                }
            }
            grid.entry(c).or_default().push((j, k));
        }
    }
    (0..supports.len()).map(|k| find(&mut parent, k)).collect()
}

/// The scene as a project: every object with printed parts is a model (in
/// plate coordinates, as the scene has it), and the supports slicecraft
/// added (objects marked as its supports) are split into pieces. A tree of
/// pieces goes to the model most of its tips touch; the pad, and pieces
/// that are none of slicecraft's shapes, to the nearest model, the pad to
/// the model with the most pieces.
pub fn build(scene: &Scene) -> Result<ResinProject> {
    let mut models: Vec<ProjectModel> = Vec::new();
    let mut loose: Vec<SupportPiece> = Vec::new();
    for o in &scene.objects {
        let mesh = o.world_mesh();
        if mesh.is_empty() {
            continue;
        }
        if is_supports(o) {
            loose.extend(pieces(&mesh));
        } else {
            models.push(ProjectModel {
                name: o.name.clone(),
                mesh,
                supports: Vec::new(),
            });
        }
    }
    if models.is_empty() {
        bail!("nothing printed: no object with a printed part besides supports");
    }
    let boxes: Vec<Bounds> = models.iter().map(ProjectModel::bounds).collect();
    let tree = trees(&loose);
    // Votes of each tree's tips for a model.
    let mut votes: HashMap<usize, Vec<usize>> = HashMap::new();
    for (k, p) in loose.iter().enumerate() {
        if matches!(p.kind, PieceKind::Tip | PieceKind::StandTip) {
            let at = if p.kind == PieceKind::Tip {
                p.top
            } else {
                p.bottom
            };
            votes
                .entry(tree[k])
                .or_insert_with(|| vec![0; models.len()])[nearest(&boxes, at)] += 1;
        }
    }
    let owner_of_tree = |t: usize, fallback: usize| -> usize {
        votes.get(&t).map_or(fallback, |v| {
            let mut best = 0;
            for (m, n) in v.iter().enumerate() {
                if *n > v[best] {
                    best = m;
                }
            }
            best
        })
    };
    let mut owner: Vec<Option<usize>> = vec![None; loose.len()];
    for (k, p) in loose.iter().enumerate() {
        if p.kind != PieceKind::Pad {
            owner[k] = Some(owner_of_tree(tree[k], nearest(&boxes, p.top)));
        }
    }
    let mut count = vec![0usize; models.len()];
    for m in owner.iter().flatten() {
        count[*m] += 1;
    }
    let most = (0..models.len())
        .max_by_key(|&m| (count[m], usize::MAX - m))
        .unwrap_or(0);
    for (k, p) in loose.into_iter().enumerate() {
        let m = owner[k].unwrap_or(most);
        models[m].supports.push(p);
    }
    Ok(ResinProject { models })
}

/// What a project holds, model by model.
pub fn summarize(project: &ResinProject) -> Vec<ModelSummary> {
    // + 0.0 turns -0 into 0.
    let round = |v: Vec3| v.map(|c| (c * 1000.0).round() / 1000.0 + 0.0);
    project
        .models
        .iter()
        .map(|m| {
            let b = m.bounds();
            let c = b.center();
            ModelSummary {
                name: m.name.clone(),
                position: round([c[0], c[1], b.min[2]]),
                size: round(b.size()),
                triangles: m.mesh.triangles.len(),
                cavities: None,
                supports: m
                    .piece_counts()
                    .into_iter()
                    .map(|(kind, count)| PieceCount { kind, count })
                    .collect(),
            }
        })
        .collect()
}

/// Each model's cavities with its supports, as it prints: sliced every
/// `layer_height` mm at `pixel_mm` pixels; those under `min_volume` mm³
/// only counted.
pub fn check_cavities(
    project: &ResinProject,
    layer_height: f64,
    pixel_mm: f64,
    threads: usize,
    min_volume: f64,
) -> Vec<CavityReport> {
    project
        .models
        .iter()
        .map(|m| {
            let mut printed = m.mesh.clone();
            for p in &m.supports {
                printed.append(&p.mesh);
            }
            cavities(&printed, layer_height, pixel_mm, threads, min_volume)
        })
        .collect()
}

/// What would go wrong printing the project on `plate`: models and
/// supports off the plate or below it, models in mid-air without supports,
/// and supports that could not be taken apart.
pub fn warnings(project: &ResinProject, plate: &Plate) -> Vec<String> {
    let mut out = Vec::new();
    let unknown: usize = project
        .models
        .iter()
        .map(|m| {
            m.supports
                .iter()
                .filter(|p| p.kind == PieceKind::Other)
                .count()
        })
        .sum();
    if unknown > 0 {
        out.push(format!(
            "{unknown} support part(s) are not slicecraft's pieces as built (an STL welds touching pieces together; a rotated or mirrored supports object changes their shape): each is one CHITUBOX support, printed as it is but not edited as tips and pillars"
        ));
    }
    let mut all = Bounds::EMPTY;
    for m in &project.models {
        let b = m.bounds();
        all = all.union(&b);
        for p in &m.supports {
            all = all.union(&p.bounds());
        }
        if m.supports.is_empty() && b.min[2] > 0.05 {
            out.push(format!(
                "{} is {:.2} mm above the plate with no supports: it prints in mid-air",
                m.name, b.min[2]
            ));
        }
    }
    if let Err(e) = plate.fits(&all) {
        out.push(e);
    }
    if all.min[2] < -1e-3 {
        out.push(format!(
            "the print goes {:.3} mm below the plate",
            -all.min[2]
        ));
    }
    out
}

/// Every model and support as one mesh, for a picture.
pub fn whole(project: &ResinProject) -> Mesh {
    let mut out = Mesh::default();
    for m in &project.models {
        out.append(&m.mesh);
        for p in &m.supports {
            out.append(&p.mesh);
        }
    }
    out
}

/// Write `project` to `path` with a picture of it. Returns the bytes written.
pub fn write(
    project: &ResinProject,
    files: &dyn ResinProjects,
    renderer: &dyn PreviewRenderer,
    path: &std::path::Path,
) -> Result<u64> {
    let picture = renderer.render(&whole(project), THUMBNAIL.0, THUMBNAIL.1);
    files.write(project, &picture, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resin::supports::MARK;
    use slicecraft_domain::scene::Object;

    fn supported(at: f64) -> Vec<SupportPiece> {
        let cone = |top: Vec3, bottom: Vec3, rt: f64, rb: f64, kind| SupportPiece {
            kind,
            top,
            bottom,
            top_radius: rt,
            bottom_radius: rb,
            mesh: Mesh::cuboid(
                [top[0] - 0.1, top[1] - 0.1, bottom[2]],
                [top[0] + 0.1, top[1] + 0.1, top[2]],
            ),
        };
        vec![
            cone([at, 0.0, 10.0], [at, 0.0, 8.0], 0.2, 0.5, PieceKind::Tip),
            cone([at, 0.0, 8.0], [at, 0.0, 2.0], 0.5, 0.5, PieceKind::Pillar),
            cone([at, 0.0, 2.0], [at, 0.0, 1.0], 0.5, 1.5, PieceKind::Base),
        ]
    }

    #[test]
    fn trees_join_at_shared_ends() {
        let mut s = supported(0.0);
        s.extend(supported(30.0));
        let t = trees(&s);
        assert_eq!(t[0], t[1]);
        assert_eq!(t[1], t[2]);
        assert_ne!(t[2], t[3]);
        assert_eq!(t[3], t[5]);
    }

    #[test]
    fn supports_go_to_the_model_their_tips_hold() {
        let mut scene = Scene::default();
        scene.objects.push(Object::from_mesh(
            "a",
            Mesh::cuboid([-5.0, -5.0, 10.0], [5.0, 5.0, 15.0]),
        ));
        scene.objects.push(Object::from_mesh(
            "b",
            Mesh::cuboid([25.0, -5.0, 10.0], [35.0, 5.0, 15.0]),
        ));
        // A real support tree under each, as the builder makes them.
        let mut s = Object::from_mesh("Supports", Mesh::default());
        let mut mesh = Mesh::default();
        for x in [0.0, 30.0] {
            let model = Mesh::cuboid([x - 5.0, -5.0, 10.0], [x + 5.0, 5.0, 15.0]);
            let index = slicecraft_domain::resin::supports::ModelIndex::new(&model);
            let set =
                slicecraft_domain::resin::supports::SupportSettings::preset("medium").unwrap();
            let points = slicecraft_domain::resin::supports::support_points(
                &index,
                &[],
                set.spacing,
                set.overhang_angle,
            );
            let (m, _) = slicecraft_domain::resin::supports::build_supports(&index, &points, &set);
            mesh.append(&m);
        }
        s.parts[0].mesh = std::sync::Arc::new(mesh);
        s.settings.push((MARK.0.into(), MARK.1.into()));
        scene.objects.push(s);
        let p = build(&scene).unwrap();
        assert_eq!(p.models.len(), 2);
        for (m, x) in p.models.iter().zip([0.0, 30.0]) {
            assert!(!m.supports.is_empty());
            for piece in m.supports.iter().filter(|p| p.kind != PieceKind::Pad) {
                assert!(
                    (piece.top[0] - x).abs() < 10.0,
                    "{} {:?}",
                    m.name,
                    piece.top
                );
            }
        }
        // Each tree has its own pad; both pads go somewhere, once.
        let pads: usize = p
            .models
            .iter()
            .map(|m| {
                m.supports
                    .iter()
                    .filter(|p| p.kind == PieceKind::Pad)
                    .count()
            })
            .sum();
        assert_eq!(pads, 2);
        let summary = summarize(&p);
        assert_eq!(summary[0].name, "a");
        assert_eq!(summary[0].position, [0.0, 0.0, 10.0]);
        assert!(summary[0]
            .supports
            .iter()
            .any(|c| c.kind == PieceKind::Tip && c.count > 0));
        let plate = Plate {
            width_px: 15120,
            height_px: 6230,
            pixel_mm: [0.014, 0.019],
            height_mm: 220.0,
            mirror_x: false,
            mirror_y: false,
        };
        assert!(
            warnings(&p, &plate).is_empty(),
            "{:?}",
            warnings(&p, &plate)
        );
    }

    #[test]
    fn a_tip_inside_two_boxes_goes_to_the_smaller() {
        let arch = Bounds {
            min: [-20.0, -20.0, 0.0],
            max: [20.0, 20.0, 30.0],
        };
        let inner = Bounds {
            min: [-2.0, -2.0, 5.0],
            max: [2.0, 2.0, 9.0],
        };
        assert_eq!(nearest(&[arch, inner], [0.0, 0.0, 5.0]), 1);
        assert_eq!(nearest(&[arch, inner], [15.0, 0.0, 25.0]), 0);
    }

    #[test]
    fn a_model_in_mid_air_is_warned_about() {
        let mut scene = Scene::default();
        scene.objects.push(Object::from_mesh(
            "a",
            Mesh::cuboid([0.0, 0.0, 3.0], [5.0, 5.0, 8.0]),
        ));
        let p = build(&scene).unwrap();
        let plate = Plate {
            width_px: 15120,
            height_px: 6230,
            pixel_mm: [0.014, 0.019],
            height_mm: 220.0,
            mirror_x: false,
            mirror_y: false,
        };
        let w = warnings(&p, &plate);
        assert!(w.iter().any(|w| w.contains("mid-air")), "{w:?}");
        let empty = Scene::default();
        assert!(build(&empty).is_err());
    }
}
