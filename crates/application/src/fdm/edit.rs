//! Editing a project's objects and parts: names, part types, settings,
//! removal, and new parts.

use anyhow::{anyhow, bail, Result};
use serde::Deserialize;
use slicecraft_domain::scene::{Object, Part, PartKind, Scene};

use super::{find_object, Names};

/// An object, or one of its parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub object: usize,
    pub part: Option<usize>,
}

/// `OBJECT` or `OBJECT/PART`, each by index or name. A whole object name
/// containing `/` is tried first.
pub fn target(scene: &(impl Names + ?Sized), text: &str) -> Result<Target> {
    let text = text.trim();
    if let Ok(object) = find_object(scene, text) {
        return Ok(Target { object, part: None });
    }
    let (o, p) = text
        .rsplit_once('/')
        .ok_or_else(|| find_object(scene, text).unwrap_err())?;
    let object = find_object(scene, o.trim())?;
    let parts = scene.part_names(object);
    let p = p.trim();
    let part = match p.parse::<usize>() {
        Ok(k) if k < parts.len() => k,
        _ => parts.iter().position(|x| *x == p).ok_or_else(|| {
            anyhow!(
                "{} has no part '{p}'. Parts: {}",
                scene.object_names()[object],
                parts
                    .iter()
                    .enumerate()
                    .map(|(k, x)| format!("{k} {x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?,
    };
    Ok(Target {
        object,
        part: Some(part),
    })
}

/// One change.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Rename(Target, String),
    Kind(Target, PartKind),
    /// Set a setting, or remove it with `None`.
    Set(Target, String, Option<String>),
    Remove(Target),
}

fn split<'a>(text: &'a str, sep: char, form: &str) -> Result<(&'a str, &'a str)> {
    text.rsplit_once(sep)
        .map(|(a, b)| (a.trim(), b.trim()))
        .ok_or_else(|| anyhow!("'{text}' is not {form}"))
}

/// `TARGET=NAME`.
pub fn rename(scene: &Scene, text: &str) -> Result<Edit> {
    let (t, name) = split(text, '=', "TARGET=NAME")?;
    if name.is_empty() {
        bail!("'{text}': the new name is empty");
    }
    Ok(Edit::Rename(target(scene, t)?, name.to_string()))
}

/// `OBJECT/PART=TYPE`.
pub fn kind(scene: &Scene, text: &str) -> Result<Edit> {
    let (t, k) = split(text, '=', "OBJECT/PART=TYPE")?;
    let target = target(scene, t)?;
    if target.part.is_none() && scene.objects[target.object].parts.len() != 1 {
        bail!("'{t}' is an object with several parts; name the part as OBJECT/PART");
    }
    Ok(Edit::Kind(
        Target {
            part: target.part.or(Some(0)),
            ..target
        },
        PartKind::parse(k).map_err(anyhow::Error::msg)?,
    ))
}

/// `TARGET:KEY=VALUE`; an empty value removes the setting.
pub fn set(scene: &Scene, text: &str) -> Result<Edit> {
    let (t, kv) = text
        .split_once(':')
        .ok_or_else(|| anyhow!("'{text}' is not TARGET:KEY=VALUE"))?;
    let (key, value) = kv
        .split_once('=')
        .ok_or_else(|| anyhow!("'{text}' is not TARGET:KEY=VALUE"))?;
    let key = key.trim();
    if key.is_empty() || matches!(key, "name" | "extruder" | "matrix") {
        bail!("'{key}' cannot be set this way: use rename, fdm_assign, or the transform tools");
    }
    let value = value.trim();
    Ok(Edit::Set(
        target(scene, t)?,
        key.to_string(),
        (!value.is_empty()).then(|| value.to_string()),
    ))
}

/// `TARGET`.
pub fn remove(scene: &Scene, text: &str) -> Result<Edit> {
    Ok(Edit::Remove(target(scene, text)?))
}

/// Apply edits whose targets were all resolved on the scene as it was.
/// Removals happen last, from the end, so indices stay valid.
pub fn apply(scene: &mut Scene, edits: Vec<Edit>) -> Result<Vec<String>> {
    let mut done = Vec::new();
    let mut removals = Vec::new();
    for edit in edits {
        match edit {
            Edit::Rename(t, name) => {
                let o = &mut scene.objects[t.object];
                match t.part {
                    None => {
                        done.push(format!("object {} is now {name}", o.name));
                        o.name = name;
                    }
                    Some(k) => {
                        done.push(format!("part {}/{} is now {name}", o.name, o.parts[k].name));
                        o.parts[k].name = name;
                    }
                }
            }
            Edit::Kind(t, kind) => {
                let o = &mut scene.objects[t.object];
                let k = t.part.unwrap_or(0);
                o.parts[k].kind = kind;
                done.push(format!(
                    "part {}/{} is a {}",
                    o.name,
                    o.parts[k].name,
                    kind.orca_name()
                ));
            }
            Edit::Set(t, key, value) => {
                let o = &mut scene.objects[t.object];
                let (label, settings) = match t.part {
                    None => (o.name.clone(), &mut o.settings),
                    Some(k) => (
                        format!("{}/{}", o.name, o.parts[k].name),
                        &mut o.parts[k].settings,
                    ),
                };
                settings.retain(|(k, _)| *k != key);
                match value {
                    Some(v) => {
                        done.push(format!("{label}: {key} = {v}"));
                        settings.push((key, v));
                    }
                    None => done.push(format!("{label}: {key} back to the project's value")),
                }
            }
            Edit::Remove(t) => removals.push(t),
        }
    }
    // From the end: parts before their object, later objects first.
    removals.sort_by_key(|t| std::cmp::Reverse((t.object, t.part)));
    removals.dedup();
    for t in removals {
        match t.part {
            None => {
                let o = scene.objects.remove(t.object);
                done.push(format!("removed object {}", o.name));
            }
            Some(k) => {
                let o = &mut scene.objects[t.object];
                if o.parts.len() == 1 {
                    bail!("{} has only this part; remove the object instead", o.name);
                }
                let p = o.parts.remove(k);
                done.push(format!("removed part {}/{}", o.name, p.name));
            }
        }
    }
    Ok(done)
}

/// What the slicer lets an object or part override: its process (print)
/// settings. Printer and filament settings apply to the whole plate.
#[derive(Debug, Clone, Default)]
pub struct KeyScope {
    /// Keys of a process preset: allowed per object.
    pub process: Vec<String>,
    /// Keys of printer and filament presets.
    pub plate: Vec<String>,
}

/// Prefixes and keys that belong to the printer, the plate, or a filament,
/// for when no slicer is installed to ask.
const PLATE_PREFIXES: &[&str] = &[
    "machine_",
    "printer_",
    "filament_",
    "nozzle_",
    "extruder_",
    "bed_",
    "chamber_",
    "thumbnails",
];
const PLATE_KEYS: &[&str] = &[
    "printable_area",
    "printable_height",
    "curr_bed_type",
    "gcode_flavor",
    "retraction_length",
    "retraction_speed",
    "deretraction_speed",
    "z_hop",
    "wipe_tower_x",
    "wipe_tower_y",
    "enable_prime_tower",
    "prime_tower_width",
    "prime_volume",
    "flush_volumes_matrix",
    "flush_volumes_vector",
];

/// Refuse a per-object or per-part setting the slicer only keeps for the
/// whole plate (printer and filament settings): set it on the project with
/// `fdm_settings` instead.
pub fn refuse_plate_key(key: &str, scope: Option<&KeyScope>) -> Result<()> {
    let plate_only = match scope {
        Some(s) if !s.process.is_empty() => {
            !s.process.iter().any(|k| k == key)
                && (s.plate.iter().any(|k| k == key) || PLATE_KEYS.contains(&key))
        }
        _ => {
            PLATE_KEYS.contains(&key)
                || PLATE_PREFIXES.iter().any(|p| key.starts_with(p))
                || key.ends_with("_gcode")
        }
    };
    if plate_only {
        bail!("'{key}' is a printer or filament setting, kept for the whole plate: set it with fdm_settings set, not per object");
    }
    Ok(())
}

/// Which coordinates an added part's file is in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frame {
    /// The frame of the object's own source file: meshes exported together
    /// from one CAD model land where they belong, wherever the object was
    /// arranged.
    #[default]
    Object,
    /// Plate coordinates, as `fdm_info` reports them.
    Plate,
}

/// How the object's source file maps into the object: its first printed
/// part's matrix, after undoing the offset the slicer moved that part's
/// vertices by when it loaded the file (`source_offset_*`).
pub fn source_frame(
    object: &slicecraft_domain::scene::Object,
) -> slicecraft_domain::geometry::Transform {
    use slicecraft_domain::geometry::Transform;
    let Some(first) = object
        .parts
        .iter()
        .find(|p| p.kind.is_solid())
        .or(object.parts.first())
    else {
        return Transform::IDENTITY;
    };
    let offset = |axis: &str| -> f64 {
        first
            .settings
            .iter()
            .find(|(k, _)| k == &format!("source_offset_{axis}"))
            .and_then(|(_, v)| v.trim().parse().ok())
            .unwrap_or(0.0)
    };
    Transform::translation([-offset("x"), -offset("y"), -offset("z")]).then(&first.transform)
}

/// Add parts to object `object`. Their coordinates are in `frame`.
pub fn add_parts(scene: &mut Scene, object: usize, parts: Vec<Part>, frame: Frame) -> Result<()> {
    let o = &mut scene.objects[object];
    let into = match frame {
        Frame::Object => source_frame(o),
        Frame::Plate => o
            .transform
            .inverse()
            .ok_or_else(|| anyhow!("{}'s transform cannot be undone", o.name))?,
    };
    for mut part in parts {
        part.transform = part.transform.then(&into);
        o.parts.push(part);
    }
    Ok(())
}

/// `target` as an object of its own, all its parts printed ones, in plate
/// coordinates or in the frame of its object's source file.
pub fn alone(scene: &Scene, target: Target, frame: Frame) -> Result<Object> {
    let o = &scene.objects[target.object];
    let to = match frame {
        Frame::Plate => o.transform,
        Frame::Object => source_frame(o)
            .inverse()
            .ok_or_else(|| anyhow!("the object's source frame cannot be undone"))?,
    };
    let parts = match target.part {
        Some(k) => std::slice::from_ref(&o.parts[k]),
        None => &o.parts,
    };
    Ok(Object {
        name: match target.part {
            Some(k) => o.parts[k].name.clone(),
            None => o.name.clone(),
        },
        parts: parts
            .iter()
            .map(|p| Part {
                // Part to object, then object to plate or to its source file.
                transform: p.transform.then(&to),
                kind: PartKind::Normal,
                ..p.clone()
            })
            .collect(),
        ..Object::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::geometry::Transform;
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::Object;

    fn scene() -> Scene {
        let mut o = Object::from_mesh("Spod", Mesh::cuboid([0.0; 3], [10.0; 3]));
        o.parts.push(Part {
            name: "logo".into(),
            mesh: Mesh::cuboid([0.0; 3], [1.0; 3]).into(),
            ..Part::default()
        });
        o.transform = Transform::translation([100.0, 50.0, 0.0]);
        Scene {
            objects: vec![o],
            ..Scene::default()
        }
    }

    #[test]
    fn printer_and_filament_keys_are_refused_per_object() {
        assert!(refuse_plate_key("nozzle_diameter", None).is_err());
        assert!(refuse_plate_key("filament_type", None).is_err());
        assert!(refuse_plate_key("machine_start_gcode", None).is_err());
        assert!(refuse_plate_key("ironing_type", None).is_ok());
        assert!(refuse_plate_key("ironing_typo", None).is_ok());
        let scope = KeyScope {
            process: vec!["wall_loops".into(), "ironing_type".into()],
            plate: vec!["nozzle_diameter".into(), "nozzle_temperature".into()],
        };
        assert!(refuse_plate_key("nozzle_temperature", Some(&scope)).is_err());
        assert!(refuse_plate_key("wall_loops", Some(&scope)).is_ok());
        // Unknown to both: left to the unknown-key warning.
        assert!(refuse_plate_key("ironing_typo", Some(&scope)).is_ok());
    }

    #[test]
    fn edits_resolve_first_and_remove_last() {
        let mut s = scene();
        let edits = vec![
            rename(&s, "Spod/logo=Logo").unwrap(),
            kind(&s, "0/1=modifier").unwrap(),
            set(&s, "Spod:enable_support=1").unwrap(),
            set(&s, "0/logo:ironing_type=top").unwrap(),
            remove(&s, "Spod/0").unwrap(),
        ];
        let done = apply(&mut s, edits).unwrap();
        assert_eq!(done.len(), 5, "{done:?}");
        let o = &s.objects[0];
        assert_eq!(o.parts.len(), 1);
        assert_eq!(o.parts[0].name, "Logo");
        assert_eq!(o.parts[0].kind, PartKind::Modifier);
        assert_eq!(o.settings, vec![("enable_support".into(), "1".into())]);
        assert_eq!(o.parts[0].settings[0].0, "ironing_type");
        assert!(set(&s, "0:extruder=2").is_err());
        assert!(target(&s, "Spod/nope").is_err());
        assert!(apply(&mut s, vec![remove(&scene(), "0/0").unwrap()]).is_err());
    }

    #[test]
    fn added_parts_follow_the_object_or_keep_plate_coordinates() {
        // The object's mesh came from a file at 0..10 and was arranged to X 100, Y 50.
        let part = || Part {
            name: "inlay".into(),
            mesh: Mesh::cuboid([2.0, 2.0, 9.0], [4.0, 4.0, 10.0]).into(),
            ..Part::default()
        };
        let mut s = scene();
        add_parts(&mut s, 0, vec![part()], Frame::Object).unwrap();
        let o = &s.objects[0];
        let mut m = Mesh::clone(&o.parts[2].mesh);
        m.transform(&o.parts[2].transform.then(&o.transform));
        let b = m.bounds();
        assert!(
            (b.min[0] - 102.0).abs() < 1e-6 && (b.min[1] - 52.0).abs() < 1e-6,
            "{b:?}"
        );

        let mut s = scene();
        add_parts(&mut s, 0, vec![part()], Frame::Plate).unwrap();
        let o = &s.objects[0];
        let mut m = Mesh::clone(&o.parts[2].mesh);
        m.transform(&o.parts[2].transform.then(&o.transform));
        assert!((m.bounds().min[0] - 2.0).abs() < 1e-6);
    }

    #[test]
    fn the_source_frame_undoes_the_slicers_offset() {
        // As ElegooSlicer stores a loaded STL: vertices shifted by the source
        // offset, the part moved back by its matrix.
        let mut s = scene();
        let o = &mut s.objects[0];
        o.parts[0].transform = Transform::translation([0.0, 0.0, 8.95]);
        o.parts[0].settings = vec![("source_offset_z".into(), "8.95".into())];
        let f = source_frame(o);
        let p = f.apply([1.0, 2.0, 3.0]);
        assert!((p[2] - 3.0).abs() < 1e-9, "{p:?}");
    }
}
