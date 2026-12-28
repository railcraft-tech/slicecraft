//! Supports added to a scene: the model lifted above a pad, support points
//! where it starts in mid-air and under its overhangs, and a tree of
//! branches down to the pad, checked by slicing for islands left over.

use std::sync::Arc;

use anyhow::{bail, Result};
use serde::Serialize;
use slicecraft_domain::geometry::{closest_on_triangle, length, sub, Transform, Vec3};
use slicecraft_domain::mesh::{topology, Mesh, MeshBuilder};
use slicecraft_domain::resin::supports::{
    build_supports, support_points, ModelIndex, PointKind, SupportPoint, SupportSettings,
    SupportStats,
};
use slicecraft_domain::scene::{Object, Part, Scene, SUPPORTS_MARK};

use super::islands::{islands, IslandReport};
use super::layers::Sampling;
use crate::task::Task;

/// The name of the object supports are put in.
pub const SUPPORTS: &str = "Supports";

/// How to add supports.
#[derive(Debug, Clone)]
pub struct SupportRequest {
    pub settings: SupportSettings,
    /// Leave the model where it is in X and Y instead of centring it on the
    /// plate first.
    pub keep_position: bool,
    /// Extra support points, in the scene's coordinates as they are given,
    /// on or near the model's surface.
    pub given: Vec<Vec3>,
    /// No automatic support point within `r` of these, `[x, y, z, r]`, in
    /// the scene's coordinates as they are given.
    pub remove: Vec<[f64; 4]>,
    /// Layer height of the island check, mm.
    pub layer_height: f64,
    /// Pixel size of the island check, mm.
    pub pixel_mm: f64,
    /// Islands whose hanging part (what grows from them until it joins held
    /// material) is smaller than this, mm³, get no support of their own.
    pub min_island: f64,
    pub threads: usize,
}

/// What adding supports did.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SupportReport {
    /// What the tree is made of.
    pub stats: SupportStats,
    /// How far the model was moved, `[x, y, z]` mm: onto the middle of the plate (unless `keep_position`) and up. A place in the output less this is that place in the input.
    pub moved_mm: Vec3,
    /// Islands the lifted model alone has, of `min_island` mm³ or more.
    pub islands_before: usize,
    /// Islands left after supports with `min_island` mm³ or more hanging on them: model regions still starting in mid-air. 0 is the goal.
    pub islands_after: usize,
    /// Smaller islands left (hair tips, fine edges that join the model within a few layers), not counted above.
    pub tiny_islands_after: usize,
    /// The smallest hanging volume that counts, mm³.
    pub min_island: f64,
    /// Where the islands left are, in the output's coordinates, mm, at most 50.
    pub unsupported: Vec<Vec3>,
    /// Height of model and supports, mm.
    pub height_mm: f64,
    /// Volume of the supports, mm³ (with the parts inside the model).
    pub support_volume_mm3: f64,
    /// Whether supports added earlier were replaced.
    pub replaced: bool,
    /// The settings used.
    pub settings: SupportSettings,
}

/// Take out supports added earlier. Returns whether there were any.
pub fn remove_supports(scene: &mut Scene) -> bool {
    let before = scene.objects.len();
    scene.objects.retain(|o| !o.is_supports());
    scene.objects.len() != before
}

/// The surface point nearest `p`, and the face's normal.
fn nearest_on(mesh: &Mesh, p: Vec3) -> Option<(Vec3, Vec3)> {
    let mut best: Option<(f64, Vec3, usize)> = None;
    for t in 0..mesh.triangles.len() {
        let q = closest_on_triangle(p, &mesh.corners(t));
        let d = length(sub(p, q));
        if best.is_none_or(|(b, _, _)| d < b) {
            best = Some((d, q, t));
        }
    }
    let (_, q, t) = best?;
    Some((q, topology::normal(&mesh.corners(t))))
}

/// `mesh` with corners at one place made one vertex, when it has many more
/// vertices than a welded mesh would (a soup of triangles).
fn welded(mesh: Mesh) -> Mesh {
    if mesh.vertices.len() * 2 <= mesh.triangles.len() * 3 {
        return mesh;
    }
    let mut b = MeshBuilder::with_capacity(mesh.triangles.len());
    for t in &mesh.triangles {
        b.triangle(t.map(|i| mesh.vertices[i as usize]));
    }
    b.finish()
}

