//! Mesh use cases: inspect, transform, size, scale, and place models.

pub mod scale;

pub use scale::{
    plan_scale, scale_text, size, size_text, ScalePlan, ScaleReport, ScaleRequest, SizeReport,
};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use slicecraft_domain::geometry::Transform;
use slicecraft_domain::geometry::{Bounds, Vec3};
use slicecraft_domain::mesh::{Mesh, MeshStats};
use slicecraft_domain::scene::{ObjectInfo, Scene};

use crate::resin::layers::Sampling;

/// One step of a transform, applied in the order given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// Factors along X, Y, Z.
    Scale([f64; 3]),
    /// Degrees about X, then Y, then Z.
    Rotate([f64; 3]),
    /// Millimetres.
    Translate([f64; 3]),
    /// Mirror across the planes whose axes are true.
    Mirror([bool; 3]),
    /// Centre the bounding box on this XY point.
    Center([f64; 2]),
    /// Put the lowest point on Z = 0.
    Drop,
}

/// Apply `steps` to every object of `scene`, as one rigid group.
pub fn transform(scene: &mut Scene, steps: &[Step]) {
    for step in steps {
        let t = match step {
            Step::Scale(s) => about_center(scene, Transform::scale(*s)),
            Step::Rotate(r) => about_center(scene, Transform::rotation_deg(*r)),
            Step::Translate(d) => Transform::translation(*d),
            Step::Mirror(m) => about_center(
                scene,
                Transform::scale(m.map(|flip| if flip { -1.0 } else { 1.0 })),
            ),
            Step::Center([x, y]) => {
                let c = scene.bounds().center();
                Transform::translation([x - c[0], y - c[1], 0.0])
            }
            Step::Drop => {
                let b = scene.bounds();
                Transform::translation([0.0, 0.0, if b.is_empty() { 0.0 } else { -b.min[2] }])
            }
        };
        for o in &mut scene.objects {
            o.transform = o.transform.then(&t);
        }
    }
}

/// `t` applied about the centre of the scene's bounding box.
fn about_center(scene: &Scene, t: Transform) -> Transform {
    let c = scene.bounds().center();
    Transform::translation([-c[0], -c[1], -c[2]])
        .then(&t)
        .then(&Transform::translation(c))
}

/// What `mesh_info` and `mesh_transform` report about a model.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SceneReport {
    /// Each object of the build.
    pub objects: Vec<ObjectInfo>,
    /// The whole build in plate coordinates.
    pub stats: MeshStats,
    /// 3MF metadata as name and value: Title, Designer, Application, ...
    pub metadata: Vec<(String, String)>,
    /// Separate pieces of each object's printed parts, numbered as
    /// `fdm_paint` `shell` takes them: at most the 100 largest per object.
    pub shells: Vec<ShellInfo>,
    /// What needs supports, per object.
    pub overhangs: Vec<Overhangs>,
    /// Empty space each object closes in on every side, where resin is trapped; only when asked for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cavities: Vec<ObjectCavities>,
}

/// An object's cavities.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ObjectCavities {
    /// The object, as fdm_info numbers it.
    pub object: usize,
    /// What slicing it found.
    pub report: crate::resin::cavities::CavityReport,
}

/// Cavities of every object's printed parts, sliced as `how` says; those
/// under `min_volume` mm³ only counted.
pub fn cavities(scene: &Scene, how: &Sampling<'_>, min_volume: f64) -> Result<Vec<ObjectCavities>> {
    scene
        .objects
        .iter()
        .enumerate()
        .filter_map(|(i, o)| {
            let mesh = o.world_mesh();
            (!mesh.is_empty()).then(|| {
                let report = crate::resin::cavities::cavities(&[&mesh], how, min_volume)?;
                Ok(ObjectCavities { object: i, report })
            })
        })
        .collect()
}

/// What of an object needs supports.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Overhangs {
    /// The object, as fdm_info numbers it.
    pub object: usize,
    /// The threshold: downward faces flatter than this many degrees from horizontal count (OrcaSlicer's support_threshold_angle).
    pub angle: f64,
    /// Area of those faces, mm², without faces on the object's bottom.
    pub area: f64,
    /// How many triangles that is.
    pub triangles: usize,
    /// Points lower than everything around them, above the object's bottom: each starts in mid-air and needs a support.
    pub points: usize,
    /// The lowest of those points, plate mm, at most 20.
    pub lowest: Vec<Vec3>,
}

