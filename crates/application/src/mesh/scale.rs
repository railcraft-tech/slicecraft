//! Sizes and scaling: `mesh_size` and `mesh_scale`.
//!
//! Both work on an [`Outline`], so they cost nothing per triangle: the
//! adapters measure bounds once, and scaling changes transforms only.

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use slicecraft_domain::geometry::{Bounds, Transform, Vec3};
use slicecraft_domain::printer::Printer;
use slicecraft_domain::resize::{axis_name, max_scale, Pivot, Resize};
use slicecraft_domain::scene::{Change, Outline, PartKind};

use crate::fdm::edit::Target;
use crate::fdm::{placements, Keepout};

/// What `mesh_size` reports.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SizeReport {
    /// Width (X), depth (Y), height (Z) of the printed parts, mm; of every
    /// part when nothing is printed.
    pub size: [f64; 3],
    /// Plate coordinates of what `size` measures, mm.
    pub bounds: Bounds,
    /// Each object.
    pub objects: Vec<ObjectSize>,
    /// How the model fits a printer, when one was checked.
    pub fit: Option<FitReport>,
}

/// One object's size.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ObjectSize {
    /// Position in the build, from 0; tools take it in place of the name.
    pub index: usize,
    /// Object name, as the slicer shows it.
    pub name: String,
    /// Width, depth, height of the printed parts (every part when none
    /// prints), mm.
    pub size: [f64; 3],
    /// Plate coordinates of what `size` measures, mm.
    pub bounds: Bounds,
    /// The scale the object's transform holds along X, Y, Z: what the
    /// slicer shows as its scale (1 is 100 %).
    pub scale: [f64; 3],
    /// Each part.
    pub parts: Vec<PartSize>,
}

/// One part's size.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct PartSize {
    /// Position in its object, from 0, as OBJECT/PART takes it.
    pub index: usize,
    /// Part name.
    pub name: String,
    /// What the part is for.
    pub kind: PartKind,
    /// Width, depth, height, mm.
    pub size: [f64; 3],
    /// Plate coordinates, mm.
    pub bounds: Bounds,
    /// Triangles of its mesh.
    pub triangles: usize,
}

/// Whether the model fits a printer, and how far it could grow.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FitReport {
    /// Printer id, as printers_list gives it.
    pub printer: String,
    /// Maker and model.
    pub name: String,
    /// What the printer builds: X, Y, Z, mm.
    pub volume: [f64; 3],
    /// Whether the model's size fits within the volume (position aside).
    pub fits: bool,
    /// The largest uniform scale that fits, 1 being the size now.
    pub max_scale: f64,
    /// The axis that limits it: X, Y, or Z.
    pub limit: String,
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn rounded(b: &Bounds) -> Bounds {
    if b.is_empty() {
        return *b;
    }
    Bounds {
        min: b.min.map(round),
        max: b.max.map(round),
    }
}

fn whole(outline: &Outline) -> Bounds {
    let printed = outline.bounds();
    if !printed.is_empty() {
        return printed;
    }
    outline
        .objects
        .iter()
        .fold(Bounds::EMPTY, |b, o| b.union(&o.measured()))
}

/// Sizes of the model, its objects, and their parts; with `printer`,
/// whether it fits.
pub fn size(outline: &Outline, printer: Option<&Printer>) -> SizeReport {
    let bounds = whole(outline);
    let size = bounds.size();
    SizeReport {
        size: size.map(round),
        bounds: rounded(&bounds),
        objects: outline
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let b = o.measured();
                ObjectSize {
                    index: i,
                    name: o.name.clone(),
                    size: b.size().map(round),
                    bounds: rounded(&b),
                    scale: o.transform.axis_scales().map(|v| (v * 1e6).round() / 1e6),
                    parts: o
                        .parts
                        .iter()
                        .enumerate()
                        .map(|(k, p)| PartSize {
                            index: k,
                            name: p.name.clone(),
                            kind: p.kind,
                            size: p.bounds.size().map(round),
                            bounds: rounded(&p.bounds),
                            triangles: p.triangles,
                        })
                        .collect(),
                }
            })
            .collect(),
        fit: printer.and_then(|p| {
            let volume = p.volume();
            let (max, axis) = max_scale(size, volume)?;
            Some(FitReport {
                printer: p.id.to_string(),
                name: p.title(),
                volume,
                fits: (0..3).all(|a| size[a] <= volume[a] + 1e-6),
                max_scale: (max * 1e4).floor() / 1e4,
                limit: axis_name(axis).to_string(),
            })
        }),
    }
}

