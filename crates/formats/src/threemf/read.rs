//! Reading a 3MF into a [`Package`].

use std::collections::HashMap;
use std::io::{BufReader, Read, Seek};
use std::sync::Arc;
use std::vec::IntoIter;

use anyhow::{anyhow, bail, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use slicecraft_domain::geometry::Transform;
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::scene::{Object, Painted, Part, Scene};

use super::scan::{parse_chunk, MeshData, Splitter};
use super::xml::{attr, number};
use super::{ObjectIds, Package, MODEL_PATH};

/// Bytes of model text per chunk the workers parse.
const CHUNK_BYTES: usize = 2 << 20;

/// The most one attachment (settings, pictures, sliced G-code) may inflate
/// to. A zip can declare any size and hold a thousand times its own, and a
/// failed allocation ends the process.
const MAX_ATTACHMENT: u64 = 1 << 30;

/// The most all of a file's attachments may inflate to together.
const MAX_ATTACHMENTS: u64 = 2 << 30;

/// The most parts a file's build items may come to together: a few nested
/// levels of ten components multiply past any memory, and so do many items
/// of one such object.
const MAX_PARTS: usize = 10_000;

/// One `<object>` of a model file.
#[derive(Debug, Default)]
struct ObjectDef {
    name: Option<String>,
    /// Shared: an object instanced several times is not copied.
    mesh: Option<Arc<Mesh>>,
    paint: Arc<Painted>,
    other_paint: Vec<(String, Painted)>,
    components: Vec<Component>,
    /// Triangles of the mesh, counted in a light read where none are kept.
    counted: usize,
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
    read_chunked(input, CHUNK_BYTES)
}

/// [`read`], with model text parsed in chunks of `chunk` bytes.
pub(super) fn read_chunked<R: Read + Seek>(input: R, chunk: usize) -> Result<Package> {
    Ok(read_inner(input, chunk, None)?.package)
}

/// What a light read gives besides the package.
#[derive(Debug, Default)]
pub struct Light {
    /// Every part's mesh has its vertices and no triangles; its colour paint
    /// lists its distinct codes, each as triangle 0.
    pub package: Package,
    /// Each part's triangle count, per object.
    pub counts: Vec<Vec<usize>>,
    /// The model file each part's mesh is in, per object.
    pub files: Vec<Vec<String>>,
    /// The root model file.
    pub root: String,
    /// Every entry of the zip, by name.
    pub entries: Vec<String>,
}

/// A light read, for sizes and for writing new transforms: no triangles,
/// and only the attachments named in `keep`.
pub fn read_light<R: Read + Seek>(input: R, keep: &[&str]) -> Result<Light> {
    read_inner(input, CHUNK_BYTES, Some(keep))
}

/// The package, and what [`Light`] says besides. `light` keeps the named
/// attachments only, and no triangles.
fn read_inner<R: Read + Seek>(input: R, chunk: usize, light: Option<&[&str]>) -> Result<Light> {
    let mut zip = zip::ZipArchive::new(input).context("not a 3MF: not a zip file")?;
    let root = root_model(&mut zip)?;
    let mut files: HashMap<String, ModelFile> = HashMap::new();
    let is_light = light.is_some();
    let main = parse_model(&mut zip, &root, chunk, is_light)?;
    let mut scene = Scene {
        metadata: main.metadata.clone(),
        ..Scene::default()
    };
    let mut ids = Vec::new();
    // Each part's mesh, by file and object id; filled in at the end.
    let mut meshes: Vec<(usize, usize, String, u32)> = Vec::new();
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
        let mut found = Vec::new();
        collect(
            &mut zip,
            chunk,
            is_light,
            &mut files,
            &path,
            item.object,
            Transform::IDENTITY,
            &mut found,
            MAX_PARTS - meshes.len(),
            0,
        )?;
        let object = scene.objects.len();
        let mut parts = Vec::new();
        let mut part_ids = Vec::new();
        for (part, id, file) in found {
            meshes.push((object, parts.len(), file, id));
            parts.push(part);
            part_ids.push(id);
        }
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
    // Meshes are shared: a mesh used once moves into its part, one
    // instanced several times is shared between its parts.
    let mut uses: HashMap<(&str, u32), usize> = HashMap::new();
    for (_, _, file, id) in &meshes {
        *uses.entry((file.as_str(), *id)).or_default() += 1;
    }
    let mut counts: Vec<Vec<usize>> = scene
        .objects
        .iter()
        .map(|o| vec![0; o.parts.len()])
        .collect();
    let mut part_files: Vec<Vec<String>> = scene
        .objects
        .iter()
        .map(|o| vec![String::new(); o.parts.len()])
        .collect();
    for (object, part, file, id) in &meshes {
        let left = uses.get_mut(&(file.as_str(), *id)).expect("counted above");
        *left -= 1;
        let def = files
            .get_mut(file)
            .and_then(|f| f.objects.get_mut(id))
            .expect("collected above");
        counts[*object][*part] = def.counted;
        part_files[*object][*part].clone_from(file);
        let part = &mut scene.objects[*object].parts[*part];
        if *left == 0 {
            part.mesh = def.mesh.take().unwrap_or_default();
            part.paint = std::mem::take(&mut def.paint);
            part.other_paint = std::mem::take(&mut def.other_paint);
        } else {
            part.mesh = def.mesh.clone().unwrap_or_default();
            part.paint = def.paint.clone();
            part.other_paint = def.other_paint.clone();
        }
    }
    let mut attachments = Vec::new();
    let mut left = MAX_ATTACHMENTS;
    let entries: Vec<String> = zip.file_names().map(str::to_string).collect();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name().to_string();
        if entry.is_dir() || is_structural(&name) || files.contains_key(&name) {
            continue;
        }
        if light.is_some_and(|keep| !keep.contains(&name.as_str())) {
            continue;
        }
        if name.ends_with(".model") && name.starts_with("3D/") {
            // A model file no build item reached; keep it only if it is not ours.
            continue;
        }
        let bytes = read_attachment(&mut entry, MAX_ATTACHMENT.min(left)).with_context(|| {
            let before = (MAX_ATTACHMENTS - left) >> 20;
            format!("in {name}, after {before} MB of other attachments")
        })?;
        left -= bytes.len() as u64;
        attachments.push((name, bytes));
    }
    Ok(Light {
        package: Package {
            scene,
            attachments,
            ids,
        },
        counts,
        files: part_files,
        root,
        entries,
    })
}

