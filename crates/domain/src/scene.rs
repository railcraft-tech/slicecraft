//! A build plate of objects, as a 3MF holds them.
//!
//! An object is one or more parts. A part is a mesh with its own transform
//! inside the object, and the object has a transform on the plate. For
//! multi-material printing a part (or a whole object) names a filament
//! slot, and single triangles can be painted with another one.

use std::sync::Arc;

use serde::Serialize;

use crate::geometry::{Bounds, Transform};
use crate::mesh::Mesh;

#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub objects: Vec<Object>,
    /// 3MF `<metadata>` of the model: Title, Designer, Application, ...
    pub metadata: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct Object {
    pub name: String,
    pub parts: Vec<Part>,
    /// Object to plate.
    pub transform: Transform,
    /// Filament slot of parts that do not name their own, 1-based.
    pub filament: Option<u32>,
    /// Plate the object is on, 1-based. Slicers with several plates use it.
    pub plate: Option<u32>,
    /// The slicer leaves the object out of the print (3MF `printable="0"`).
    pub unprintable: bool,
    /// What the slicer keeps per object besides name and slot: setting
    /// overrides such as `enable_support`, and its own records. Key, value.
    pub settings: Vec<(String, String)>,
}

/// Painted triangles: triangle index and the slicer's code, in triangle order.
pub type Painted = Vec<(u32, Box<str>)>;

/// A part. The mesh and the colour paint are shared between copies, so a
/// scene copies in time proportional to its parts, not its triangles; a
/// change goes through `Arc::make_mut` or replaces them.
#[derive(Debug, Clone, Default)]
pub struct Part {
    pub name: String,
    pub mesh: Arc<Mesh>,
    /// Part to object.
    pub transform: Transform,
    pub filament: Option<u32>,
    /// What the part is for, OrcaSlicer's `subtype`: normal_part,
    /// modifier_part, support_blocker, support_enforcer, negative_part.
    pub kind: PartKind,
    /// Painted triangles: index and the slicer's hex encoding of the
    /// triangle's colour split (`paint_color` / `slic3rpe:mmu_segmentation`).
    pub paint: Arc<Painted>,
    /// The slicer's other per-triangle painting, kept as it is: support
    /// (`paint_supports`), seam (`paint_seam`), fuzzy skin
    /// (`paint_fuzzy_skin`), and `face_property`. Name, then triangle and
    /// code in triangle order.
    pub other_paint: Vec<(String, Painted)>,
    /// What the slicer keeps per part besides name, slot, type, and matrix:
    /// setting overrides (for a modifier, the settings it applies) and its
    /// own records such as `source_file`. Key, value.
    pub settings: Vec<(String, String)>,
}

/// What a part is for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PartKind {
    /// Printed material.
    #[default]
    Normal,
    /// Changes settings (or the slot) of the volume it overlaps.
    Modifier,
    /// No supports where it overlaps.
    SupportBlocker,
    /// Supports where it overlaps.
    SupportEnforcer,
    /// Subtracted from the object.
    Negative,
}

impl PartKind {
    pub fn orca_name(self) -> &'static str {
        match self {
            Self::Normal => "normal_part",
            Self::Modifier => "modifier_part",
            Self::SupportBlocker => "support_blocker",
            Self::SupportEnforcer => "support_enforcer",
            Self::Negative => "negative_part",
        }
    }

    /// A part type as people write it: `normal`, `modifier`,
    /// `support_blocker` (or `blocker`), `support_enforcer` (or `enforcer`),
    /// `negative`, or the slicer's own names.
    pub fn parse(text: &str) -> Result<Self, String> {
        Ok(match text.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "normal" | "normal_part" | "part" => Self::Normal,
            "modifier" | "modifier_part" => Self::Modifier,
            "support_blocker" | "blocker" => Self::SupportBlocker,
            "support_enforcer" | "enforcer" => Self::SupportEnforcer,
            "negative" | "negative_part" | "negative_volume" => Self::Negative,
            other => {
                return Err(format!(
                    "'{other}' is not a part type: use normal, modifier, support_blocker, support_enforcer, or negative"
                ))
            }
        })
    }

    pub fn of_orca(name: &str) -> Self {
        match name {
            "modifier_part" => Self::Modifier,
            "support_blocker" => Self::SupportBlocker,
            "support_enforcer" => Self::SupportEnforcer,
            "negative_part" => Self::Negative,
            _ => Self::Normal,
        }
    }

    /// Whether the part is printed material.
    pub fn is_solid(self) -> bool {
        self == Self::Normal
    }
}