fn mm(v: Vec3) -> String {
    format!("{:.2} x {:.2} x {:.2}", v[0], v[1], v[2])
}

fn span(b: &Bounds) -> String {
    format!(
        "X {:.2}..{:.2}  Y {:.2}..{:.2}  Z {:.2}..{:.2}",
        b.min[0], b.max[0], b.min[1], b.max[1], b.min[2], b.max[2]
    )
}

fn percent(f: Vec3) -> String {
    let p = |v: f64| format!("{} %", (v * 1e4).round() / 1e2);
    if f[0] == f[1] && f[1] == f[2] {
        p(f[0])
    } else {
        format!("{}, {}, {}", p(f[0]), p(f[1]), p(f[2]))
    }
}

/// The report as text; `name` heads the first line.
pub fn size_text(r: &SizeReport, name: &str) -> String {
    let mut out = format!("{name}: {} mm (W x D x H)\n", mm(r.size));
    if !r.bounds.is_empty() {
        out.push_str(&format!("  {}\n", span(&r.bounds)));
    }
    if let Some(f) = &r.fit {
        out.push_str(&format!(
            "  {} ({} mm): {}; at most {:.0} % ({} is the limit)\n",
            f.name,
            mm(f.volume),
            if f.fits { "fits" } else { "does not fit" },
            (f.max_scale * 100.0).floor(),
            f.limit
        ));
    }
    let single = r.objects.len() == 1
        && r.objects[0].parts.len() == 1
        && r.objects[0].parts[0].kind.is_solid()
        && r.objects[0].scale == [1.0; 3];
    if single {
        return out;
    }
    for o in &r.objects {
        out.push_str(&format!("  [{}] {}: {} mm", o.index, o.name, mm(o.size)));
        if o.scale != [1.0; 3] {
            out.push_str(&format!(", scale {}", percent(o.scale)));
        }
        out.push_str(&format!(", {}\n", span(&o.bounds)));
        let parts_shown = o.parts.len() > 1 || o.parts.iter().any(|p| !p.kind.is_solid());
        if parts_shown {
            for p in &o.parts {
                out.push_str(&format!(
                    "      [{}/{}] {} ({}): {} mm\n",
                    o.index,
                    p.index,
                    p.name,
                    p.kind.orca_name(),
                    mm(p.size)
                ));
            }
        }
    }
    out
}

/// What to scale and how.
#[derive(Debug, Clone, PartialEq)]
pub struct ScaleRequest {
    pub resize: Resize,
    /// Objects or parts. None: the whole model, as one group.
    pub targets: Vec<Target>,
    /// Scale the targets as one group instead of each alone.
    pub together: bool,
    /// The point that stays; by default the bottom for objects and the
    /// whole model, the centre for parts.
    pub pivot: Option<Pivot>,
}

/// One scaled target.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Scaled {
    /// What was scaled: the model, [OBJECT] NAME, or [OBJECT/PART] NAME/PART; a group lists them.
    pub target: String,
    /// Factors along X, Y, Z.
    pub factors: [f64; 3],
    /// Width, depth, height before, mm.
    pub before: [f64; 3],
    /// Width, depth, height after, mm.
    pub after: [f64; 3],
}

/// The changes a scale makes, and the outline after them.
#[derive(Debug, Clone)]
pub struct ScalePlan {
    /// Plate transforms, in order.
    pub changes: Vec<Change>,
    pub scaled: Vec<Scaled>,
    /// What else happened: objects put back on the bed.
    pub notes: Vec<String>,
    /// What the scale needs said: supports that no longer fit.
    pub warnings: Vec<String>,
    /// The outline with every change applied.
    pub after: Outline,
}

fn label(outline: &Outline, t: &Target) -> String {
    let o = &outline.objects[t.object];
    match t.part {
        None => format!("[{}] {}", t.object, o.name),
        Some(k) => format!("[{}/{k}] {}/{}", t.object, o.name, o.parts[k].name),
    }
}

fn measured(outline: &Outline, t: &Target) -> Bounds {
    let o = &outline.objects[t.object];
    match t.part {
        None => o.measured(),
        Some(k) => o.parts[k].bounds,
    }
}