/// Move the scene so its printed parts are centred on the plate in X and Y
/// and stand on Z = 0. Returns how far it moved.
pub fn center_on_plate(scene: &mut Scene) -> Vec3 {
    let b = scene.bounds();
    if b.is_empty() {
        return [0.0; 3];
    }
    let c = b.center();
    let d = [-c[0], -c[1], -b.min[2]];
    move_all(scene, d);
    d
}

fn move_all(scene: &mut Scene, d: Vec3) {
    let t = Transform::translation(d);
    for o in &mut scene.objects {
        o.transform = o.transform.then(&t);
    }
}

/// Add supports to `scene`: printed objects are centred on the plate (unless
/// `keep_position`) and move up so their lowest point is `lift` above the
/// pad, and an object named [`SUPPORTS`] holds the supports. Supports added
/// earlier are replaced; they come off first, so the model centres where it
/// did then.
pub fn add_supports(scene: &mut Scene, req: &SupportRequest, task: &Task) -> Result<SupportReport> {
    let s = &req.settings;
    s.check().map_err(anyhow::Error::msg)?;
    let replaced = remove_supports(scene);
    let bounds = scene.bounds();
    if bounds.is_empty() {
        bail!("nothing printed to support");
    }
    let moved = if req.keep_position {
        [0.0; 3]
    } else {
        center_on_plate(scene)
    };
    let dz = s.pad_thickness + s.lift - (bounds.min[2] + moved[2]);
    move_all(scene, [0.0, 0.0, dz]);
    // From the caller's coordinates to the scene's now.
    let placed = |x: f64, y: f64, z: f64| [x + moved[0], y + moved[1], z + moved[2] + dz];
    task.stage("supports: reading the model");
    let model = welded(scene.world_mesh());
    if model.signed_volume() < 0.0 {
        bail!("the model's faces point inward (its volume is negative): flip it before adding supports");
    }
    let index = ModelIndex::new(&model);
    // Points that must be held: minima (everything lifted starts in
    // mid-air, the bottom too), islands, and the caller's.
    let mut must: Vec<SupportPoint> =
        topology::minima(&model.vertices, &model.triangles, f64::NEG_INFINITY, 0.0)
            .into_iter()
            .map(|at| SupportPoint {
                at,
                normal: [0.0, 0.0, -1.0],
                kind: PointKind::Minimum,
            })
            .collect();
    let lh = req.layer_height;
    let island_point = |at: Vec3| -> SupportPoint {
        match index.up([at[0], at[1], at[2] - lh * 1.5]) {
            Some((p, n)) if p[2] - at[2] < lh * 3.0 => SupportPoint {
                at: p,
                normal: n,
                kind: PointKind::Island,
            },
            _ => SupportPoint {
                at,
                normal: [0.0, 0.0, -1.0],
                kind: PointKind::Island,
            },
        }
    };
    // Islands that count: enough hangs on them. Every point spread along
    // each.
    let counted = |r: &IslandReport| -> Vec<Vec3> {
        r.islands
            .iter()
            .filter(|i| i.volume >= req.min_island)
            .flat_map(|i| i.points.iter().copied())
            .collect()
    };
    let how = Sampling {
        layer_height: lh,
        pixel_mm: req.pixel_mm,
        base: Some(0.0),
        threads: req.threads,
        task,
    };
    let found = islands(&[&model], &how)?;
    let before = found
        .islands
        .iter()
        .filter(|i| i.volume >= req.min_island)
        .count();
    must.extend(counted(&found).into_iter().map(island_point));
    for g in &req.given {
        let g = placed(g[0], g[1], g[2]);
        let (at, normal) = nearest_on(&model, g).unwrap_or((g, [0.0, 0.0, -1.0]));
        must.push(SupportPoint {
            at,
            normal,
            kind: PointKind::Given,
        });
    }
    let removed = |p: &SupportPoint| {
        p.kind != PointKind::Given
            && req
                .remove
                .iter()
                .any(|r| length(sub(p.at, placed(r[0], r[1], r[2]))) <= r[3])
    };
    task.check()?;
    task.stage("supports: placing points and branches");
    // Told to stop, both return what they have so far; `check` drops it.
    let stop = || task.stopped().is_some();
    let mut points = support_points(&index, &must, s.spacing, s.overhang_angle, &stop);
    points.retain(|p| !removed(p));
    let (mut supports, mut stats) = build_supports(&index, &points, s, &stop);
    task.check()?;
    // Slice model and supports together: whatever still starts in mid-air
    // gets a point, while that places more heads, twice at most.
    let check = |supports: &Mesh| islands(&[&model, supports], &how);
    let mut after = check(&supports)?;
    for _ in 0..2 {
        let left: Vec<SupportPoint> = counted(&after)
            .into_iter()
            .map(island_point)
            .filter(|p| !removed(p))
            .collect();
        if left.is_empty() {
            break;
        }
        let mut more = points.clone();
        more.extend(left);
        task.check()?;
        task.stage("supports: holding what is left");
        let (next, next_stats) = build_supports(&index, &more, s, &stop);
        task.check()?;
        if next_stats.points <= stats.points {
            // No new head fits: what is left stays as it is.
            break;
        }
        (points, supports, stats) = (more, next, next_stats);
        after = check(&supports)?;
    }
    let left = counted(&after);
    let tiny = after
        .islands
        .iter()
        .filter(|i| i.volume < req.min_island)
        .count();
    let height = (model.bounds().union(&supports.bounds()).max[2] * 100.0).round() / 100.0;
    let volume = supports.signed_volume().abs();
    if !supports.is_empty() {
        let mut o = Object::from_mesh(SUPPORTS, Mesh::default());
        o.parts[0] = Part {
            name: "supports".into(),
            mesh: Arc::new(supports),
            ..Part::default()
        };
        o.settings
            .push((SUPPORTS_MARK.0.into(), SUPPORTS_MARK.1.into()));
        scene.objects.push(o);
    }
    Ok(SupportReport {
        stats,
        moved_mm: placed(0.0, 0.0, 0.0).map(|c| (c * 1000.0).round() / 1000.0 + 0.0),
        islands_before: before,
        islands_after: left.len(),
        tiny_islands_after: tiny,
        min_island: req.min_island,
        unsupported: left
            .iter()
            .take(50)
            .map(|p| p.map(|c| (c * 100.0).round() / 100.0))
            .collect(),
        height_mm: height,
        support_volume_mm3: (volume * 10.0).round() / 10.0,
        replaced,
        settings: s.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resin::islands::MIN_VOLUME;
    use crate::task::Progress;

    fn request() -> SupportRequest {
        SupportRequest {
            settings: SupportSettings::default(),
            keep_position: true,
            given: Vec::new(),
            remove: Vec::new(),
            layer_height: 0.1,
            pixel_mm: 0.1,
            min_island: MIN_VOLUME,
            threads: 4,
        }
    }

    #[test]
    fn a_t_shape_is_lifted_held_and_left_with_no_islands() {
        // A T: a post with a wide bar on top, and a floating box.
        let mut m = Mesh::cuboid([8.0, 8.0, 0.0], [12.0, 12.0, 15.0]);
        m.append(&Mesh::cuboid([0.0, 0.0, 15.0], [20.0, 20.0, 18.0]));
        m.append(&Mesh::cuboid([30.0, 0.0, 6.0], [34.0, 4.0, 9.0]));
        let mut scene = Scene {
            objects: vec![Object::from_mesh("t", m)],
            ..Scene::default()
        };
        let req = request();
        let r = add_supports(&mut scene, &req, &Task::FREE).unwrap();
        assert_eq!(r.islands_after, 0, "{r:?}");
        assert!(r.islands_before >= 1, "{r:?}");
        assert!(r.stats.trunks > 0 && r.stats.points > 10, "{r:?}");
        assert!(r.moved_mm == [0.0, 0.0, 6.2], "{r:?}");
        assert_eq!(scene.objects.len(), 2);
        assert!(scene.objects[1].is_supports());
        assert!((scene.objects[0].bounds().min[2] - 6.2).abs() < 1e-6);
        // Again: the old supports are replaced, the model is not lifted twice.
        let r2 = add_supports(&mut scene, &req, &Task::FREE).unwrap();
        assert!(r2.replaced);
        assert_eq!(scene.objects.len(), 2);
        assert!((scene.objects[0].bounds().min[2] - 6.2).abs() < 1e-6);
        // A user's own object named Supports is not taken for them.
        scene.objects[1].settings.clear();
        let r3 = add_supports(&mut scene, &req, &Task::FREE).unwrap();
        assert!(!r3.replaced);
    }

    #[test]
    fn a_hanging_part_with_its_point_removed_is_reported() {
        // An upside-down pyramid; its tip's point removed: it must not pass.
        let mut m = Mesh::default();
        let v = [
            [0.0, 0.0, 0.0],
            [-10.0, -10.0, 12.0],
            [10.0, -10.0, 12.0],
            [10.0, 10.0, 12.0],
            [-10.0, 10.0, 12.0],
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
        let mut scene = Scene {
            objects: vec![Object::from_mesh("p", m.clone())],
            ..Scene::default()
        };
        let mut req = request();
        // In the input's coordinates: the tip at the origin, and the faces near it.
        req.remove = vec![[0.0, 0.0, 0.0, 6.0]];
        let r = add_supports(&mut scene, &req, &Task::FREE).unwrap();
        assert!(r.stats.overhangs > 0, "the faces still get points: {r:?}");
        // Without the removal, the faces and the tip are held.
        let mut scene = Scene {
            objects: vec![Object::from_mesh("p", m)],
            ..Scene::default()
        };
        let r = add_supports(&mut scene, &request(), &Task::FREE).unwrap();
        assert_eq!(r.islands_after, 0, "{r:?}");
        assert!(r.stats.points > 5, "{r:?}");
    }

    #[test]
    fn the_same_model_gets_the_same_supports_every_time() {
        // Slanted faces with many triangles: their order decides where the
        // points go, so nothing may depend on a hash map's.
        let mut m = Mesh::default();
        for k in 0..12 {
            let x = f64::from(k) * 6.0;
            let mut wedge = Mesh::cuboid([x, 0.0, 8.0], [x + 5.0, 30.0, 12.0]);
            wedge.transform(&Transform::rotation_deg([20.0, 0.0, 0.0]));
            m.append(&wedge);
        }
        let build = || {
            let mut scene = Scene {
                objects: vec![Object::from_mesh("wedges", m.clone())],
                ..Scene::default()
            };
            let r = add_supports(&mut scene, &request(), &Task::FREE).unwrap();
            assert!(r.stats.overhangs > 20, "{r:?}");
            scene.objects.pop().unwrap().parts.remove(0).mesh
        };
        let first = build();
        for _ in 0..3 {
            assert!(*build() == *first, "supports differ between runs");
        }
    }

    #[test]
    fn a_model_is_centred_first_and_the_callers_points_follow_it() {
        let cube = |at: f64| Mesh::cuboid([at, at, 1.0], [at + 10.0, at + 10.0, 5.0]);
        let run = |at: f64, keep: bool, given: Vec<Vec3>| {
            let mut scene = Scene {
                objects: vec![Object::from_mesh("c", cube(at))],
                ..Scene::default()
            };
            let req = SupportRequest {
                keep_position: keep,
                given,
                ..request()
            };
            let r = add_supports(&mut scene, &req, &Task::FREE).unwrap();
            (scene.objects[0].bounds(), r)
        };
        let (b, r) = run(50.0, false, vec![[57.5, 53.0, 1.0]]);
        assert!((b.min[0] + 5.0).abs() < 1e-6 && (b.max[1] - 5.0).abs() < 1e-6);
        assert!((b.min[2] - 6.2).abs() < 1e-6, "{b:?}");
        assert_eq!(r.stats.given, 1, "{r:?}");
        assert_eq!(r.moved_mm, [-55.0, -55.0, 5.2]);
        let (b, _) = run(50.0, true, Vec::new());
        assert!((b.min[0] - 50.0).abs() < 1e-6, "{b:?}");
    }

    #[test]
    fn placing_points_and_branches_stops_when_told_to() {
        let mesh = Mesh::cuboid([0.0, 0.0, 15.0], [20.0, 20.0, 17.0]);
        let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let placing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let task = Task::FREE
            .heard_by({
                let placing = placing.clone();
                std::sync::Arc::new(move |p| {
                    if matches!(p, Progress::Stage(s) if s.contains("placing points")) {
                        placing.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                })
            })
            .cancelled_by({
                let polls = polls.clone();
                std::sync::Arc::new(move || {
                    // Not until some points are placed.
                    placing.load(std::sync::atomic::Ordering::Relaxed)
                        && polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 10
                })
            });
        let mut scene = Scene {
            objects: vec![Object::from_mesh("plate", mesh)],
            ..Scene::default()
        };
        let e = add_supports(&mut scene, &request(), &task).unwrap_err();
        assert!(e.to_string().contains("cancelled"), "{e}");
        // A plate this size asks for hundreds: it did not go on through them.
        let polls = polls.load(std::sync::atomic::Ordering::Relaxed);
        assert!(polls < 20, "{polls}");
        assert_eq!(scene.objects.len(), 1);
    }
}