/// A summary of one object, for listings.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ObjectInfo {
    /// Position in the build, from 0; tools take it in place of the name.
    pub index: usize,
    /// Object name, as the slicer shows it.
    pub name: String,
    /// Meshes the object is made of.
    pub parts: usize,
    /// Triangles over all parts.
    pub triangles: usize,
    /// Plate coordinates of the printed parts, or of every part when none
    /// prints, mm.
    pub bounds: Bounds,
    /// Width, depth, height, mm.
    pub size: [f64; 3],
    /// Filament slot, 1-based; none means slot 1.
    pub filament: Option<u32>,
    /// Triangles with colour paint.
    pub painted_triangles: usize,
}

impl Object {
    /// A one-part object.
    pub fn from_mesh(name: impl Into<String>, mesh: Mesh) -> Self {
        let name = name.into();
        Self {
            parts: vec![Part {
                name: name.clone(),
                mesh: Arc::new(mesh),
                ..Part::default()
            }],
            name,
            ..Self::default()
        }
    }

    /// The slot the object prints with. The slicers ignore a single part's
    /// own slot, so a one-part object takes its part's when it has none.
    pub fn slot(&self) -> u32 {
        let single = (self.parts.len() == 1)
            .then(|| self.parts[0].filament)
            .flatten();
        self.filament.or(single).unwrap_or(1)
    }

    /// The slot part `k` prints with, as the slicers resolve it.
    pub fn part_slot(&self, k: usize) -> u32 {
        if self.parts.len() == 1 {
            self.slot()
        } else {
            self.parts[k].filament.unwrap_or_else(|| self.slot())
        }
    }

    /// The solid parts in plate coordinates, as one mesh.
    pub fn world_mesh(&self) -> Mesh {
        let mut out = Mesh::default();
        for part in self.parts.iter().filter(|p| p.kind.is_solid()) {
            let mut m = Mesh::clone(&part.mesh);
            m.transform(&part.transform.then(&self.transform));
            out.append(&m);
        }
        out
    }

    /// Plate-space bounds of the solid parts, without copying meshes.
    pub fn bounds(&self) -> Bounds {
        let mut b = Bounds::EMPTY;
        for part in self.parts.iter().filter(|p| p.kind.is_solid()) {
            let t = part.transform.then(&self.transform);
            for v in &part.mesh.vertices {
                b.add(t.apply(crate::geometry::widen(*v)));
            }
        }
        b
    }

    pub fn info(&self, index: usize) -> ObjectInfo {
        // With no printed part, the bounds of what there is.
        let bounds = Some(self.bounds())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| self.all_bounds());
        ObjectInfo {
            index,
            name: self.name.clone(),
            parts: self.parts.len(),
            triangles: self.parts.iter().map(|p| p.mesh.triangles.len()).sum(),
            size: bounds.size(),
            bounds,
            filament: self.filament,
            painted_triangles: self.parts.iter().map(|p| p.paint.len()).sum(),
        }
    }

    /// Plate-space bounds of every part, modifiers and blockers included.
    pub fn all_bounds(&self) -> Bounds {
        let mut b = Bounds::EMPTY;
        for part in &self.parts {
            let t = part.transform.then(&self.transform);
            for v in &part.mesh.vertices {
                b.add(t.apply(crate::geometry::widen(*v)));
            }
        }
        b
    }

    /// Slots the printed parts print with, their paint included, in order.
    pub fn printed_slots(&self) -> Vec<u32> {
        let mut used: Vec<u32> = (0..self.parts.len())
            .filter(|&k| self.parts[k].kind.is_solid())
            .map(|k| self.part_slot(k))
            .collect();
        for part in self.parts.iter().filter(|p| p.kind.is_solid()) {
            used.extend(paint_slots(part.paint.iter().map(|(_, code)| &**code)));
        }
        used.sort_unstable();
        used.dedup();
        used
    }

    /// Whether the object holds supports slicecraft made.
    pub fn is_supports(&self) -> bool {
        marked_supports(&self.settings)
    }

    /// What [`Outline`] keeps of the object.
    pub fn outline(&self) -> ObjectOutline {
        ObjectOutline {
            name: self.name.clone(),
            supports: self.is_supports(),
            transform: self.transform,
            unprintable: self.unprintable,
            slots: self.printed_slots(),
            parts: self
                .parts
                .iter()
                .map(|p| {
                    let t = p.transform.then(&self.transform);
                    let mut bounds = Bounds::EMPTY;
                    for v in &p.mesh.vertices {
                        bounds.add(t.apply(crate::geometry::widen(*v)));
                    }
                    PartOutline {
                        name: p.name.clone(),
                        kind: p.kind,
                        transform: p.transform,
                        bounds,
                        triangles: p.mesh.triangles.len(),
                    }
                })
                .collect(),
        }
    }

    /// Move the object so its lowest point is on the plate.
    pub fn drop_to_bed(&mut self) {
        let b = self.bounds();
        if !b.is_empty() {
            self.transform = self
                .transform
                .then(&Transform::translation([0.0, 0.0, -b.min[2]]));
        }
    }
}

