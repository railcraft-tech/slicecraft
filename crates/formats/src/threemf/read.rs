//! Reading a 3MF into a [`Package`].

use std::collections::HashMap;
use std::io::{BufReader, Read, Seek};

use anyhow::{anyhow, bail, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use slicecraft_domain::geometry::Transform;
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::scene::{Object, Painted, Part, Scene};

use super::xml::{attr, number};
use super::{ObjectIds, Package, MODEL_PATH};

/// One `<object>` of a model file.
#[derive(Debug, Default)]
struct ObjectDef {
    name: Option<String>,
    mesh: Option<Mesh>,
    paint: Vec<(u32, Box<str>)>,
    other_paint: Vec<(String, Painted)>,
    components: Vec<Component>,
}

#[derive(Debug)]
struct Component {
    object: u32,
    /// Another model file, production extension.
    path: Option<String>,
    transform: Transform,
}

#[derive(Debug)]
struct Item {
    object: u32,
    path: Option<String>,
    transform: Transform,
    printable: bool,
}

#[derive(Debug, Default)]
struct ModelFile {
    objects: HashMap<u32, ObjectDef>,
    build: Vec<Item>,
    metadata: Vec<(String, String)>,
}

pub fn read<R: Read + Seek>(input: R) -> Result<Package> {
    let mut zip = zip::ZipArchive::new(input).context("not a 3MF: not a zip file")?;
    let root = root_model(&mut zip)?;
    let mut files: HashMap<String, ModelFile> = HashMap::new();
    let main = parse_model(&mut zip, &root)?;
    let mut scene = Scene {
        metadata: main.metadata.clone(),
        ..Scene::default()
    };
    let mut ids = Vec::new();
    let build = main.build;
    files.insert(
        root.clone(),
        ModelFile {
            build: Vec::new(),
            ..main
        },
    );
    for item in &build {
        let path = item
            .path
            .clone()
            .map_or_else(|| root.clone(), |p| normalize(&p));
        let mut parts = Vec::new();
        let mut part_ids = Vec::new();
        collect(
            &mut zip,
            &mut files,
            &path,
            item.object,
            Transform::IDENTITY,
            &mut parts,
            &mut part_ids,
            0,
        )?;
        let name = files[&path]
            .objects
            .get(&item.object)
            .and_then(|o| o.name.clone())
            .unwrap_or_else(|| format!("Object {}", item.object));
        scene.objects.push(Object {
            name,
            parts,
            transform: item.transform,
            unprintable: !item.printable,
            ..Object::default()
        });
        ids.push(ObjectIds {
            object: item.object,
            parts: part_ids,
        });
    }
    let mut attachments = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name().to_string();
        if entry.is_dir() || is_structural(&name) || files.contains_key(&name) {
            continue;
        }
        if name.ends_with(".model") && name.starts_with("3D/") {
            // A model file no build item reached; keep it only if it is not ours.
            continue;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes)?;
        attachments.push((name, bytes));
    }
    Ok(Package {
        scene,
        attachments,
        ids,
    })
}

fn is_structural(name: &str) -> bool {
    name == "[Content_Types].xml" || name.ends_with(".rels")
}

fn normalize(path: &str) -> String {
    path.trim_start_matches('/').to_string()
}

/// The root model named by `_rels/.rels`, or `3D/3dmodel.model`.
fn root_model<R: Read + Seek>(zip: &mut zip::ZipArchive<R>) -> Result<String> {
    let Ok(entry) = zip.by_name("_rels/.rels") else {
        return Ok(MODEL_PATH.into());
    };
    let mut reader = Reader::from_reader(BufReader::new(entry));
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Empty(e) | Event::Start(e) if e.local_name().as_ref() == b"Relationship" => {
                let kind = attr(&e, b"Type")?.unwrap_or_default();
                if kind.ends_with("/3dmodel") {
                    if let Some(target) = attr(&e, b"Target")? {
                        return Ok(normalize(&target));
                    }
                }
            }
            Event::Eof => return Ok(MODEL_PATH.into()),
            _ => {}
        }
        buf.clear();
    }
}

