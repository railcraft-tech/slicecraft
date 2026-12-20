//! OrcaSlicer, BambuStudio, and ElegooSlicer project 3MFs: which filament
//! each object and part prints with, the plate, and the filament slots in
//! the project settings.
//!
//! These slicers read `Metadata/model_settings.config` only when the model's
//! `Application` metadata starts with `BambuStudio-`, `OrcaSlicer-`, or
//! `ElegooSlicer-`, so a written project says `OrcaSlicer-` there.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::{json, Value};
use slicecraft_application::fdm::settings::{self, Config};
use slicecraft_domain::fdm::Filament;
use slicecraft_domain::geometry::Transform;
use slicecraft_domain::scene::PartKind;

use crate::mesh_file::{read_raw, write_package_with};
use crate::threemf::Compression;
use crate::threemf::{assign_ids, object_path, Layout, Package, Reuse};

pub const MODEL_SETTINGS: &str = "Metadata/model_settings.config";
pub const PROJECT_SETTINGS: &str = "Metadata/project_settings.config";
/// slicecraft's own record of the filament slots, for projects without
/// slicer settings. Slicers ignore it.
pub const SLICECRAFT: &str = "Metadata/slicecraft.json";
/// What `Application` says when no slicer is installed to ask. The slicers
/// refuse projects from a newer version than their own, so this is old.
pub const DEFAULT_APPLICATION: &str = "ElegooSlicer-1.0.0.0";

/// A project: the package, and what its settings say about filaments.
#[derive(Debug, Clone, Default)]
pub struct Project {
    pub package: Package,
    pub filaments: Vec<Filament>,
    pub printer_preset: Option<String>,
    pub process_preset: Option<String>,
    pub printer_model: Option<String>,
    /// What reading or writing could not keep, for the report.
    pub warnings: Vec<String>,
    /// Plate 1's own settings (bed type, print sequence, filament maps),
    /// as key and value, kept through a rewrite.
    pub plate_settings: Vec<(String, String)>,
}

/// What `model_settings.config` holds: object settings by id, child
/// elements slicecraft does not keep, and each plate's metadata.
type ModelSettings = (
    HashMap<u32, ObjectSettings>,
    Vec<String>,
    Vec<Vec<(String, String)>>,
);

/// Plate metadata slicecraft writes itself, or that names files it remakes.
const PLATE_OWN_KEYS: &[&str] = &[
    "plater_id",
    "plater_name",
    "locked",
    "thumbnail_file",
    "thumbnail_no_light_file",
    "top_file",
    "pick_file",
    "pattern_bbox_file",
    "gcode_file",
];

pub fn read(path: &Path) -> Result<Project> {
    finish(read_raw(path)?, path)
}

/// A project read without triangles ([`crate::threemf::read_light`]), to
/// measure it or to write it back with new transforms.
#[derive(Debug, Clone)]
pub struct Shallow {
    /// Meshes have their vertices only, and colour paint its distinct
    /// codes: write it only through [`write_reusing`].
    pub project: Project,
    /// Each part's triangle count, per object.
    pub counts: Vec<Vec<usize>>,
    /// The file's entries to copy as they are. `None` when its meshes are
    /// not where and as the writer puts them; then read it in full.
    pub reuse: Option<Reuse>,
}

/// Whether [`read_shallow`] may find meshes to copy in the 3MF at `path`,
/// judged from its zip directory alone: object files under `3D/Objects/`,
/// and every entry stored or deflated. A plain CAD 3MF, with its meshes in
/// the root model, is read in full at once instead of twice.
pub fn may_reuse(path: &Path) -> Result<bool> {
    let file =
        std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file))
        .with_context(|| format!("{}: not a 3MF: not a zip file", path.display()))?;
    let mut objects = false;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i)?;
        if !matches!(
            entry.compression(),
            zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
        ) {
            return Ok(false);
        }
        objects |= entry.name().starts_with("3D/Objects/") && entry.name().ends_with(".model");
    }
    Ok(objects)
}

