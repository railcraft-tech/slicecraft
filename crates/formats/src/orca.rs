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
use serde_json::{json, Map, Value};
use slicecraft_domain::fdm::{Color, Filament};
use slicecraft_domain::geometry::Transform;
use slicecraft_domain::scene::PartKind;

use crate::mesh_file::{read_package, write_package};
use crate::threemf::{assign_ids, Layout, Package};

pub const MODEL_SETTINGS: &str = "Metadata/model_settings.config";
pub const PROJECT_SETTINGS: &str = "Metadata/project_settings.config";
/// slicecraft's own record of the filament slots, for projects without
/// slicer settings. Slicers ignore it.
pub const SLICECRAFT: &str = "Metadata/slicecraft.json";
/// What `Application` says; any of the three prefixes turns project loading on.
pub const APPLICATION: &str = "OrcaSlicer-2.2.0";

/// A project: the package, and what its settings say about filaments.
#[derive(Debug, Clone, Default)]
pub struct Project {
    pub package: Package,
    pub filaments: Vec<Filament>,
    pub printer_preset: Option<String>,
    pub process_preset: Option<String>,
    pub printer_model: Option<String>,
}

pub fn read(path: &Path) -> Result<Project> {
    let mut package = read_package(path)?;
    if let Some(bytes) = package.attachment(MODEL_SETTINGS) {
        let settings = parse_model_settings(bytes).context("Metadata/model_settings.config")?;
        apply_model_settings(&mut package, &settings);
    }
    let mut project = Project {
        package,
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
    let strings = |key: &str| -> Vec<String> {
        match &config[key] {
            Value::Array(a) => a
                .iter()
                .map(|v| v.as_str().unwrap_or_default().to_string())
                .collect(),
            Value::String(s) => vec![s.clone()],
            _ => Vec::new(),
        }
    };
    let colours = strings("filament_colour");
    let types = strings("filament_type");
    let presets = strings("filament_settings_id");
    let n = colours.len().max(presets.len());
    project.filaments = (0..n)
        .map(|i| Filament {
            slot: i as u32 + 1,
            material: types.get(i).cloned().unwrap_or_else(|| "PLA".into()),
            color: colours
                .get(i)
                .and_then(|c| Color::parse(c).ok())
                .unwrap_or(Color([255, 255, 255])),
            preset: presets.get(i).cloned().filter(|p| !p.is_empty()),
        })
        .collect();
    project.printer_preset = config["printer_settings_id"].as_str().map(str::to_string);
    project.process_preset = config["print_settings_id"].as_str().map(str::to_string);
    project.printer_model = config["printer_model"].as_str().map(str::to_string);
}

#[derive(Debug, Default)]
struct ObjectSettings {
    name: Option<String>,
    extruder: Option<u32>,
    parts: HashMap<u32, PartSettings>,
}

#[derive(Debug, Default)]
struct PartSettings {
    name: Option<String>,
    extruder: Option<u32>,
    subtype: Option<String>,
}

fn parse_model_settings(bytes: &[u8]) -> Result<HashMap<u32, ObjectSettings>> {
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
                    b"plate" => in_plate = true,
                    b"metadata" if !in_plate => {
                        let key = crate::threemf::xml_attr(e, b"key")?.unwrap_or_default();
                        let value = crate::threemf::xml_attr(e, b"value")?.unwrap_or_default();
                        let target = (part.as_mut().map(|(_, p)| (&mut p.name, &mut p.extruder)))
                            .or_else(|| {
                                object.as_mut().map(|(_, o)| (&mut o.name, &mut o.extruder))
                            });
                        if let Some((name, extruder)) = target {
                            match key.as_str() {
                                "name" => *name = Some(value),
                                "extruder" => {
                                    *extruder = value.trim().parse().ok().filter(|&e: &u32| e > 0)
                                }
                                _ => {}
                            }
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
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(objects)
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
        for (part, pid) in object.parts.iter_mut().zip(&ids.parts) {
            let Some(p) = s.parts.get(pid) else { continue };
            if let Some(name) = &p.name {
                part.name.clone_from(name);
            }
            part.filament = p.extruder;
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

fn model_settings(package: &Package) -> String {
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
            object.filament.unwrap_or(1)
        );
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
            x.push_str("      <mesh_stat edges_fixed=\"0\" degenerate_facets=\"0\" facets_removed=\"0\" facets_reversed=\"0\" backwards_edges=\"0\"/>\n    </part>\n");
        }
        x.push_str("  </object>\n");
    }
    x.push_str("  <plate>\n    <metadata key=\"plater_id\" value=\"1\"/>\n    <metadata key=\"plater_name\" value=\"\"/>\n    <metadata key=\"locked\" value=\"false\"/>\n");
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

/// Per-filament settings that are not named `filament_*`.
const PER_FILAMENT: &[&str] = &[
    "nozzle_temperature",
    "nozzle_temperature_initial_layer",
    "nozzle_temperature_range_low",
    "nozzle_temperature_range_high",
    "hot_plate_temp",
    "hot_plate_temp_initial_layer",
    "textured_plate_temp",
    "textured_plate_temp_initial_layer",
    "cool_plate_temp",
    "cool_plate_temp_initial_layer",
    "eng_plate_temp",
    "eng_plate_temp_initial_layer",
    "supertack_plate_temp",
    "supertack_plate_temp_initial_layer",
    "textured_cool_plate_temp",
    "textured_cool_plate_temp_initial_layer",
    "chamber_temperatures",
    "fan_max_speed",
    "fan_min_speed",
    "fan_cooling_layer_time",
    "close_fan_the_first_x_layers",
    "full_fan_speed_layer",
    "overhang_fan_speed",
    "overhang_fan_threshold",
    "slow_down_layer_time",
    "slow_down_min_speed",
    "slow_down_for_layer_cooling",
    "temperature_vitrification",
    "required_nozzle_HRC",
    "pressure_advance",
    "enable_pressure_advance",
    "activate_air_filtration",
    "during_print_exhaust_fan_speed",
    "complete_print_exhaust_fan_speed",
    "additional_cooling_fan_speed",
    "default_filament_colour",
    "reduce_fan_stop_start_freq",
    "dont_slow_down_outer_wall",
    "enable_overhang_bridge_fan",
    "support_material_interface_fan_speed",
    "internal_bridge_fan_speed",
    "ironing_fan_speed",
    "idle_temperature",
];

/// Resize every per-filament list of `config` to `filaments` and write their
/// colours, types, and presets.
pub fn set_filaments(config: &mut Map<String, Value>, filaments: &[Filament]) {
    let n = filaments.len().max(1);
    let old = config
        .get("filament_settings_id")
        .and_then(Value::as_array)
        .map_or(1, Vec::len)
        .max(1);
    let keys: Vec<String> = config
        .keys()
        .filter(|k| {
            (k.starts_with("filament_") && k.as_str() != "filament_map_mode")
                || PER_FILAMENT.contains(&k.as_str())
        })
        .cloned()
        .collect();
    for key in keys {
        if let Some(Value::Array(values)) = config.get_mut(&key) {
            if values.is_empty() {
                continue;
            }
            let first = values[0].clone();
            values.resize(n, first);
        }
    }
    let strings = |f: &dyn Fn(&Filament) -> String| -> Value {
        Value::Array(filaments.iter().map(|x| json!(f(x))).collect())
    };
    let default_preset = config
        .get("filament_settings_id")
        .and_then(|v| v.get(0))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    config.insert("filament_colour".into(), strings(&|f| f.color.hex()));
    config.insert("filament_type".into(), strings(&|f| f.material.clone()));
    config.insert(
        "filament_settings_id".into(),
        strings(&|f| f.preset.clone().unwrap_or_else(|| default_preset.clone())),
    );
    // Purge volumes: keep the old matrix where it reaches, 280 mm³ elsewhere.
    let matrix: Vec<String> = config
        .get("flush_volumes_matrix")
        .and_then(Value::as_array)
        .map(|v| {
            v.iter()
                .map(|x| x.as_str().unwrap_or("280").to_string())
                .collect()
        })
        .unwrap_or_default();
    let mut flush = Vec::with_capacity(n * n);
    for r in 0..n {
        for c in 0..n {
            let kept = (r < old && c < old)
                .then(|| matrix.get(r * old + c).cloned())
                .flatten();
            flush.push(json!(kept.unwrap_or_else(|| if r == c {
                "0".into()
            } else {
                "280".into()
            })));
        }
    }
    config.insert("flush_volumes_matrix".into(), Value::Array(flush));
    config.insert(
        "flush_volumes_vector".into(),
        Value::Array(vec![json!("140"); n * 2]),
    );
    for key in ["different_settings_to_system", "inherits_group"] {
        if let Some(Value::Array(v)) = config.get_mut(key) {
            if v.len() >= 2 {
                let printer = v.pop().unwrap_or(json!(""));
                let filament = v.get(1).cloned().unwrap_or(json!(""));
                v.truncate(1);
                v.extend(std::iter::repeat_n(filament, n));
                v.push(printer);
            }
        }
    }
}

/// Write `project` as a project 3MF. `plate_png` is the plate picture the
/// slicer shows, large then small.
pub fn write(project: &Project, path: &Path, plate_png: Option<(Vec<u8>, Vec<u8>)>) -> Result<()> {
    let mut package = project.package.clone();
    package.attachments.retain(|(name, _)| !stale(name));
    if let Some((large, small)) = plate_png {
        package.set_attachment("Metadata/plate_1.png", large);
        package.set_attachment("Metadata/plate_1_small.png", small);
    }
    if let Some(bytes) = package.attachment(PROJECT_SETTINGS) {
        let mut config: Map<String, Value> = serde_json::from_slice(bytes)
            .context("Metadata/project_settings.config is not a JSON object")?;
        if !project.filaments.is_empty() {
            set_filaments(&mut config, &project.filaments);
        }
        let text = serde_json::to_string_pretty(&Value::Object(config))?;
        package.set_attachment(PROJECT_SETTINGS, text.into_bytes());
    }
    if project.filaments.is_empty() {
        package.remove_attachment(SLICECRAFT);
    } else {
        let record = json!({"filaments": project.filaments});
        package.set_attachment(SLICECRAFT, serde_json::to_vec_pretty(&record)?);
    }
    let settings = model_settings(&package);
    package.set_attachment(MODEL_SETTINGS, settings.into_bytes());
    let scene = &mut package.scene;
    scene
        .metadata
        .retain(|(k, _)| k != "Application" && k != "BambuStudio:3mfVersion" && k != "slicecraft");
    scene
        .metadata
        .insert(0, ("Application".into(), APPLICATION.into()));
    scene
        .metadata
        .insert(1, ("BambuStudio:3mfVersion".into(), "1".into()));
    scene
        .metadata
        .push(("slicecraft".into(), env!("CARGO_PKG_VERSION").into()));
    write_package(&package, Layout::Split, path)
}

/// Copy the settings of a slicer-saved project into `project`: the project
/// config and any embedded user presets.
pub fn adopt_template(project: &mut Project, template: &Path) -> Result<()> {
    let t = read_package(template).with_context(|| format!("template {}", template.display()))?;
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
    let keep = std::mem::take(&mut project.filaments);
    read_project_settings(project, &config);
    if !keep.is_empty() {
        project.filaments = keep;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::{Object, Part, Scene};

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("slicecraft-orca-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn filaments_and_parts_survive_a_round_trip() {
        let mut body = Object::from_mesh("Body", Mesh::cuboid([0.0; 3], [20.0; 3]));
        body.filament = Some(2);
        body.parts.push(Part {
            name: "Logo".into(),
            mesh: Mesh::cuboid([5.0, 5.0, 20.0], [15.0, 15.0, 21.0]),
            filament: Some(4),
            ..Part::default()
        });
        let config = json!({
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
        package.set_attachment(PROJECT_SETTINGS, serde_json::to_vec(&config).unwrap());
        package.set_attachment("Metadata/plate_1.gcode", b"G1".to_vec());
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
        let project = Project {
            package,
            filaments,
            ..Project::default()
        };
        let path = temp("p.3mf");
        write(&project, &path, Some((vec![1], vec![2]))).unwrap();
        let back = read(&path).unwrap();
        let o = &back.package.scene.objects[0];
        assert_eq!(o.name, "Body");
        assert_eq!(o.filament, Some(2));
        assert_eq!(o.parts[1].filament, Some(4));
        assert_eq!(o.parts[1].name, "Logo");
        assert_eq!(back.filaments.len(), 4);
        assert_eq!(back.filaments[2].color.hex(), "#FF0000");
        assert_eq!(
            back.printer_preset.as_deref(),
            Some("Elegoo Centauri Carbon 2 0.4 nozzle")
        );
        assert!(back.package.attachment("Metadata/plate_1.gcode").is_none());
        assert_eq!(
            back.package.scene.metadata("Application"),
            Some(APPLICATION)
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
        write(&bare, &path2, None).unwrap();
        assert_eq!(read(&path2).unwrap().filaments[3].color.hex(), "#0000FF");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn matrices_are_row_major_with_translation_last() {
        let t = Transform::translation([1.0, 2.0, 3.0]);
        assert_eq!(matrix(&t), "1 0 0 1 0 1 0 2 0 0 1 3 0 0 0 1");
    }
}