/// Work out the changes `request` makes to `outline`.
pub fn plan_scale(outline: &Outline, request: &ScaleRequest) -> Result<ScalePlan> {
    let supports = outline.objects.iter().position(|o| o.supports);
    let mut warnings = Vec::new();
    if let Some(s) = supports {
        if request.targets.is_empty() || request.targets.iter().any(|t| t.object == s) {
            bail!(
                "the model has supports from resin_supports ([{s}] {}); they would scale too, tips, branches, and pad. Scale the model's objects (target) and run resin_supports again",
                outline.objects[s].name
            );
        }
        warnings.push(format!(
            "the supports ([{s}] {}) were not scaled and no longer fit: run resin_supports again",
            outline.objects[s].name
        ));
    }
    for t in &request.targets {
        let whole_too = request
            .targets
            .iter()
            .any(|u| u.object == t.object && u.part.is_none());
        if t.part.is_some() && whole_too {
            bail!(
                "{} is given with its object; give the object or the part, not both",
                label(outline, t)
            );
        }
    }
    let mut targets = request.targets.clone();
    targets.sort_by_key(|t| (t.object, t.part));
    targets.dedup();
    let groups: Vec<Vec<Target>> = if targets.is_empty() {
        vec![(0..outline.objects.len())
            .map(|object| Target { object, part: None })
            .collect()]
    } else if request.together {
        vec![targets]
    } else {
        targets.into_iter().map(|t| vec![t]).collect()
    };
    let mut after = outline.clone();
    let mut changes = Vec::new();
    let mut scaled = Vec::new();
    for group in &groups {
        // The printed parts of the group, as the report measures them; all
        // of it only when nothing in it prints.
        let printed = group.iter().fold(Bounds::EMPTY, |b, t| {
            b.union(&match t.part {
                None => outline.objects[t.object].bounds(),
                Some(k) => outline.objects[t.object].parts[k].bounds,
            })
        });
        let bounds = if printed.is_empty() {
            group
                .iter()
                .fold(Bounds::EMPTY, |b, t| b.union(&measured(outline, t)))
        } else {
            printed
        };
        let name = if request.targets.is_empty() {
            "the model".to_string()
        } else {
            group
                .iter()
                .map(|t| label(outline, t))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if bounds.is_empty() {
            bail!("{name} has nothing to measure");
        }
        let factors = request
            .resize
            .factors(bounds.size())
            .map_err(|e| anyhow!("{name}: {e}"))?;
        let only_parts = group.iter().all(|t| t.part.is_some());
        let pivot = request.pivot.unwrap_or(if only_parts {
            Pivot::Center
        } else {
            Pivot::Bottom
        });
        let plate = pivot.scale(&bounds, factors);
        for t in group {
            let change = Change {
                object: t.object,
                part: t.part,
                plate,
            };
            after.apply(&change).map_err(|e| anyhow!("{name}: {e}"))?;
            changes.push(change);
        }
        let now = if printed.is_empty() {
            group
                .iter()
                .fold(Bounds::EMPTY, |b, t| b.union(&measured(&after, t)))
        } else {
            group.iter().fold(Bounds::EMPTY, |b, t| {
                b.union(&match t.part {
                    None => after.objects[t.object].bounds(),
                    Some(k) => after.objects[t.object].parts[k].bounds,
                })
            })
        };
        scaled.push(Scaled {
            target: name,
            factors: factors.map(|v| (v * 1e9).round() / 1e9),
            before: bounds.size().map(round),
            after: now.size().map(round),
        });
    }
    // An object on the bed whose part moved its lowest point goes back on
    // the bed, as the slicers do.
    let mut notes = Vec::new();
    let mut moved: Vec<usize> = changes
        .iter()
        .filter(|c| c.part.is_some())
        .map(|c| c.object)
        .collect();
    moved.dedup();
    for object in moved {
        let was = outline.objects[object].bounds();
        let now = after.objects[object].bounds();
        if was.is_empty() || now.is_empty() || was.min[2].abs() > 0.01 {
            continue;
        }
        let dz = was.min[2] - now.min[2];
        if dz.abs() > 1e-6 {
            let change = Change {
                object,
                part: None,
                plate: Transform::translation([0.0, 0.0, dz]),
            };
            after.apply(&change).map_err(anyhow::Error::msg)?;
            changes.push(change);
            notes.push(format!(
                "[{object}] {}: moved {dz:+.2} mm in Z to stay on the bed",
                outline.objects[object].name
            ));
        }
    }
    Ok(ScalePlan {
        changes,
        scaled,
        notes,
        warnings,
        after,
    })
}

impl ScalePlan {
    /// Arrange the objects on a bed of `bed` mm after scaling, as
    /// `fdm_project` arranges them. Returns the objects that did not fit.
    ///
    /// `origin` is the bed's front-left corner: 0, 0 on an FDM bed; minus
    /// half the plate on a resin printer, whose plate centre is 0, 0.
    /// `keepouts` are in the bed's own coordinates, from that corner.
    pub fn arrange(
        &mut self,
        bed: [f64; 2],
        origin: [f64; 2],
        spacing: f64,
        keepouts: &[Keepout],
    ) -> Vec<String> {
        let from_corner = Transform::translation([-origin[0], -origin[1], 0.0]);
        let boxes: Vec<Bounds> = self
            .after
            .objects
            .iter()
            .map(|o| o.bounds().transformed(&from_corner))
            .collect();
        let (moves, missing) = placements(&boxes, bed, spacing, keepouts);
        for (object, d) in moves.into_iter().enumerate() {
            if d == [0.0; 3] {
                continue;
            }
            let change = Change {
                object,
                part: None,
                plate: Transform::translation(d),
            };
            self.after
                .apply(&change)
                .expect("a move applies to any object");
            self.changes.push(change);
        }
        missing
            .into_iter()
            .map(|i| self.after.objects[i].name.clone())
            .collect()
    }
}

/// What `mesh_scale` reports.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ScaleReport {
    /// Each target, with its size before and after.
    pub scaled: Vec<Scaled>,
    /// Sizes after scaling.
    pub size: SizeReport,
    /// What else happened, such as objects put back on the bed.
    pub notes: Vec<String>,
    /// Problems: off the bed, too tall, overlapping, supports that no longer fit.
    pub warnings: Vec<String>,
}