/// Walk an object and its components down to meshes, composing transforms.
#[allow(clippy::too_many_arguments)]
fn collect<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    files: &mut HashMap<String, ModelFile>,
    path: &str,
    id: u32,
    outer: Transform,
    parts: &mut Vec<Part>,
    part_ids: &mut Vec<u32>,
    depth: usize,
) -> Result<()> {
    if depth > 16 {
        bail!("components nest deeper than 16 levels at object {id} in {path}");
    }
    if !files.contains_key(path) {
        let model = parse_model(zip, path)?;
        files.insert(path.to_string(), model);
    }
    let file = files.get_mut(path).expect("just inserted");
    let def = file
        .objects
        .get_mut(&id)
        .ok_or_else(|| anyhow!("{path}: no object with id {id}"))?;
    // Build items may instance one object several times, so meshes are copied.
    if let Some(mesh) = &def.mesh {
        parts.push(Part {
            name: def.name.clone().unwrap_or_else(|| format!("Part {id}")),
            mesh: mesh.clone(),
            transform: outer,
            paint: def.paint.clone(),
            other_paint: def.other_paint.clone(),
            ..Part::default()
        });
        part_ids.push(id);
        return Ok(());
    }
    let components: Vec<(u32, Option<String>, Transform)> = def
        .components
        .iter()
        .map(|c| (c.object, c.path.clone(), c.transform))
        .collect();
    if components.is_empty() {
        bail!("{path}: object {id} has neither a mesh nor components");
    }
    for (object, sub_path, transform) in components {
        let sub = sub_path.map_or_else(|| path.to_string(), |p| normalize(&p));
        collect(
            zip,
            files,
            &sub,
            object,
            transform.then(&outer),
            parts,
            part_ids,
            depth + 1,
        )?;
    }
    Ok(())
}

fn unit_scale(unit: &str) -> Result<f32> {
    Ok(match unit {
        "micron" => 0.001,
        "millimeter" => 1.0,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        other => bail!("unknown 3MF unit '{other}'"),
    })
}

fn parse_model<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, path: &str) -> Result<ModelFile> {
    let entry = zip
        .by_name(path)
        .with_context(|| format!("the 3MF has no {path}"))?;
    let size = entry.size();
    parse_model_xml(BufReader::with_capacity(1 << 20, entry), size)
        .with_context(|| format!("in {path}"))
}