/// An entry's bytes, up to `limit`. The size the zip declares is a hint
/// only.
fn read_attachment<R: Read>(entry: &mut zip::read::ZipFile<'_, R>, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(entry.size().min(16 << 20) as usize);
    entry.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        bail!("the entry unpacks to more than {} MB", limit >> 20);
    }
    Ok(bytes)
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
    let mut reader = Reader::from_reader(BufReader::new(entry.take(16 << 20)));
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
/// Each part found comes with its object id and model file; its mesh is
/// left empty. No more than `left` parts may be found.
#[allow(clippy::too_many_arguments)]
fn collect<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    chunk: usize,
    light: bool,
    files: &mut HashMap<String, ModelFile>,
    path: &str,
    id: u32,
    outer: Transform,
    found: &mut Vec<(Part, u32, String)>,
    left: usize,
    depth: usize,
) -> Result<()> {
    if depth > 16 {
        bail!("components nest deeper than 16 levels at object {id} in {path}");
    }
    if !files.contains_key(path) {
        let model = parse_model(zip, path, chunk, light)?;
        files.insert(path.to_string(), model);
    }
    let file = files.get_mut(path).expect("just inserted");
    let def = file
        .objects
        .get_mut(&id)
        .ok_or_else(|| anyhow!("{path}: no object with id {id}"))?;
    // The mesh comes later: build items may instance one object several
    // times, and only then must it be copied.
    if def.mesh.is_some() {
        let part = Part {
            name: def.name.clone().unwrap_or_else(|| format!("Part {id}")),
            transform: outer,
            ..Part::default()
        };
        if found.len() >= left {
            bail!("the file makes more than {MAX_PARTS} parts, at object {id} in {path}");
        }
        found.push((part, id, path.to_string()));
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
            chunk,
            light,
            files,
            &sub,
            object,
            transform.then(&outer),
            found,
            left,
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

fn parse_model<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    path: &str,
    chunk: usize,
    light: bool,
) -> Result<ModelFile> {
    let entry = zip
        .by_name(path)
        .with_context(|| format!("the 3MF has no {path}"))?;
    let size = entry.size();
    parse_model_stream(entry, size, chunk, light).with_context(|| format!("in {path}"))
}

/// Parse a model file: the inflating thread cuts the mesh runs into
/// chunks of about `chunk` bytes for the workers, and quick-xml reads the
/// rest once they are done.
fn parse_model_stream(
    input: impl Read,
    size_hint: u64,
    chunk: usize,
    light: bool,
) -> Result<ModelFile> {
    let threads = if size_hint < 4 * chunk as u64 {
        1
    } else {
        slicecraft_application::parallel::threads()
    };
    let mut splitter = Splitter::new(input, chunk);
    let mut runs: Vec<MeshData> = Vec::new();
    slicecraft_application::parallel::ordered(
        threads,
        || splitter.next_chunk(),
        |(run, bytes): (usize, Vec<u8>)| Ok((run, parse_chunk(&bytes, light)?)),
        |(run, data)| {
            if runs.len() <= run {
                runs.resize_with(run + 1, MeshData::default);
            }
            runs[run].append(data);
            Ok(())
        },
    )?;
    runs.resize_with(splitter.runs, MeshData::default);
    parse_skeleton(&splitter.skeleton, runs.into_iter())
}

/// The model file's text without the contents of its mesh runs, which
/// `runs` holds in order.
fn parse_skeleton(skeleton: &[u8], mut runs: IntoIter<MeshData>) -> Result<ModelFile> {
    let mut reader = Reader::from_reader(skeleton);
    let mut buf = Vec::with_capacity(4096);
    let mut out = ModelFile::default();
    let mut scale = 1.0f32;
    let mut current: Option<(u32, ObjectDef)> = None;
    let mut vertices: Vec<[f32; 3]> = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    let mut paint: Vec<(u32, Box<str>)> = Vec::new();
    let mut other_paint: Vec<(String, Painted)> = Vec::new();
    let mut counted = 0usize;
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
                }
                b"vertices" | b"triangles" if !empty => {
                    let run = runs
                        .next()
                        .context("the mesh runs and the model text disagree")?;
                    counted += run.counted;
                    add_run(
                        run,
                        scale,
                        &mut vertices,
                        &mut triangles,
                        &mut paint,
                        &mut other_paint,
                    )?;
                }
                b"vertex" => {
                    let x: f32 = number(e, b"x")?.context("vertex without x")?;
                    let y: f32 = number(e, b"y")?.context("vertex without y")?;
                    let z: f32 = number(e, b"z")?.context("vertex without z")?;
                    let v = [x * scale, y * scale, z * scale];
                    finite(&v)?;
                    vertices.push(v);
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
                        if a.value.is_empty() {
                            continue;
                        }
                        let value = String::from_utf8_lossy(&a.value);
                        let value = quick_xml::escape::unescape(&value)?.into_owned();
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
                        if !triangles.is_empty() || counted > 0 {
                            def.counted = counted + triangles.len();
                            let count = vertices.len() as u32;
                            if let Some(bad) = triangles.iter().flatten().find(|&&i| i >= count) {
                                bail!("object {id}: triangle names vertex {bad} of {count}");
                            }
                            def.mesh = Some(Arc::new(Mesh {
                                vertices: std::mem::take(&mut vertices),
                                triangles: std::mem::take(&mut triangles),
                            }));
                            def.paint = Arc::new(std::mem::take(&mut paint));
                            def.other_paint = std::mem::take(&mut other_paint);
                        }
                        counted = 0;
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

/// Add a run's vertices and triangles to the object's, in `scale`.
fn add_run(
    run: MeshData,
    scale: f32,
    vertices: &mut Vec<[f32; 3]>,
    triangles: &mut Vec<[u32; 3]>,
    paint: &mut Painted,
    other_paint: &mut Vec<(String, Painted)>,
) -> Result<()> {
    let mut run = run;
    if scale != 1.0 {
        for v in &mut run.vertices {
            *v = [v[0] * scale, v[1] * scale, v[2] * scale];
            // Finite as written, but maybe not in millimetres.
            finite(v)?;
        }
    }
    let offset = triangles.len() as u32;
    if vertices.is_empty() {
        *vertices = run.vertices;
    } else {
        vertices.extend_from_slice(&run.vertices);
    }
    if triangles.is_empty() {
        *triangles = run.triangles;
    } else {
        triangles.extend_from_slice(&run.triangles);
    }
    let shift = move |(t, p): (u32, Box<str>)| (t + offset, p);
    paint.extend(run.paint.into_iter().map(shift));
    for (name, list) in run.other_paint {
        let list = list.into_iter().map(shift);
        match other_paint.iter_mut().find(|(n, _)| n == name) {
            Some((_, mine)) => mine.extend(list),
            None => other_paint.push((name.to_string(), list.collect())),
        }
    }
    Ok(())
}

fn finite(v: &[f32; 3]) -> Result<()> {
    if v.iter().all(|c| c.is_finite()) {
        return Ok(());
    }
    bail!("a vertex coordinate is not a number");
}

/// The project name of another per-triangle painting attribute, for the
/// BBS names and PrusaSlicer's `slic3rpe:` ones.
pub(super) fn other_paint_name(local: &[u8]) -> Option<&'static str> {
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
    Ok(
        parse_model_stream(xml.as_bytes(), xml.len() as u64, CHUNK_BYTES, false)?
            .objects
            .len(),
    )
}