/// The report as text.
pub fn scale_text(r: &ScaleReport, name: &str) -> String {
    let mut out = String::new();
    for s in &r.scaled {
        out.push_str(&format!(
            "{}: {} -> {} mm ({})\n",
            s.target,
            mm(s.before),
            mm(s.after),
            percent(s.factors)
        ));
    }
    for n in &r.notes {
        out.push_str(&format!("{n}\n"));
    }
    out.push_str(&size_text(&r.size, name));
    for w in &r.warnings {
        out.push_str(&format!("warning: {w}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::{Object, Part, Scene};

    fn scene() -> Scene {
        let mut base = Object::from_mesh("base", Mesh::cuboid([0.0; 3], [40.0, 20.0, 10.0]));
        base.parts.push(Part {
            name: "logo".into(),
            mesh: Mesh::cuboid([10.0, 5.0, 10.0], [20.0, 15.0, 11.0]).into(),
            ..Part::default()
        });
        base.transform = Transform::translation([50.0, 50.0, 0.0]);
        let tall = Object::from_mesh("tall", Mesh::cuboid([0.0; 3], [10.0, 10.0, 60.0]));
        Scene {
            objects: vec![base, tall],
            ..Scene::default()
        }
    }

    fn request(resize: Resize, targets: Vec<Target>) -> ScaleRequest {
        ScaleRequest {
            resize,
            targets,
            together: false,
            pivot: None,
        }
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6)
    }

    #[test]
    fn an_object_reaches_its_height_in_place_and_on_the_bed() {
        let mut scene = scene();
        let outline = scene.outline();
        let target = Target {
            object: 0,
            part: None,
        };
        let plan = plan_scale(
            &outline,
            &request(Resize::Axis { axis: 2, mm: 22.0 }, vec![target]),
        )
        .unwrap();
        for c in &plan.changes {
            scene.apply(c).unwrap();
        }
        let b = scene.objects[0].bounds();
        assert!(close(b.size(), [80.0, 40.0, 22.0]), "{:?}", b.size());
        assert!(b.min[2].abs() < 1e-9);
        assert!(close(
            [b.center()[0], b.center()[1], 0.0],
            [70.0, 60.0, 0.0]
        ));
        assert_eq!(scene.outline(), plan.after);
        // The other object stays.
        assert_eq!(scene.objects[1].transform, Transform::IDENTITY);
        assert_eq!(plan.scaled[0].target, "[0] base");
        assert!(close(plan.scaled[0].after, [80.0, 40.0, 22.0]));
    }

    #[test]
    fn the_whole_model_scales_as_a_group() {
        let outline = scene().outline();
        let plan = plan_scale(&outline, &request(Resize::Longest(30.0), vec![])).unwrap();
        assert_eq!(plan.changes.len(), 2);
        assert_eq!(plan.scaled.len(), 1);
        assert_eq!(plan.scaled[0].target, "the model");
        assert!(
            (plan.scaled[0].after[0] - 30.0).abs() < 1e-6,
            "{:?}",
            plan.scaled
        );
    }

    #[test]
    fn a_part_grows_about_its_centre_and_the_object_stays_on_the_bed() {
        let mut scene = scene();
        // The logo hangs below the base, so growing it moves the bottom.
        Arc::make_mut(&mut scene.objects[0].parts[1].mesh).translate([0.0, 0.0, -10.0]);
        let outline = scene.outline();
        assert!(outline.objects[0].bounds().min[2].abs() < 1e-9);
        let t = Target {
            object: 0,
            part: Some(1),
        };
        let plan = plan_scale(&outline, &request(Resize::Factors([3.0; 3]), vec![t])).unwrap();
        assert_eq!(plan.notes.len(), 1, "{:?}", plan.notes);
        for c in &plan.changes {
            scene.apply(c).unwrap();
        }
        assert!(scene.objects[0].bounds().min[2].abs() < 1e-6);
        let logo = scene.outline().objects[0].parts[1].bounds;
        assert!(close(logo.size(), [30.0, 30.0, 3.0]));
    }

    #[test]
    fn refusals_name_what_is_wrong() {
        let mut scene = scene();
        scene.objects.push(Object::from_mesh(
            "Supports",
            Mesh::cuboid([0.0; 3], [1.0; 3]),
        ));
        // An object the user called Supports is one like any other.
        let whole = request(Resize::Factors([2.0; 3]), vec![]);
        assert!(plan_scale(&scene.outline(), &whole).is_ok());
        let (key, value) = slicecraft_domain::scene::SUPPORTS_MARK;
        let made = scene.objects.last_mut().unwrap();
        made.settings.push((key.into(), value.into()));
        let outline = scene.outline();
        let err = plan_scale(&outline, &request(Resize::Factors([2.0; 3]), vec![]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("resin_supports"), "{err}");
        let ok = plan_scale(
            &outline,
            &request(
                Resize::Factors([2.0; 3]),
                vec![Target {
                    object: 1,
                    part: None,
                }],
            ),
        )
        .unwrap();
        assert_eq!(ok.warnings.len(), 1);
        let both = plan_scale(
            &outline,
            &request(
                Resize::Factors([2.0; 3]),
                vec![
                    Target {
                        object: 0,
                        part: None,
                    },
                    Target {
                        object: 0,
                        part: Some(1),
                    },
                ],
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(both.contains("not both"), "{both}");
    }

    #[test]
    fn the_size_report_says_how_far_it_fits() {
        let outline = scene().outline();
        let catalog = slicecraft_domain::printer::Catalog::built_in();
        let printer = catalog.find("saturn4-ultra-16k").unwrap().clone();
        let r = size(&outline, Some(&printer));
        let fit = r.fit.as_ref().unwrap();
        assert!(fit.fits);
        assert_eq!(fit.limit, "Y");
        let text = size_text(&r, "plate");
        assert!(text.contains("[0/1] logo (normal_part)"), "{text}");
        assert!(text.contains("fits; at most"), "{text}");
    }

    #[test]
    fn a_whole_model_is_measured_by_what_prints() {
        let mut scene = scene();
        let mut modifier = Object::from_mesh("m", Mesh::cuboid([0.0; 3], [5.0, 5.0, 300.0]));
        modifier.parts[0].kind = PartKind::Modifier;
        scene.objects.push(modifier);
        let plan = plan_scale(
            &scene.outline(),
            &request(Resize::Axis { axis: 2, mm: 120.0 }, vec![]),
        )
        .unwrap();
        assert!(
            (plan.scaled[0].after[2] - 120.0).abs() < 1e-6,
            "{:?}",
            plan.scaled
        );
        assert!((plan.after.bounds().size()[2] - 120.0).abs() < 1e-6);
    }

    #[test]
    fn arranging_on_a_resin_plate_stays_around_its_centre() {
        let outline = scene().outline();
        let mut plan = plan_scale(&outline, &request(Resize::Factors([1.0; 3]), vec![])).unwrap();
        let missing = plan.arrange([211.68, 118.37], [-105.84, -59.185], 5.0, &[]);
        assert!(missing.is_empty());
        let b = plan.after.bounds();
        assert!(b.min[0] >= -105.84 && b.max[0] <= 105.84, "{b:?}");
        assert!(b.min[1] >= -59.185 && b.max[1] <= 59.185, "{b:?}");
    }

    use std::sync::Arc;
}