/// Read a project without its triangles; see [`Shallow`].
pub fn read_shallow(path: &Path) -> Result<Shallow> {
    let file =
        std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let light = crate::threemf::read_light(
        std::io::BufReader::new(file),
        &[MODEL_SETTINGS, PROJECT_SETTINGS, SLICECRAFT],
    )
    .with_context(|| format!("in {}", path.display()))?;
    let objects = light.package.scene.objects.len();
    let meshes_in_place = light.root == crate::threemf::MODEL_PATH
        && assign_ids(&light.package.scene) == light.package.ids
        && light
            .files
            .iter()
            .enumerate()
            .all(|(i, files)| files.iter().all(|f| *f == object_path(i)));
    let reuse = meshes_in_place.then(|| {
        let mut entries: Vec<String> = (0..objects).map(object_path).collect();
        entries.extend(
            light
                .entries
                .iter()
                .filter(|e| {
                    !(e.ends_with('/')
                        || *e == "[Content_Types].xml"
                        || e.ends_with(".rels")
                        || e.starts_with("3D/") && e.ends_with(".model")
                        || stale(e)
                        || [MODEL_SETTINGS, PROJECT_SETTINGS, SLICECRAFT].contains(&e.as_str()))
                })
                .cloned(),
        );
        Reuse {
            source: path.to_path_buf(),
            entries,
        }
    });
    Ok(Shallow {
        project: finish(light.package, path)?,
        counts: light.counts,
        reuse,
    })
}

/// The project in `package`: the slicer's names, slots, part types, and
/// settings applied.
fn finish(mut package: Package, path: &Path) -> Result<Project> {
    let mut warnings = Vec::new();
    let mut plate_settings = Vec::new();
    if let Some(bytes) = package.attachment(MODEL_SETTINGS) {
        let (settings, dropped, plates) =
            parse_model_settings(bytes).context("Metadata/model_settings.config")?;
        apply_model_settings(&mut package, &settings);
        if plates.len() > 1 {
            warnings.push(format!(
                "{}: it has {} plates; slicecraft keeps one, so every object is on plate 1 and the other plates' settings are gone",
                path.display(),
                plates.len()
            ));
        }
        plate_settings = plates
            .into_iter()
            .next()
            .unwrap_or_default()
            .into_iter()
            .filter(|(k, _)| !PLATE_OWN_KEYS.contains(&k.as_str()))
            .collect();
        if !dropped.is_empty() {
            warnings.push(format!(
                "{}: slicecraft does not keep these per-object elements: {} (text or SVG emboss data, for example); the parts stay, their editing data is lost",
                path.display(),
                dropped.join(", ")
            ));
        }
    }
    let mut project = Project {
        package,
        warnings,
        plate_settings,
        ..Project::default()
    };
    if let Some(bytes) = project.package.attachment(PROJECT_SETTINGS) {
        let config: Value = serde_json::from_slice(bytes)
            .context("Metadata/project_settings.config is not JSON")?;
        read_project_settings(&mut project, &config);
    }
    if project.filaments.is_empty() {
        if let Some(bytes) = project.package.attachment(SLICECRAFT) {
            let record: Value =
                serde_json::from_slice(bytes).context("Metadata/slicecraft.json is not JSON")?;
            project.filaments =
                serde_json::from_value(record["filaments"].clone()).unwrap_or_default();
        }
    }
    Ok(project)
}

fn read_project_settings(project: &mut Project, config: &Value) {
    let empty = Config::new();
    let config = config.as_object().unwrap_or(&empty);
    project.filaments = settings::filaments_of(config);
    let text = |k: &str| config.get(k).and_then(Value::as_str).map(str::to_string);
    project.printer_preset = text("printer_settings_id");
    project.process_preset = text("print_settings_id");
    project.printer_model = text("printer_model");
}

#[derive(Debug, Default)]
struct ObjectSettings {
    name: Option<String>,
    extruder: Option<u32>,
    settings: Vec<(String, String)>,
    parts: HashMap<u32, PartSettings>,
}