/// Overhangs of every object at `angle` degrees.
pub fn overhangs(scene: &Scene, angle: f64) -> Vec<Overhangs> {
    use slicecraft_domain::geometry::{cross, length, sub, widen};
    let min_cos = angle.clamp(0.0, 90.0).to_radians().cos();
    scene
        .objects
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let bottom = o.bounds().min[2];
            let mut out = Overhangs {
                object: i,
                angle,
                area: 0.0,
                triangles: 0,
                points: 0,
                lowest: Vec::new(),
            };
            let mut points = Vec::new();
            for part in o.parts.iter().filter(|p| p.kind.is_solid()) {
                let t = part.transform.then(&o.transform);
                let world: Vec<Vec3> = part
                    .mesh
                    .vertices
                    .iter()
                    .map(|v| t.apply(widen(*v)))
                    .collect();
                for tri in &part.mesh.triangles {
                    let p = tri.map(|v| world[v as usize]);
                    let nrm = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                    let l = length(nrm);
                    let on_bottom = p.iter().all(|q| q[2] - bottom < 0.05);
                    if l > 0.0 && nrm[2] / l < -min_cos && !on_bottom {
                        out.area += l / 2.0;
                        out.triangles += 1;
                    }
                }
                let narrow = Mesh {
                    vertices: world.iter().map(|p| p.map(|c| c as f32)).collect(),
                    triangles: part.mesh.triangles.clone(),
                };
                // A low point over solid (a dimple in a top face, a shell
                // inside another) does not start in mid-air.
                let index = slicecraft_domain::resin::supports::ModelIndex::new(&narrow);
                points.extend(
                    slicecraft_domain::mesh::topology::minima(
                        &narrow.vertices,
                        &narrow.triangles,
                        bottom,
                        0.05,
                    )
                    .into_iter()
                    .filter(|p| !index.inside([p[0], p[1], p[2] - 0.05])),
                );
            }
            out.points = points.len();
            points.sort_by(|a, b| a[2].total_cmp(&b[2]));
            points.truncate(20);
            out.lowest = points
                .into_iter()
                .map(|p| p.map(|c| (c * 100.0).round() / 100.0))
                .collect();
            out.area = (out.area * 100.0).round() / 100.0;
            out
        })
        .collect()
}

/// One shell: a piece of a part joined through shared vertices.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ShellInfo {
    /// The object, as fdm_info numbers it.
    pub object: usize,
    /// The shell's number in its object, over its printed parts in order.
    pub shell: usize,
    /// The part it is in.
    pub part: usize,
    /// Triangles.
    pub triangles: usize,
    /// Surface, mm².
    pub area: f64,
    /// Plate coordinates, mm.
    pub bounds: Bounds,
}

/// Shells listed per object at most.
const SHELLS_LISTED: usize = 100;

/// The shells of every object's printed parts.
pub fn shells(scene: &Scene) -> (Vec<ShellInfo>, Vec<usize>) {
    use slicecraft_domain::geometry::{cross, length, sub, widen};
    let mut out = Vec::new();
    let mut counts = Vec::new();
    for (i, o) in scene.objects.iter().enumerate() {
        let mut list: Vec<ShellInfo> = Vec::new();
        let mut offset = 0;
        for (k, part) in o.parts.iter().enumerate() {
            if !part.kind.is_solid() {
                continue;
            }
            let (ids, count) = slicecraft_domain::mesh::topology::shells(
                &part.mesh.triangles,
                part.mesh.vertices.len(),
            );
            let t = part.transform.then(&o.transform);
            let world: Vec<_> = part
                .mesh
                .vertices
                .iter()
                .map(|v| t.apply(widen(*v)))
                .collect();
            let start = list.len();
            for n in 0..count {
                list.push(ShellInfo {
                    object: i,
                    shell: offset + n,
                    part: k,
                    triangles: 0,
                    area: 0.0,
                    bounds: Bounds::EMPTY,
                });
            }
            for (tri, id) in part.mesh.triangles.iter().zip(&ids) {
                let s = &mut list[start + *id as usize];
                let p = tri.map(|v| world[v as usize]);
                s.triangles += 1;
                s.area += length(cross(sub(p[1], p[0]), sub(p[2], p[0]))) / 2.0;
                for q in p {
                    s.bounds.add(q);
                }
            }
            offset += count;
        }
        counts.push(list.len());
        list.sort_by(|a, b| b.triangles.cmp(&a.triangles).then(a.shell.cmp(&b.shell)));
        list.truncate(SHELLS_LISTED);
        list.sort_by_key(|s| s.shell);
        for s in &mut list {
            s.area = (s.area * 100.0).round() / 100.0;
        }
        out.extend(list);
    }
    (out, counts)
}

/// The report, with overhangs at OrcaSlicer's default 30 degrees.
pub fn report(scene: &Scene) -> SceneReport {
    report_at(scene, 30.0)
}

/// The report with overhangs at `angle` degrees.
pub fn report_at(scene: &Scene, angle: f64) -> SceneReport {
    SceneReport {
        overhangs: overhangs(scene, angle),
        cavities: Vec::new(),
        shells: shells(scene).0,
        objects: scene
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| o.info(i))
            .collect(),
        stats: scene.world_mesh().stats(),
        metadata: scene.metadata.clone(),
    }
}

