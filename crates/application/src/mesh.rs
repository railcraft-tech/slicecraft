//! Mesh use cases: inspect, transform, and place models.

use serde::{Deserialize, Serialize};
use slicecraft_domain::geometry::Bounds;
use slicecraft_domain::geometry::Transform;
use slicecraft_domain::mesh::MeshStats;
use slicecraft_domain::scene::{ObjectInfo, Scene};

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
            let (ids, count) = slicecraft_domain::fdm::surface::shells(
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

pub fn report(scene: &Scene) -> SceneReport {
    SceneReport {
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
    } else if t.is_watertight() && t.degenerate_triangles == 0 {
        out.push_str(&format!("closed, {} shell(s)\n", t.shells));
    } else {
        out.push_str(&format!(
            "not closed: {} open, {} non-manifold, {} flipped edges, {} degenerate triangles, {} shell(s)\n",
            t.open_edges, t.non_manifold_edges, t.flipped_edges, t.degenerate_triangles, t.shells
        ));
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
}
