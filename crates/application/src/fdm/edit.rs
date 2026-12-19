//! Editing a project's objects and parts: names, part types, settings,
//! removal, and new parts.

use anyhow::{anyhow, bail, Result};
use slicecraft_domain::scene::{Part, PartKind, Scene};

use super::find_object;

/// An object, or one of its parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub object: usize,
    pub part: Option<usize>,
}

/// `OBJECT` or `OBJECT/PART`, each by index or name. A whole object name
/// containing `/` is tried first.
pub fn target(scene: &Scene, text: &str) -> Result<Target> {
    let text = text.trim();
    if let Ok(object) = find_object(scene, text) {
        return Ok(Target { object, part: None });
    }
    let (o, p) = text
        .rsplit_once('/')
        .ok_or_else(|| find_object(scene, text).unwrap_err())?;
    let object = find_object(scene, o.trim())?;
    let parts = &scene.objects[object].parts;
    let p = p.trim();
    let part = match p.parse::<usize>() {
        Ok(k) if k < parts.len() => k,
        _ => parts.iter().position(|x| x.name == p).ok_or_else(|| {
            anyhow!(
                "{} has no part '{p}'. Parts: {}",
                scene.objects[object].name,
                parts
                    .iter()
                    .enumerate()
                    .map(|(k, x)| format!("{k} {}", x.name))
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

/// Add parts given in plate coordinates to object `object`, keeping where
/// they are on the plate.
pub fn add_parts(scene: &mut Scene, object: usize, parts: Vec<Part>) -> Result<()> {
    let o = &mut scene.objects[object];
    let back = o
        .transform
        .inverse()
        .ok_or_else(|| anyhow!("{}'s transform cannot be undone", o.name))?;
    for mut part in parts {
        part.transform = part.transform.then(&back);
        o.parts.push(part);
    }
    Ok(())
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
            mesh: Mesh::cuboid([0.0; 3], [1.0; 3]),
            ..Part::default()
        });
        o.transform = Transform::translation([100.0, 50.0, 0.0]);
        Scene {
            objects: vec![o],
            ..Scene::default()
        }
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
    fn added_parts_stay_where_they_are_on_the_plate() {
        let mut s = scene();
        let part = Part {
            name: "new".into(),
            mesh: Mesh::cuboid([100.0, 50.0, 10.0], [101.0, 51.0, 11.0]),
            ..Part::default()
        };
        add_parts(&mut s, 0, vec![part]).unwrap();
        let world = s.objects[0].world_mesh().bounds();
        assert!((world.max[2] - 11.0).abs() < 1e-6, "{world:?}");
        assert!((world.max[0] - 110.0).abs() < 1e-6);
    }
}