/// A short text report.
pub fn report_text(r: &SceneReport) -> String {
    let s = &r.stats;
    let mut out = format!(
        "{} object(s), {} triangles, {} vertices\nsize {:.3} x {:.3} x {:.3} mm\nbounds X {:.3}..{:.3}  Y {:.3}..{:.3}  Z {:.3}..{:.3}\nvolume {:.3} cm³, area {:.2} cm²\n",
        r.objects.len(),
        s.triangles,
        s.vertices,
        s.size[0],
        s.size[1],
        s.size[2],
        s.bounds.min[0],
        s.bounds.max[0],
        s.bounds.min[1],
        s.bounds.max[1],
        s.bounds.min[2],
        s.bounds.max[2],
        s.volume / 1000.0,
        s.area / 100.0
    );
    let t = &s.topology;
    if s.triangles == 0 {
        out.push_str("empty: no triangles\n");
    } else {
        if t.is_watertight() {
            out.push_str("closed");
        } else {
            out.push_str(&format!(
                "not closed: {} open, {} non-manifold, {} flipped edges",
                t.open_edges, t.non_manifold_edges, t.flipped_edges
            ));
        }
        out.push_str(&format!(", {} shell(s)", t.shells));
        if t.degenerate_triangles > 0 {
            // They have no area: no slicer minds them.
            out.push_str(&format!(
                "; {} degenerate triangles",
                t.degenerate_triangles
            ));
        }
        out.push('\n');
    }
    if s.volume < 0.0 {
        out.push_str("the triangles face inward: the volume is negative\n");
    }
    for o in &r.objects {
        out.push_str(&format!(
            "  [{}] {}: {} part(s), {} triangles, {:.2} x {:.2} x {:.2} mm",
            o.index, o.name, o.parts, o.triangles, o.size[0], o.size[1], o.size[2]
        ));
        if let Some(f) = o.filament {
            out.push_str(&format!(", filament {f}"));
        }
        out.push('\n');
        if let Some(h) = r.overhangs.iter().find(|h| h.object == o.index) {
            if h.triangles + h.points > 0 {
                out.push_str(&format!(
                    "      overhangs flatter than {}°: {:.1} mm² ({} triangles); {} point(s) start in mid-air{}\n",
                    h.angle,
                    h.area,
                    h.triangles,
                    h.points,
                    h.lowest.first().map_or(String::new(), |p| format!(
                        ", the lowest at X {:.1} Y {:.1} Z {:.1}",
                        p[0], p[1], p[2]
                    ))
                ));
            }
        }
        if let Some(c) = r.cavities.iter().find(|c| c.object == o.index) {
            out.push_str(&format!(
                "      {}\n",
                crate::resin::cavities::summary(&c.report)
            ));
        }
        let shells: Vec<&ShellInfo> = r.shells.iter().filter(|s| s.object == o.index).collect();
        if shells.len() > 1 {
            for s in shells.iter().take(30) {
                let b = &s.bounds;
                out.push_str(&format!(
                    "      shell {}: part {}, {} triangles, {:.1} mm², X {:.1}..{:.1} Y {:.1}..{:.1} Z {:.1}..{:.1}\n",
                    s.shell, s.part, s.triangles, s.area, b.min[0], b.max[0], b.min[1], b.max[1], b.min[2], b.max[2]
                ));
            }
            if shells.len() > 30 {
                out.push_str(&format!(
                    "      and {} more shell(s) in format json\n",
                    shells.len() - 30
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::Object;

    #[test]
    fn steps_apply_in_order_about_the_centre() {
        let mut scene = Scene {
            objects: vec![Object::from_mesh(
                "c",
                Mesh::cuboid([0.0; 3], [10.0, 20.0, 5.0]),
            )],
            ..Scene::default()
        };
        transform(
            &mut scene,
            &[
                Step::Rotate([0.0, 0.0, 90.0]),
                Step::Center([0.0, 0.0]),
                Step::Drop,
            ],
        );
        let b = scene.bounds();
        assert!((b.size()[0] - 20.0).abs() < 1e-9 && (b.size()[1] - 10.0).abs() < 1e-9);
        assert!(b.center()[0].abs() < 1e-9 && b.min[2].abs() < 1e-9);
        let steps: Vec<Step> =
            serde_json::from_str(r#"[{"scale":[2,2,2]},"drop",{"mirror":[true,false,false]}]"#)
                .unwrap();
        assert_eq!(steps.len(), 3);
    }

    #[test]
    fn a_table_top_overhangs_and_its_corners_start_in_mid_air() {
        // A plate held up by nothing: its underside overhangs; a cube on
        // the bed does not.
        let mut m = Mesh::cuboid([0.0, 0.0, 0.0], [10.0, 10.0, 10.0]);
        m.append(&Mesh::cuboid([20.0, 0.0, 5.0], [40.0, 20.0, 7.0]));
        let scene = Scene {
            objects: vec![Object::from_mesh("t", m)],
            ..Scene::default()
        };
        let h = &overhangs(&scene, 30.0)[0];
        assert!((h.area - 400.0).abs() < 1e-6, "{h:?}");
        assert_eq!(h.triangles, 2);
        assert_eq!(h.lowest[0][2], 5.0);
    }
}