#[derive(Debug, Default)]
struct PartSettings {
    name: Option<String>,
    extruder: Option<u32>,
    subtype: Option<String>,
    settings: Vec<(String, String)>,
}

/// Metadata slicecraft writes itself; everything else is kept as it was.
const OWN_KEYS: &[&str] = &[
    "name",
    "extruder",
    "matrix",
    "source_object_id",
    "source_volume_id",
];

/// Object and part settings, and the elements inside them slicecraft does
/// not keep (text and SVG emboss data), by name.
fn parse_model_settings(bytes: &[u8]) -> Result<ModelSettings> {
    let mut dropped = Vec::new();
    // Each plate's own metadata, outside its object instances.
    let mut plates: Vec<Vec<(String, String)>> = Vec::new();
    let mut in_instance = false;
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut objects = HashMap::new();
    let mut object: Option<(u32, ObjectSettings)> = None;
    let mut part: Option<(u32, PartSettings)> = None;
    let mut in_plate = false;
    loop {
        let event = reader.read_event_into(&mut buf)?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                let empty = matches!(event, Event::Empty(_));
                match e.local_name().as_ref() {
                    b"object" if !in_plate => {
                        let id = crate::threemf::xml_number(e, b"id")?.unwrap_or(0);
                        object = Some((id, ObjectSettings::default()));
                    }
                    b"part" => {
                        let id = crate::threemf::xml_number(e, b"id")?.unwrap_or(0);
                        let subtype = crate::threemf::xml_attr(e, b"subtype")?;
                        part = Some((
                            id,
                            PartSettings {
                                subtype,
                                ..PartSettings::default()
                            },
                        ));
                        if empty {
                            if let (Some((_, o)), Some((pid, p))) = (object.as_mut(), part.take()) {
                                o.parts.insert(pid, p);
                            }
                        }
                    }
                    b"plate" => {
                        in_plate = true;
                        plates.push(Vec::new());
                    }
                    b"model_instance" => in_instance = !empty,
                    b"metadata" if in_plate && !in_instance => {
                        let key = crate::threemf::xml_attr(e, b"key")?.unwrap_or_default();
                        let value = crate::threemf::xml_attr(e, b"value")?.unwrap_or_default();
                        if let Some(plate) = plates.last_mut() {
                            plate.push((key, value));
                        }
                    }
                    b"metadata" if !in_plate => {
                        let key = crate::threemf::xml_attr(e, b"key")?.unwrap_or_default();
                        let value = crate::threemf::xml_attr(e, b"value")?.unwrap_or_default();
                        let target = (part
                            .as_mut()
                            .map(|(_, p)| (&mut p.name, &mut p.extruder, &mut p.settings)))
                        .or_else(|| {
                            object
                                .as_mut()
                                .map(|(_, o)| (&mut o.name, &mut o.extruder, &mut o.settings))
                        });
                        if let Some((name, extruder, settings)) = target {
                            match key.as_str() {
                                "name" => *name = Some(value),
                                "extruder" => {
                                    *extruder = value.trim().parse().ok().filter(|&e: &u32| e > 0)
                                }
                                k if OWN_KEYS.contains(&k) => {}
                                _ => settings.push((key, value)),
                            }
                        }
                    }
                    b"mesh_stat" => {}
                    other if !in_plate && (object.is_some() || part.is_some()) => {
                        let name = String::from_utf8_lossy(other).into_owned();
                        if !dropped.contains(&name) {
                            dropped.push(name);
                        }
                    }
                    _ => {}
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"part" => {
                    if let (Some((_, o)), Some((pid, p))) = (object.as_mut(), part.take()) {
                        o.parts.insert(pid, p);
                    }
                }
                b"object" if !in_plate => {
                    if let Some((id, o)) = object.take() {
                        objects.insert(id, o);
                    }
                }
                b"plate" => in_plate = false,
                b"model_instance" => in_instance = false,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok((objects, dropped, plates))
}

fn apply_model_settings(package: &mut Package, settings: &HashMap<u32, ObjectSettings>) {
    for (object, ids) in package.scene.objects.iter_mut().zip(&package.ids) {
        let Some(s) = settings.get(&ids.object) else {
            continue;
        };
        if let Some(name) = &s.name {
            object.name.clone_from(name);
        }
        object.filament = s.extruder;
        object.settings.clone_from(&s.settings);
        for (part, pid) in object.parts.iter_mut().zip(&ids.parts) {
            let Some(p) = s.parts.get(pid) else { continue };
            if let Some(name) = &p.name {
                part.name.clone_from(name);
            }
            part.filament = p.extruder;
            part.settings.clone_from(&p.settings);
            if let Some(sub) = &p.subtype {
                part.kind = PartKind::of_orca(sub);
            }
        }
    }
}

/// Files a slicer made from the old geometry: sliced G-code and its
/// records, and pictures of the plate.
fn stale(name: &str) -> bool {
    let n = name.strip_prefix("Metadata/").unwrap_or("");
    n.starts_with("plate_")
        && (n.ends_with(".gcode")
            || n.ends_with(".md5")
            || n.ends_with(".json")
            || n.ends_with(".png"))
        || n.starts_with("plate_no_light_")
        || n.starts_with("top_")
        || n.starts_with("pick_")
        || n == "slice_info.config"
        || n == "_rels/model_settings.config.rels"
        || n == "filament_sequence.json"
        || n == "model_settings.config"
}

/// The 4x4 row-major column-vector matrix of a 3MF transform.
#[allow(clippy::needless_range_loop)]
fn matrix(t: &Transform) -> String {
    let m = &t.m;
    let mut out = String::new();
    for r in 0..3 {
        let _ = write!(
            out,
            "{} {} {} {} ",
            fmt(m[0][r]),
            fmt(m[1][r]),
            fmt(m[2][r]),
            fmt(m[3][r])
        );
    }
    out.push_str("0 0 0 1");
    out
}

fn fmt(v: f64) -> String {
    slicecraft_domain::geometry::format_number(v)
}

/// The slot an object prints with. The slicers ignore a single part's own
/// slot, so a one-part object takes its part's.
pub fn object_slot(object: &slicecraft_domain::scene::Object) -> u32 {
    object.slot()
}

fn model_settings(package: &Package, plate_settings: &[(String, String)]) -> String {
    let ids = assign_ids(&package.scene);
    let esc = |s: &str| quick_xml::escape::escape(s).into_owned();
    let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<config>\n");
    for (object, id) in package.scene.objects.iter().zip(&ids) {
        let _ = writeln!(x, "  <object id=\"{}\">", id.object);
        let _ = writeln!(
            x,
            "    <metadata key=\"name\" value=\"{}\"/>",
            esc(&object.name)
        );
        let _ = writeln!(
            x,
            "    <metadata key=\"extruder\" value=\"{}\"/>",
            object_slot(object)
        );
        for (key, value) in &object.settings {
            let _ = writeln!(
                x,
                "    <metadata key=\"{}\" value=\"{}\"/>",
                esc(key),
                esc(value)
            );
        }
        let several = object.parts.len() > 1;
        for (k, (part, pid)) in object.parts.iter().zip(&id.parts).enumerate() {
            let _ = writeln!(
                x,
                "    <part id=\"{pid}\" subtype=\"{}\">",
                part.kind.orca_name()
            );
            let _ = writeln!(
                x,
                "      <metadata key=\"name\" value=\"{}\"/>",
                esc(&part.name)
            );
            let _ = writeln!(
                x,
                "      <metadata key=\"matrix\" value=\"{}\"/>",
                matrix(&part.transform)
            );
            let _ = writeln!(x, "      <metadata key=\"source_object_id\" value=\"0\"/>");
            let _ = writeln!(
                x,
                "      <metadata key=\"source_volume_id\" value=\"{k}\"/>"
            );
            if let (true, Some(f)) = (several || part.kind != PartKind::Normal, part.filament) {
                let _ = writeln!(x, "      <metadata key=\"extruder\" value=\"{f}\"/>");
            }
            for (key, value) in &part.settings {
                let _ = writeln!(
                    x,
                    "      <metadata key=\"{}\" value=\"{}\"/>",
                    esc(key),
                    esc(value)
                );
            }
            x.push_str("      <mesh_stat edges_fixed=\"0\" degenerate_facets=\"0\" facets_removed=\"0\" facets_reversed=\"0\" backwards_edges=\"0\"/>\n    </part>\n");
        }
        x.push_str("  </object>\n");
    }
    x.push_str("  <plate>\n    <metadata key=\"plater_id\" value=\"1\"/>\n    <metadata key=\"plater_name\" value=\"\"/>\n    <metadata key=\"locked\" value=\"false\"/>\n");
    for (key, value) in plate_settings {
        let _ = writeln!(
            x,
            "    <metadata key=\"{}\" value=\"{}\"/>",
            esc(key),
            esc(value)
        );
    }
    if package.attachment("Metadata/plate_1.png").is_some() {
        x.push_str("    <metadata key=\"thumbnail_file\" value=\"Metadata/plate_1.png\"/>\n");
    }
    for (i, id) in ids.iter().enumerate() {
        let _ = writeln!(
            x,
            "    <model_instance>\n      <metadata key=\"object_id\" value=\"{}\"/>\n      <metadata key=\"instance_id\" value=\"0\"/>\n      <metadata key=\"identify_id\" value=\"{}\"/>\n    </model_instance>",
            id.object,
            100 + i
        );
    }
    x.push_str("  </plate>\n  <assemble>\n");
    for (object, id) in package.scene.objects.iter().zip(&ids) {
        let _ = writeln!(
            x,
            "   <assemble_item object_id=\"{}\" instance_id=\"0\" transform=\"{}\" offset=\"0 0 0\" />",
            id.object,
            object.transform.to_3mf()
        );
    }
    x.push_str("  </assemble>\n</config>\n");
    x
}

/// The project's slicer settings, when it has them.
pub fn config(project: &Project) -> Result<Option<Config>> {
    project
        .package
        .attachment(PROJECT_SETTINGS)
        .map(|bytes| {
            serde_json::from_slice(bytes)
                .context("Metadata/project_settings.config is not a JSON object")
        })
        .transpose()
}

/// Replace the project's slicer settings, and read its slots from them.
pub fn set_config(project: &mut Project, config: &Config) -> Result<()> {
    let text = serde_json::to_string_pretty(&Value::Object(config.clone()))?;
    project
        .package
        .set_attachment(PROJECT_SETTINGS, text.into_bytes());
    read_project_settings(project, &Value::Object(config.clone()));
    Ok(())
}

/// Write `project` as a project 3MF. `plate_png` is the plate picture the
/// slicer shows, large then small.
/// `application` is what the project says made it, for example
/// `ElegooSlicer-1.5.3.5`: the slicer that opens it must not be older.
pub fn write(
    project: &Project,
    path: &Path,
    plate_png: Option<(Vec<u8>, Vec<u8>)>,
    application: &str,
    compression: Compression,
) -> Result<()> {
    let package = prepare(project, plate_png, application)?;
    write_package_with(&package, Layout::Split, path, compression)
}

/// [`write`] for a [`Shallow`] project: its meshes and other files are
/// copied from `reuse` as they are, and no plate picture is drawn (the
/// slicer draws one when it saves).
pub fn write_reusing(
    project: &Project,
    path: &Path,
    application: &str,
    compression: Compression,
    reuse: &Reuse,
) -> Result<()> {
    let package = prepare(project, None, application)?;
    crate::mesh_file::write_reusing(&package, path, compression, reuse)
}

/// The package [`write`] writes: stale files dropped, slicer metadata
/// made, the application named.
fn prepare(
    project: &Project,
    plate_png: Option<(Vec<u8>, Vec<u8>)>,
    application: &str,
) -> Result<Package> {
    // A copy is cheap: meshes and paint are shared.
    let mut package = project.package.clone();
    package.attachments.retain(|(name, _)| !stale(name));
    if let Some((large, small)) = plate_png {
        package.set_attachment("Metadata/plate_1.png", large);
        package.set_attachment("Metadata/plate_1_small.png", small);
    }
    // With slicer settings the slots live there; without, in slicecraft's record.
    if project.filaments.is_empty() || package.attachment(PROJECT_SETTINGS).is_some() {
        package.remove_attachment(SLICECRAFT);
    } else {
        let record = json!({"filaments": project.filaments});
        package.set_attachment(SLICECRAFT, serde_json::to_vec_pretty(&record)?);
    }
    let settings = model_settings(&package, &project.plate_settings);
    package.set_attachment(MODEL_SETTINGS, settings.into_bytes());
    let scene = &mut package.scene;
    scene
        .metadata
        // An `OrcaSlicer` tag overrides the version check, so one kept from
        // a newer slicer would make the project unreadable.
        .retain(|(k, _)| {
            !matches!(
                k.as_str(),
                "Application" | "OrcaSlicer" | "BambuStudio:3mfVersion" | "slicecraft"
            )
        });
    scene
        .metadata
        .insert(0, ("Application".into(), application.into()));
    scene
        .metadata
        .insert(1, ("BambuStudio:3mfVersion".into(), "1".into()));
    scene
        .metadata
        .push(("slicecraft".into(), env!("CARGO_PKG_VERSION").into()));
    let [y, m, d, ..] = crate::bytes::now_utc();
    let today = format!("{y:04}-{m:02}-{d:02}");
    if scene.metadata("CreationDate").is_none_or(str::is_empty) {
        scene.set_metadata("CreationDate", today.clone());
    }
    scene.set_metadata("ModificationDate", today);
    Ok(package)
}

/// Copy the settings of a slicer-saved project into `project`: the project
/// config and any embedded user presets. The slots become the template's;
/// change them with [`settings::set_filaments`] and [`set_config`].
pub fn adopt_template(project: &mut Project, template: &Path) -> Result<()> {
    let t = read_raw(template).with_context(|| format!("template {}", template.display()))?;
    let mut found = false;
    for (name, bytes) in &t.attachments {
        let preset = name.starts_with("Metadata/")
            && name.ends_with(".config")
            && (name.contains("_settings_") || name == PROJECT_SETTINGS);
        if preset {
            project.package.set_attachment(name, bytes.clone());
            found |= name == PROJECT_SETTINGS;
        }
    }
    if !found {
        anyhow::bail!(
            "{} has no {PROJECT_SETTINGS}: save it from the slicer as a project",
            template.display()
        );
    }
    let config: Value = serde_json::from_slice(
        project
            .package
            .attachment(PROJECT_SETTINGS)
            .unwrap_or(b"{}"),
    )?;
    read_project_settings(project, &config);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::fdm::Color;
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::{Object, Part, PartKind, Scene};

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("slicecraft-orca-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn filaments_and_parts_survive_a_round_trip() {
        let mut body = Object::from_mesh("Body", Mesh::cuboid([0.0; 3], [20.0; 3]));
        body.filament = Some(2);
        body.settings.push(("enable_support".into(), "1".into()));
        body.parts.push(Part {
            name: "Logo".into(),
            mesh: Mesh::cuboid([5.0, 5.0, 20.0], [15.0, 15.0, 21.0]).into(),
            filament: Some(4),
            settings: vec![("source_file".into(), "logo.stl".into())],
            ..Part::default()
        });
        body.parts.push(Part {
            name: "Blocker".into(),
            mesh: Mesh::cuboid([0.0; 3], [2.0; 3]).into(),
            kind: PartKind::SupportBlocker,
            ..Part::default()
        });
        let start = json!({
            "printer_settings_id": "Elegoo Centauri Carbon 2 0.4 nozzle",
            "filament_settings_id": ["Elegoo PLA @ECC2"],
            "filament_colour": ["#FFFFFF"],
            "filament_type": ["PLA"],
            "nozzle_temperature": ["210"],
            "nozzle_diameter": ["0.4"],
            "flush_volumes_matrix": ["0"],
            "inherits_group": ["process", "filament", "printer"]
        });
        let mut package = Package {
            scene: Scene {
                objects: vec![body],
                ..Scene::default()
            },
            ..Package::default()
        };
        package.set_attachment(PROJECT_SETTINGS, serde_json::to_vec(&start).unwrap());
        package.set_attachment("Metadata/plate_1.gcode", b"G1".to_vec());
        package.set_attachment(
            MODEL_SETTINGS,
            br#"<config><plate><metadata key="plater_id" value="1"/><metadata key="filament_map_mode" value="Manual"/><model_instance><metadata key="object_id" value="9"/></model_instance></plate><plate><metadata key="plater_id" value="2"/></plate></config>"#.to_vec(),
        );
        let filaments: Vec<Filament> = ["#FFFFFF", "#000000", "#FF0000", "#0000FF"]
            .iter()
            .enumerate()
            .map(|(i, c)| Filament {
                slot: i as u32 + 1,
                material: "PLA".into(),
                color: Color::parse(c).unwrap(),
                preset: None,
            })
            .collect();
        let mut project = Project {
            package,
            plate_settings: vec![("filament_map_mode".into(), "Manual".into())],
            ..Project::default()
        };
        let mut cfg = config(&project).unwrap().unwrap();
        settings::set_filaments(&mut cfg, &filaments, &|_| None, &[]);
        set_config(&mut project, &cfg).unwrap();
        let path = temp("p.3mf");
        write(
            &project,
            &path,
            Some((vec![1], vec![2])),
            DEFAULT_APPLICATION,
            Compression::Normal,
        )
        .unwrap();
        let back = read(&path).unwrap();
        let o = &back.package.scene.objects[0];
        assert_eq!(o.name, "Body");
        assert_eq!(o.filament, Some(2));
        assert_eq!(o.parts[1].filament, Some(4));
        assert_eq!(o.parts[1].name, "Logo");
        assert_eq!(
            o.settings,
            vec![("enable_support".to_string(), "1".to_string())]
        );
        assert_eq!(o.parts[1].settings[0].1, "logo.stl");
        assert_eq!(o.parts[2].kind, PartKind::SupportBlocker);
        assert_eq!(
            back.plate_settings,
            vec![("filament_map_mode".to_string(), "Manual".to_string())]
        );
        assert_eq!(back.filaments.len(), 4);
        assert_eq!(back.filaments[2].color.hex(), "#FF0000");
        assert_eq!(
            back.printer_preset.as_deref(),
            Some("Elegoo Centauri Carbon 2 0.4 nozzle")
        );
        assert!(back.package.attachment("Metadata/plate_1.gcode").is_none());
        assert_eq!(
            back.package.scene.metadata("Application"),
            Some(DEFAULT_APPLICATION)
        );
        let cfg: Value =
            serde_json::from_slice(back.package.attachment(PROJECT_SETTINGS).unwrap()).unwrap();
        assert_eq!(cfg["nozzle_temperature"].as_array().unwrap().len(), 4);
        assert_eq!(cfg["nozzle_diameter"].as_array().unwrap().len(), 1);
        assert_eq!(cfg["flush_volumes_matrix"].as_array().unwrap().len(), 16);
        assert_eq!(cfg["inherits_group"].as_array().unwrap().len(), 6);
        assert_eq!(cfg["filament_settings_id"][3], "Elegoo PLA @ECC2");
        // Without slicer settings the slots come back from slicecraft's record.
        let mut bare = back.clone();
        bare.package.remove_attachment(PROJECT_SETTINGS);
        let path2 = temp("bare.3mf");
        write(
            &bare,
            &path2,
            None,
            DEFAULT_APPLICATION,
            Compression::Normal,
        )
        .unwrap();
        assert_eq!(read(&path2).unwrap().filaments[3].color.hex(), "#0000FF");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn matrices_are_row_major_with_translation_last() {
        let t = Transform::translation([1.0, 2.0, 3.0]);
        assert_eq!(matrix(&t), "1 0 0 1 0 1 0 2 0 0 1 3 0 0 0 1");
    }
}