fn parse_model_xml(input: impl std::io::BufRead, size_hint: u64) -> Result<ModelFile> {
    let mut reader = Reader::from_reader(input);
    let mut buf = Vec::with_capacity(4096);
    let mut out = ModelFile::default();
    let mut scale = 1.0f32;
    let mut current: Option<(u32, ObjectDef)> = None;
    let mut vertices: Vec<[f32; 3]> = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    let mut paint: Vec<(u32, Box<str>)> = Vec::new();
    let mut other_paint: Vec<(String, Painted)> = Vec::new();
    let mut metadata_key: Option<String> = None;
    let mut in_build = false;
    loop {
        let event = reader.read_event_into(&mut buf)?;
        let (e, empty) = match &event {
            Event::Start(e) => (Some(e), false),
            Event::Empty(e) => (Some(e), true),
            _ => (None, false),
        };
        if let Some(e) = e {
            match e.local_name().as_ref() {
                b"model" => {
                    if let Some(unit) = attr(e, b"unit")? {
                        scale = unit_scale(&unit)?;
                    }
                }
                b"metadata" if current.is_none() && !in_build => {
                    let key = attr(e, b"name")?.map(|k| k.into_owned());
                    if empty {
                        if let Some(key) = key {
                            out.metadata.push((key, String::new()));
                        }
                    } else {
                        metadata_key = key;
                    }
                }
                b"object" => {
                    let id = number(e, b"id")?.context("object without id")?;
                    let def = ObjectDef {
                        name: attr(e, b"name")?.map(|n| n.into_owned()),
                        ..ObjectDef::default()
                    };
                    current = Some((id, def));
                    if vertices.capacity() == 0 {
                        // About 50 bytes of XML per vertex and per triangle.
                        let guess = (size_hint / 100) as usize;
                        vertices.reserve(guess.min(1 << 24));
                        triangles.reserve(guess.min(1 << 24));
                    }
                }
                b"vertex" => {
                    let x: f32 = number(e, b"x")?.context("vertex without x")?;
                    let y: f32 = number(e, b"y")?.context("vertex without y")?;
                    let z: f32 = number(e, b"z")?.context("vertex without z")?;
                    if !(x.is_finite() && y.is_finite() && z.is_finite()) {
                        bail!("a vertex coordinate is not a number");
                    }
                    vertices.push([x * scale, y * scale, z * scale]);
                }
                b"triangle" => {
                    let v1 = number(e, b"v1")?.context("triangle without v1")?;
                    let v2 = number(e, b"v2")?.context("triangle without v2")?;
                    let v3 = number(e, b"v3")?.context("triangle without v3")?;
                    let t = triangles.len() as u32;
                    triangles.push([v1, v2, v3]);
                    let painted = match attr(e, b"paint_color")? {
                        Some(p) => Some(p),
                        None => attr(e, b"mmu_segmentation")?,
                    };
                    if let Some(p) = painted {
                        if !p.is_empty() {
                            paint.push((t, p.into()));
                        }
                    }
                    for a in e.attributes().with_checks(false) {
                        let a = a?;
                        let Some(name) = other_paint_name(a.key.local_name().as_ref()) else {
                            continue;
                        };
                        let value = String::from_utf8_lossy(&a.value).into_owned();
                        if value.is_empty() {
                            continue;
                        }
                        match other_paint.iter_mut().find(|(n, _)| n == name) {
                            Some((_, list)) => list.push((t, value.into())),
                            None => other_paint.push((name.to_string(), vec![(t, value.into())])),
                        }
                    }
                }
                b"component" => {
                    let object = number(e, b"objectid")?.context("component without objectid")?;
                    let transform = transform_attr(e)?;
                    let path = attr(e, b"path")?.map(|p| p.into_owned());
                    if let Some((_, def)) = current.as_mut() {
                        def.components.push(Component {
                            object,
                            path,
                            transform,
                        });
                    }
                }
                b"build" => in_build = true,
                b"item" if in_build => {
                    let object = number(e, b"objectid")?.context("item without objectid")?;
                    out.build.push(Item {
                        object,
                        path: attr(e, b"path")?.map(|p| p.into_owned()),
                        transform: transform_attr(e)?,
                        printable: attr(e, b"printable")?.is_none_or(|v| v.trim() != "0"),
                    });
                }
                _ => {}
            }
        }
        match event {
            Event::Text(t) => {
                if let Some(key) = metadata_key.take() {
                    out.metadata.push((key, t.unescape()?.into_owned()));
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"metadata" => {
                    if let Some(key) = metadata_key.take() {
                        out.metadata.push((key, String::new()));
                    }
                }
                b"object" => {
                    if let Some((id, mut def)) = current.take() {
                        if !triangles.is_empty() {
                            let count = vertices.len() as u32;
                            if let Some(bad) = triangles.iter().flatten().find(|&&i| i >= count) {
                                bail!("object {id}: triangle names vertex {bad} of {count}");
                            }
                            def.mesh = Some(Mesh {
                                vertices: std::mem::take(&mut vertices),
                                triangles: std::mem::take(&mut triangles),
                            });
                            def.paint = std::mem::take(&mut paint);
                            def.other_paint = std::mem::take(&mut other_paint);
                        }
                        vertices.clear();
                        triangles.clear();
                        paint.clear();
                        other_paint.clear();
                        out.objects.insert(id, def);
                    }
                }
                b"build" => in_build = false,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

/// The project name of another per-triangle painting attribute, for the
/// BBS names and PrusaSlicer's `slic3rpe:` ones.
fn other_paint_name(local: &[u8]) -> Option<&'static str> {
    Some(match local {
        b"paint_supports" | b"custom_supports" => "paint_supports",
        b"paint_seam" | b"custom_seam" => "paint_seam",
        b"paint_fuzzy_skin" | b"fuzzy_skin" => "paint_fuzzy_skin",
        b"face_property" => "face_property",
        _ => return None,
    })
}

fn transform_attr(e: &quick_xml::events::BytesStart<'_>) -> Result<Transform> {
    match attr(e, b"transform")? {
        None => Ok(Transform::IDENTITY),
        Some(t) => Transform::from_3mf(&t).ok_or_else(|| anyhow!("bad transform '{t}'")),
    }
}

#[cfg(test)]
pub(super) fn parse_for_test(xml: &str) -> Result<usize> {
    Ok(parse_model_xml(xml.as_bytes(), xml.len() as u64)?
        .objects
        .len())
}