/// The object setting that marks supports slicecraft made, so a user's own
/// object called Supports is never taken for them.
pub const SUPPORTS_MARK: (&str, &str) = ("slicecraft_supports", "1");

/// Whether an object with these settings holds supports slicecraft made.
pub fn marked_supports(settings: &[(String, String)]) -> bool {
    settings
        .iter()
        .any(|(k, v)| (k.as_str(), v.as_str()) == SUPPORTS_MARK)
}

/// The slots painted triangles use, from the slicer's paint codes.
pub fn paint_slots<'a>(codes: impl IntoIterator<Item = &'a str>) -> Vec<u32> {
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut states = Vec::new();
    for code in codes {
        if !seen.insert(code) {
            continue;
        }
        if let Ok(tree) = crate::fdm::paint::PaintTree::decode(code) {
            states.clear();
            tree.states(&mut states);
            out.extend(states.iter().copied().filter(|s| *s > 0));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// What sizes, scaling, and plate checks need of a scene: names, types,
/// transforms, plate bounds, and slots, without meshes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outline {
    pub objects: Vec<ObjectOutline>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObjectOutline {
    pub name: String,
    /// Object to plate.
    pub transform: Transform,
    pub parts: Vec<PartOutline>,
    /// The slicer leaves the object out of the print.
    pub unprintable: bool,
    /// The object holds supports slicecraft made.
    pub supports: bool,
    /// Slots the printed parts print with, paint included.
    pub slots: Vec<u32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PartOutline {
    pub name: String,
    pub kind: PartKind,
    /// Part to object.
    pub transform: Transform,
    /// Plate coordinates of the part's vertices.
    pub bounds: Bounds,
    pub triangles: usize,
}

impl ObjectOutline {
    /// Plate bounds of the printed parts, as [`Object::bounds`].
    pub fn bounds(&self) -> Bounds {
        self.parts
            .iter()
            .filter(|p| p.kind.is_solid())
            .fold(Bounds::EMPTY, |b, p| b.union(&p.bounds))
    }

    /// The printed parts' bounds, or every part's when none is printed.
    pub fn measured(&self) -> Bounds {
        Some(self.bounds())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| {
                self.parts
                    .iter()
                    .fold(Bounds::EMPTY, |b, p| b.union(&p.bounds))
            })
    }
}

impl Outline {
    /// Plate bounds of every printed part.
    pub fn bounds(&self) -> Bounds {
        self.objects
            .iter()
            .fold(Bounds::EMPTY, |b, o| b.union(&o.bounds()))
    }

    /// Apply `change`. Bounds follow exactly when its transform is
    /// axis-aligned, as scales and moves are.
    pub fn apply(&mut self, change: &Change) -> Result<(), String> {
        let o = self
            .objects
            .get_mut(change.object)
            .ok_or_else(|| format!("no object {}", change.object))?;
        match change.part {
            None => {
                o.transform = o.transform.then(&change.plate);
                for p in &mut o.parts {
                    p.bounds = p.bounds.transformed(&change.plate);
                }
            }
            Some(k) => {
                let into = change.part_transform(&o.transform)?;
                let p = o
                    .parts
                    .get_mut(k)
                    .ok_or_else(|| format!("{} has no part {k}", o.name))?;
                p.transform = p.transform.then(&into);
                p.bounds = p.bounds.transformed(&change.plate);
            }
        }
        Ok(())
    }
}

/// A plate-space transform for one object, or one part of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Change {
    pub object: usize,
    pub part: Option<usize>,
    /// Applied in plate coordinates, after everything else.
    pub plate: Transform,
}

impl Change {
    /// What a part's own transform takes on so that its plate coordinates
    /// change by `plate`: object, plate change, back into the object.
    fn part_transform(&self, object: &Transform) -> Result<Transform, String> {
        let back = object
            .inverse()
            .ok_or("the object's transform is flat and cannot be undone")?;
        Ok(object.then(&self.plate).then(&back))
    }
}

impl Scene {
    pub fn bounds(&self) -> Bounds {
        self.objects
            .iter()
            .fold(Bounds::EMPTY, |b, o| b.union(&o.bounds()))
    }

    /// Every solid part on the plate as one mesh, for resin slicing.
    pub fn world_mesh(&self) -> Mesh {
        let mut out = Mesh::default();
        for o in &self.objects {
            out.append(&o.world_mesh());
        }
        out
    }

    /// The scene without its meshes.
    pub fn outline(&self) -> Outline {
        Outline {
            objects: self.objects.iter().map(Object::outline).collect(),
        }
    }

    /// Apply `change` to the transforms; meshes and paint stay as they are.
    pub fn apply(&mut self, change: &Change) -> Result<(), String> {
        let o = self
            .objects
            .get_mut(change.object)
            .ok_or_else(|| format!("no object {}", change.object))?;
        match change.part {
            None => o.transform = o.transform.then(&change.plate),
            Some(k) => {
                let into = change.part_transform(&o.transform)?;
                let p = o
                    .parts
                    .get_mut(k)
                    .ok_or_else(|| format!("{} has no part {k}", o.name))?;
                p.transform = p.transform.then(&into);
            }
        }
        Ok(())
    }

    pub fn triangles(&self) -> usize {
        self.objects
            .iter()
            .flat_map(|o| &o.parts)
            .map(|p| p.mesh.triangles.len())
            .sum()
    }

    pub fn metadata(&self, key: &str) -> Option<&str> {
        self.metadata
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn set_metadata(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.metadata.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.metadata.push((key.to_string(), value)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_mesh_applies_part_then_object_transforms() {
        let mut o = Object::from_mesh("cube", Mesh::cuboid([0.0; 3], [1.0; 3]));
        o.parts[0].transform = Transform::scale([2.0, 2.0, 2.0]);
        o.transform = Transform::translation([10.0, 0.0, 0.0]);
        let b = o.world_mesh().bounds();
        assert_eq!(b.min, [10.0, 0.0, 0.0]);
        assert_eq!(b.max, [12.0, 2.0, 2.0]);
        assert_eq!(o.bounds(), b);
    }

    #[test]
    fn a_part_scaled_on_a_turned_object_follows_the_plate_box() {
        use crate::resize::Pivot;
        let mut o = Object::from_mesh("base", Mesh::cuboid([0.0; 3], [10.0; 3]));
        o.parts.push(Part {
            name: "logo".into(),
            mesh: Mesh::cuboid([2.0, 2.0, 10.0], [4.0, 6.0, 11.0]).into(),
            ..Part::default()
        });
        o.transform = Transform::rotation_deg([0.0, 0.0, 30.0])
            .then(&Transform::translation([100.0, 50.0, 0.0]));
        let mut scene = Scene {
            objects: vec![o],
            ..Scene::default()
        };
        let mut outline = scene.outline();
        let before = outline.objects[0].parts[1].bounds;
        let change = Change {
            object: 0,
            part: Some(1),
            plate: Pivot::Center.scale(&before, [2.0; 3]),
        };
        scene.apply(&change).unwrap();
        outline.apply(&change).unwrap();
        let measured = scene.outline();
        let close = |a: Bounds, b: Bounds| {
            (0..3).all(|i| (a.min[i] - b.min[i]).abs() < 1e-4 && (a.max[i] - b.max[i]).abs() < 1e-4)
        };
        assert!(close(
            measured.objects[0].parts[1].bounds,
            outline.objects[0].parts[1].bounds
        ));
        let c = measured.objects[0].parts[1].bounds.center();
        assert!((0..3).all(|i| (c[i] - before.center()[i]).abs() < 1e-4));
        // The base did not move.
        assert!(close(
            measured.objects[0].parts[0].bounds,
            outline.objects[0].parts[0].bounds
        ));
        // A whole object: the transform takes it.
        let whole = Change {
            object: 0,
            part: None,
            plate: Transform::scale([0.5; 3]),
        };
        scene.apply(&whole).unwrap();
        outline.apply(&whole).unwrap();
        assert!(close(
            scene.outline().objects[0].bounds(),
            outline.objects[0].bounds()
        ));
        assert!((scene.objects[0].transform.axis_scales()[0] - 0.5).abs() < 1e-12);
    }
}
