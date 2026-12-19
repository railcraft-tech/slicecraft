//! `fdm project`, `fdm settings`, `fdm info`, `fdm assign`, `fdm edit`,
//! `fdm paint`, `fdm slice`, `fdm thumbnail`.

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use clap::Args;
use serde::{Deserialize, Serialize};
use slicecraft_application::fdm::check::{self, NamedKeepout};
use slicecraft_application::fdm::edit::{self as edits, Edit};
use slicecraft_application::fdm::settings::{self, Config, Setting, SettingDiff};
use slicecraft_application::fdm::spec::{self, ObjectSpec, PartSpec};
use slicecraft_application::fdm::{self as usecase, Facing, PaintReport, Selection};
use slicecraft_application::ports::{FdmSlicer, MeshFiles, PresetKind};
use slicecraft_domain::fdm::gcode::GcodeSummary;
use slicecraft_domain::fdm::paint::PaintTree;
use slicecraft_domain::fdm::{Color, Filament};
use slicecraft_domain::printer::{self, FdmMachine, Printer};
use slicecraft_domain::scene::{Object, ObjectInfo, Part, PartKind, Scene};
use slicecraft_formats::mesh_file::{MeshFileStore, MeshFormat};
use slicecraft_formats::orca::{self, Project};
use slicecraft_orca::OrcaSlicer;
use slicecraft_render::{preview_png, SoftwareRenderer};

use super::args::OutputFormat;
use super::load_config;
use super::output::{place, refuse_overwrite, written, Outcome, ScratchDir};

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectArgs {
    /// Objects: FILE[@SLOT][:TYPE], or NAME=PART + PART ... for one object made of parts.
    #[serde(default)]
    pub input: Vec<String>,
    /// The same as structured objects, as JSON: {"name": "Lid", "parts": [{"file": "lid.stl", "slot": 1}, ...]}.
    #[arg(long = "object", value_name = "JSON", value_parser = parse_object_json)]
    #[serde(default)]
    pub objects: Vec<ObjectSpec>,
    /// The project .3mf.
    #[arg(short, long)]
    pub output: PathBuf,
    /// Printer id. Defaults to fdm.printer in slicecraft.yaml, then centauri-carbon-2.
    #[arg(long)]
    pub printer: Option<String>,
    /// Nozzle diameter, mm: 0.2, 0.4, 0.6, or 0.8. Picks the stock printer and process presets.
    #[arg(long)]
    pub nozzle: Option<f64>,
    /// A process preset name, for example "0.12mm Fine @Elegoo CC2 0.4 nozzle".
    #[arg(long)]
    pub process: Option<String>,
    /// Slots as MATERIAL:COLOR[:PRESET], in slot order.
    #[arg(long, num_args = 1..)]
    #[serde(default)]
    pub filament: Vec<String>,
    /// A project 3MF saved by the slicer, whose settings are copied.
    #[arg(long)]
    pub template: Option<PathBuf>,
    /// Arrange objects on the bed. Defaults to true.
    #[arg(long)]
    pub arrange: Option<bool>,
    /// Gap between arranged objects, mm. Defaults to 5.
    #[arg(long)]
    pub spacing: Option<f64>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

fn parse_object_json(text: &str) -> Result<ObjectSpec, String> {
    serde_json::from_str(text).map_err(|e| format!("object JSON: {e}"))
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsArgs {
    /// A .3mf project.
    pub input: PathBuf,
    /// The new .3mf.
    #[arg(short, long)]
    pub output: PathBuf,
    /// A project 3MF saved by the slicer, whose settings are copied.
    #[arg(long)]
    pub template: Option<PathBuf>,
    /// Nozzle diameter, mm, for stock presets.
    #[arg(long)]
    pub nozzle: Option<f64>,
    /// A process preset name.
    #[arg(long)]
    pub process: Option<String>,
    /// Slots as MATERIAL:COLOR[:PRESET], in slot order.
    #[arg(long, num_args = 1..)]
    #[serde(default)]
    pub filament: Vec<String>,
    /// Project settings as KEY=VALUE, applied last; a list setting takes comma-separated values.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    #[serde(default)]
    pub set: Vec<String>,
    /// Settings to carry over from the project's current settings, for example enable_support.
    #[arg(long, num_args = 1..)]
    #[serde(default)]
    pub keep: Vec<String>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InfoArgs {
    /// A .3mf project.
    pub input: PathBuf,
    /// Another project whose settings to compare with.
    #[arg(long)]
    pub diff: Option<PathBuf>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssignArgs {
    /// A .3mf project.
    pub input: PathBuf,
    /// The new .3mf.
    #[arg(short, long)]
    pub output: PathBuf,
    /// OBJECT=SLOT or OBJECT/PART=SLOT, by index or name.
    #[arg(required = true)]
    pub assign: Vec<String>,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditArgs {
    /// A .3mf project.
    pub input: PathBuf,
    /// The new .3mf.
    #[arg(short, long)]
    pub output: PathBuf,
    /// TARGET=NAME: rename an object or a part.
    #[arg(long)]
    #[serde(default)]
    pub rename: Vec<String>,
    /// OBJECT/PART=TYPE: normal, modifier, support_blocker, support_enforcer, negative.
    #[arg(long = "type")]
    #[serde(default, rename = "type")]
    pub kind: Vec<String>,
    /// TARGET:KEY=VALUE: a per-object or per-part setting; an empty value removes it.
    #[arg(long)]
    #[serde(default)]
    pub set: Vec<String>,
    /// OBJECT+=FILE[@SLOT][:TYPE]: add the meshes of a file as parts.
    #[arg(long)]
    #[serde(default)]
    pub add: Vec<String>,
    /// Coordinates of added files: object (the object's own source file, the default) or plate.
    #[arg(long)]
    pub frame: Option<String>,
    /// TARGET: remove an object or a part.
    #[arg(long)]
    #[serde(default)]
    pub remove: Vec<String>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaintArgs {
    /// A .3mf project.
    pub input: PathBuf,
    /// The new .3mf.
    #[arg(short, long)]
    pub output: PathBuf,
    /// Object index or name. Defaults to every object.
    #[arg(long)]
    pub object: Option<String>,
    /// Filament slot, 1-based.
    #[arg(long)]
    pub slot: u32,
    /// Height band FROM-TO in plate millimetres.
    #[arg(long)]
    pub z: Option<String>,
    /// X0,Y0,Z0,X1,Y1,Z1 in plate millimetres.
    #[arg(long = "box")]
    #[serde(rename = "box")]
    pub boxed: Option<String>,
    /// up, down, side, or any.
    #[arg(long)]
    pub facing: Option<String>,
    /// Split edge triangles down to this many mm; defaults to a quarter of the band.
    #[arg(long)]
    pub subdivide: Option<f64>,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliceArgs {
    /// A .3mf project with slicer settings.
    pub input: PathBuf,
    /// The G-code file. Defaults to the project's name with .gcode.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// Seconds before the slicer is stopped. Defaults to 600.
    #[arg(long)]
    pub timeout: Option<u64>,
    /// Add the 144 x 144 thumbnail the printer shows. Defaults to true.
    #[arg(long)]
    pub thumbnail: Option<bool>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThumbnailArgs {
    /// The .gcode file to change in place.
    pub gcode: PathBuf,
    /// STL or 3MF to render.
    #[arg(long)]
    pub model: PathBuf,
    /// Square side in pixels. Defaults to 144.
    #[arg(long)]
    pub size: Option<u32>,
}

/// The installed slicer, found once per process.
/// Which keys the installed slicer keeps per process (allowed per object)
/// and per printer or filament, from its stock CC2 presets.
fn key_scope() -> Result<Option<edits::KeyScope>> {
    let Some(slicer) = slicer()? else {
        return Ok(None);
    };
    let machine = match printer::find(printer::DEFAULT_FDM)
        .map_err(anyhow::Error::msg)?
        .fdm()
    {
        Some(m) => m.clone(),
        None => return Ok(None),
    };
    let nozzle = machine.nozzle(None).map_err(anyhow::Error::msg)?;
    let keys = |kind, name: &str| -> Vec<String> {
        slicer
            .preset(kind, name)
            .ok()
            .flatten()
            .map(|p| p.keys().cloned().collect())
            .unwrap_or_default()
    };
    let mut plate = keys(PresetKind::Machine, nozzle.printer_preset);
    plate.extend(keys(PresetKind::Filament, machine.slicer_filament));
    Ok(Some(edits::KeyScope {
        process: keys(PresetKind::Process, nozzle.process_preset),
        plate,
    }))
}

pub(crate) fn slicer() -> Result<Option<&'static OrcaSlicer>> {
    static SLICER: OnceLock<Result<Option<OrcaSlicer>, String>> = OnceLock::new();
    match SLICER.get_or_init(|| OrcaSlicer::find().map_err(|e| format!("{e:#}"))) {
        Ok(s) => Ok(s.as_ref()),
        Err(e) => Err(anyhow!("{e}")),
    }
}

fn fdm_printer(id: Option<&str>, config_id: Option<&str>) -> Result<(Printer, FdmMachine)> {
    let id = id.or(config_id).unwrap_or(printer::DEFAULT_FDM);
    let p = printer::find(id).map_err(anyhow::Error::msg)?;
    let m = p
        .fdm()
        .cloned()
        .with_context(|| format!("{id} is not an FDM printer"))?;
    Ok((p, m))
}

/// `MATERIAL:COLOR[:PRESET]`.
fn parse_filament(slot: u32, text: &str) -> Result<Filament> {
    let mut parts = text.splitn(3, ':');
    let material = parts.next().unwrap_or_default().trim();
    let color = parts.next().with_context(|| {
        format!("filament '{text}' is not MATERIAL:COLOR[:PRESET], for example PLA:#FFFFFF")
    })?;
    let preset = parts.next().map(str::trim).filter(|p| !p.is_empty());
    if material.is_empty() {
        bail!("filament '{text}' names no material");
    }
    Ok(Filament {
        slot,
        material: material.to_ascii_uppercase(),
        color: Color::parse(color).map_err(anyhow::Error::msg)?,
        preset: preset.map(str::to_string),
    })
}

fn parse_filaments(texts: &[String]) -> Result<Vec<Filament>> {
    texts
        .iter()
        .enumerate()
        .map(|(i, f)| parse_filament(i as u32 + 1, f))
        .collect()
}

/// The plate picture the slicer shows, coloured by filament.
fn plate_pictures(project: &Project) -> Result<(Vec<u8>, Vec<u8>)> {
    let (mesh, colors) = usecase::colored_mesh(&project.package.scene, &project.filaments);
    let r = SoftwareRenderer {
        background: [58, 62, 70],
        ..SoftwareRenderer::default()
    };
    let large = slicecraft_render::render_colored(&mesh, &colors, 512, 512, &r);
    let small = slicecraft_render::render_colored(&mesh, &colors, 128, 128, &r);
    Ok((preview_png(&large)?, preview_png(&small)?))
}

/// One part, as the reports list it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct PartReport {
    /// Index in its object, from 0.
    pub index: usize,
    /// The part's name.
    pub name: String,
    /// What the part is for; only `normal` parts print.
    #[serde(rename = "type")]
    pub kind: PartKind,
    /// The slot it prints with, as the slicer resolves it.
    pub slot: u32,
    /// Per-part setting overrides.
    pub settings: Vec<Setting>,
}

/// One object, as the reports list it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ObjectReport {
    #[serde(flatten)]
    pub info: ObjectInfo,
    /// The slot the object prints with.
    pub slot: u32,
    /// Per-object setting overrides.
    pub settings: Vec<Setting>,
    /// Its parts.
    pub part_list: Vec<PartReport>,
}

/// A project 3MF as the FDM tools report it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ProjectReport {
    /// The slicer's printer preset, when the project has slicer settings.
    pub printer: Option<String>,
    /// The slicer's process preset.
    pub process: Option<String>,
    /// Where the settings came from, for reports that change them.
    pub settings_source: Option<String>,
    /// The settings people check before printing.
    pub key_settings: Vec<Setting>,
    /// The filament slots, 1-based.
    pub filaments: Vec<Filament>,
    /// Each object with its parts and slots.
    pub objects: Vec<ObjectReport>,
    /// Painted triangles per slot, as `[slot, triangles]`.
    pub painted: Vec<(u32, usize)>,
    /// Whether the project carries `Metadata/project_settings.config`.
    pub has_settings: bool,
    /// Problems to look at before slicing.
    pub warnings: Vec<String>,
    /// Settings that differ from the project given as `diff`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<Vec<SettingDiff>>,
}

/// Keys the slicer records about a part's origin, not settings.
fn is_record(key: &str) -> bool {
    key.starts_with("source_")
}

fn shown(settings: &[(String, String)]) -> Vec<Setting> {
    settings
        .iter()
        .filter(|(k, _)| !is_record(k))
        .map(|(k, v)| Setting {
            key: k.clone(),
            value: v.clone(),
        })
        .collect()
}

fn keepouts(config: Option<&Config>, scene: &Scene) -> Vec<NamedKeepout> {
    check::cc2_keepouts(config, check::slots_used(scene))
}

/// Keep the prime tower on free bed; the slicer refuses a plate whose tower
/// leaves the bed, and only its GUI moves it by itself.
fn fit_tower(project: &mut Project, machine: &FdmMachine) -> Result<Option<String>> {
    let Some(mut config) = orca::config(project)? else {
        return Ok(None);
    };
    let fixed: Vec<[f64; 4]> = check::cc2_keepouts(None, 0)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    let moved = check::fit_prime_tower(&project.package.scene, machine.volume, &fixed, &mut config);
    if moved.is_some() {
        orca::set_config(project, &config)?;
    }
    Ok(moved)
}

fn report(project: &Project, machine: &FdmMachine, extra: Vec<String>) -> Result<ProjectReport> {
    let scene = &project.package.scene;
    let config = orca::config(project)?;
    let mut painted: Vec<(u32, usize)> = Vec::new();
    for part in scene.objects.iter().flat_map(|o| &o.parts) {
        for (_, code) in &part.paint {
            let mut states = Vec::new();
            if let Ok(tree) = PaintTree::decode(code) {
                tree.states(&mut states);
            }
            for s in states.into_iter().filter(|s| *s > 0) {
                match painted.iter_mut().find(|(k, _)| *k == s) {
                    Some(slot) => slot.1 += 1,
                    None => painted.push((s, 1)),
                }
            }
        }
    }
    painted.sort();
    let slots = (!project.filaments.is_empty()).then_some(project.filaments.len());
    let mut warnings = project.warnings.clone();
    warnings.extend(extra);
    warnings.extend(check::warnings(
        scene,
        machine.volume,
        &keepouts(config.as_ref(), scene),
        slots,
    ));
    Ok(ProjectReport {
        printer: project.printer_preset.clone(),
        process: project.process_preset.clone(),
        settings_source: None,
        key_settings: config
            .as_ref()
            .map(settings::key_settings)
            .unwrap_or_default(),
        filaments: project.filaments.clone(),
        objects: scene
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| ObjectReport {
                info: o.info(i),
                slot: o.slot(),
                settings: shown(&o.settings),
                part_list: o
                    .parts
                    .iter()
                    .enumerate()
                    .map(|(k, p)| PartReport {
                        index: k,
                        name: p.name.clone(),
                        kind: p.kind,
                        slot: o.part_slot(k),
                        settings: shown(&p.settings),
                    })
                    .collect(),
            })
            .collect(),
        painted,
        has_settings: config.is_some(),
        warnings,
        diff: None,
    })
}

/// A coordinate for printing: a rounding hair below zero shows as 0.
fn mm(v: f64) -> f64 {
    if v.abs() < 0.005 {
        0.0
    } else {
        v
    }
}

fn report_text(r: &ProjectReport) -> String {
    let mut out = String::new();
    if let Some(source) = &r.settings_source {
        out.push_str(&format!("settings: {source}\n"));
    }
    if !r.has_settings {
        out.push_str("no slicer settings: open it with the printer and filaments chosen in the slicer, or give it settings with fdm_settings\n");
    }
    for s in &r.key_settings {
        out.push_str(&format!("  {} = {}\n", s.key, s.value));
    }
    for f in &r.filaments {
        out.push_str(&format!(
            "slot {}: {} {}{}\n",
            f.slot,
            f.material,
            f.color.hex(),
            f.preset
                .as_ref()
                .map_or(String::new(), |p| format!(" ({p})"))
        ));
    }
    for o in &r.objects {
        let i = &o.info;
        out.push_str(&format!(
            "[{}] {}: {:.1} x {:.1} x {:.1} mm at X {:.1} Y {:.1} Z {:.1}, slot {}{}\n",
            i.index,
            i.name,
            i.size[0],
            i.size[1],
            i.size[2],
            mm(i.bounds.min[0]),
            mm(i.bounds.min[1]),
            mm(i.bounds.min[2]),
            o.slot,
            if i.painted_triangles > 0 {
                format!(", {} painted triangles", i.painted_triangles)
            } else {
                String::new()
            }
        ));
        for s in &o.settings {
            out.push_str(&format!("    {} = {}\n", s.key, s.value));
        }
        if o.part_list.len() > 1 || o.part_list.iter().any(|p| p.kind != PartKind::Normal) {
            for p in &o.part_list {
                out.push_str(&format!(
                    "    [{}/{}] {} ({}), slot {}\n",
                    i.index,
                    p.index,
                    p.name,
                    p.kind.orca_name(),
                    p.slot
                ));
                for s in &p.settings {
                    out.push_str(&format!("        {} = {}\n", s.key, s.value));
                }
            }
        }
    }
    for (slot, n) in &r.painted {
        out.push_str(&format!("paint: {n} triangle(s) use slot {slot}\n"));
    }
    if let Some(diff) = &r.diff {
        let both: Vec<&SettingDiff> = diff
            .iter()
            .filter(|d| d.this.is_some() && d.other.is_some())
            .collect();
        out.push_str(&format!(
            "{} setting(s) differ from the other project:\n",
            both.len()
        ));
        for d in &both {
            out.push_str(&format!(
                "  {}: {} | other: {}\n",
                d.key,
                d.this.as_deref().unwrap_or_default(),
                d.other.as_deref().unwrap_or_default()
            ));
        }
        let only_this = diff.iter().filter(|d| d.other.is_none()).count();
        let only_other = diff.iter().filter(|d| d.this.is_none()).count();
        if only_this + only_other > 0 {
            out.push_str(&format!(
                "  and {only_this} key(s) only in this project, {only_other} only in the other: the slicer uses its default where one is missing (format json lists them)\n"
            ));
        }
    }
    for w in &r.warnings {
        out.push_str(&format!("warning: {w}\n"));
    }
    out
}

fn deliver(r: &ProjectReport, json: bool, notes: &str) -> Result<Outcome> {
    let outcome = if json {
        Outcome::serialized(r)?
    } else {
        Outcome::data(serde_json::to_value(r)?, report_text(r))
    };
    Ok(outcome.after(notes))
}

/// Read the parts a part spec names, in plate coordinates.
fn read_parts(cwd: &Path, spec: &PartSpec) -> Result<Vec<Part>> {
    let path = place(cwd, Path::new(&spec.file));
    let kind = spec.part_kind().map_err(anyhow::Error::msg)?;
    let stem = path
        .file_name()
        .map_or_else(|| spec.file.clone(), |s| s.to_string_lossy().into_owned());
    let mut parts = Vec::new();
    match MeshFormat::of_path(&path)? {
        MeshFormat::Stl => {
            let scene = MeshFileStore.read(&path)?;
            for o in scene.objects {
                for mut p in o.parts {
                    p.transform = p.transform.then(&o.transform);
                    p.name.clone_from(&stem);
                    p.settings.push(("source_file".into(), stem.clone()));
                    parts.push(p);
                }
            }
        }
        MeshFormat::ThreeMf => {
            let project = orca::read(&path)?;
            for o in project.package.scene.objects {
                let several = o.parts.len() > 1;
                let object_slot = o.slot();
                for (k, mut p) in o.parts.clone().into_iter().enumerate() {
                    p.transform = p.transform.then(&o.transform);
                    p.filament = Some(if several { o.part_slot(k) } else { object_slot });
                    parts.push(p);
                }
            }
        }
    }
    for p in &mut parts {
        if let Some(slot) = spec.slot {
            p.filament = Some(slot);
        }
        if let Some(kind) = kind {
            p.kind = kind;
        }
        if let Some(name) = &spec.name {
            p.name.clone_from(name);
        }
    }
    if parts.is_empty() || parts.iter().any(|p| p.mesh.is_empty()) {
        bail!("{} has a part with no triangles", path.display());
    }
    Ok(parts)
}

/// Slicer files in an input 3MF that refer to its objects by number and
/// are not carried into a new project.
const NOT_CARRIED: &[&str] = &[
    "Metadata/layer_config_ranges.xml",
    "Metadata/cut_information.xml",
    "Metadata/custom_gcode_per_layer.xml",
    "Metadata/layer_heights_profile.txt",
    "Metadata/brim_ear_points.txt",
];

/// What building a scene from specs found besides the objects.
#[derive(Default)]
struct Built {
    scene: Scene,
    warnings: Vec<String>,
    /// Input projects that carry slicer settings.
    configs: Vec<(PathBuf, Project)>,
}

fn build_scene(cwd: &Path, specs: &[ObjectSpec], max_slot: u32) -> Result<Built> {
    let mut built = Built::default();
    for spec in specs {
        for p in &spec.parts {
            if let Some(s) = p.slot {
                if s == 0 || s > max_slot {
                    bail!("{}: slot {s} is outside 1..{max_slot}", p.file);
                }
            }
        }
        let first = &spec.parts[0];
        let path = place(cwd, Path::new(&first.file));
        let is_3mf = MeshFormat::of_path(&path)? == MeshFormat::ThreeMf;
        if spec.is_plain_file() && is_3mf {
            // A project keeps its objects, parts, slots, types, and settings.
            let project = orca::read(&path)?;
            built.warnings.extend(project.warnings.iter().cloned());
            for name in NOT_CARRIED {
                if project.package.attachment(name).is_some() {
                    built.warnings.push(format!(
                        "{}: {name} is not carried over; redo layer ranges, cuts, or per-layer G-code in the slicer",
                        path.display()
                    ));
                }
            }
            for mut o in project.package.scene.objects.clone() {
                if let Some(slot) = first.slot {
                    o.filament = Some(slot);
                    if o.parts.len() == 1 {
                        o.parts[0].filament = Some(slot);
                    }
                }
                built.scene.objects.push(o);
            }
            if project.package.attachment(orca::PROJECT_SETTINGS).is_some() {
                built.configs.push((path, project));
            }
            continue;
        }
        let mut parts = Vec::new();
        for p in &spec.parts {
            parts.extend(read_parts(cwd, p)?);
        }
        let name = spec.name.clone().unwrap_or_else(|| {
            Path::new(&first.file)
                .file_stem()
                .map_or_else(|| "Object".into(), |s| s.to_string_lossy().into_owned())
        });
        let slot = parts
            .iter()
            .find(|p| p.kind.is_solid())
            .and_then(|p| p.filament)
            .or(first.slot);
        built.scene.objects.push(Object {
            name,
            parts,
            filament: slot,
            ..Object::default()
        });
    }
    Ok(built)
}

/// The part of the printer's stock filament preset names after `@`, such as
/// `@ECC2`, which its filament presets share.
fn filament_suffix(machine: &FdmMachine) -> String {
    machine
        .slicer_filament
        .rsplit_once('@')
        .map_or(String::new(), |(_, s)| format!("@{s}"))
}

/// The filament preset for a slot with no preset named: the stock one for
/// its material on this printer.
fn stock_filament(slicer: &dyn FdmSlicer, machine: &FdmMachine, material: &str) -> Option<String> {
    let suffix = machine
        .slicer_filament
        .rsplit_once('@')
        .map_or(String::new(), |(_, s)| format!("@{s}"));
    let wanted = format!("Elegoo {material} {suffix}");
    if slicer
        .preset(PresetKind::Filament, &wanted)
        .ok()
        .flatten()
        .is_some()
    {
        return Some(wanted);
    }
    slicer
        .presets(PresetKind::Filament, &suffix)
        .into_iter()
        .find(|n| {
            n.to_ascii_uppercase()
                .contains(&format!(" {} ", material.to_ascii_uppercase()))
        })
}

/// Where a project's settings come from, and what that changed.
struct SettingsChoice<'a> {
    template: Option<&'a Path>,
    nozzle: Option<f64>,
    process: Option<&'a str>,
    filaments: Vec<Filament>,
    /// The caller named the filaments, so a preset it names must exist.
    filaments_given: bool,
}

/// Give `project` slicer settings: from a template, from stock presets, or
/// keep its own; then put the filaments on. Returns the source and warnings.
fn apply_settings(
    project: &mut Project,
    machine: &FdmMachine,
    choice: SettingsChoice<'_>,
    keep_own: bool,
) -> Result<(String, Vec<String>)> {
    let mut warnings = Vec::new();
    let slicer = slicer()?;
    let lookup = |name: &str| -> Option<Config> {
        slicer.and_then(|s| s.preset(PresetKind::Filament, name).ok().flatten())
    };
    // Per-filament keys as the installed slicer's own filament preset has them.
    let known: Vec<String> = lookup(machine.slicer_filament)
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default();
    let source;
    if let Some(template) = choice.template {
        orca::adopt_template(project, template)?;
        source = format!("from the template {}", template.display());
        let config = orca::config(project)?.unwrap_or_default();
        if let Some(n) = choice.nozzle {
            let has = settings::text(
                config
                    .get("nozzle_diameter")
                    .unwrap_or(&serde_json::Value::Null),
            );
            if has.parse::<f64>().is_ok_and(|d| (d - n).abs() > 1e-6) {
                bail!("the template is for a {has} mm nozzle, not {n} mm: drop nozzle, or use a template saved for {n} mm");
            }
        }
        if choice.process.is_some() {
            bail!("process and template both choose the process: give one");
        }
    } else if keep_own
        && choice.nozzle.is_none()
        && choice.process.is_none()
        && orca::config(project)?.is_some()
    {
        source = "kept from the input project".into();
    } else {
        let Some(slicer) = slicer else {
            project.package.remove_attachment(orca::PROJECT_SETTINGS);
            warnings.push(
                "no ElegooSlicer or OrcaSlicer is installed (or SLICECRAFT_SLICER set), so the project has no settings: give a template, or open it with the printer and filaments chosen".into(),
            );
            project.filaments = pad(choice.filaments, highest_slot(&project.package.scene));
            return Ok(("none".into(), warnings));
        };
        let nozzle = machine.nozzle(choice.nozzle).map_err(anyhow::Error::msg)?;
        let process_name = choice.process.unwrap_or(nozzle.process_preset);
        let machine_preset = slicer
            .preset(PresetKind::Machine, nozzle.printer_preset)?
            .with_context(|| {
                format!(
                    "the slicer has no printer preset '{}'",
                    nozzle.printer_preset
                )
            })?;
        let process = slicer
            .preset(PresetKind::Process, process_name)?
            .with_context(|| {
                // Only this printer's presets for this nozzle, closest first.
                let suffix = nozzle
                    .process_preset
                    .rsplit_once('@')
                    .map_or(String::new(), |(_, s)| format!("@{s}"));
                let near = usecase::closest(process_name, &slicer.presets(PresetKind::Process, &suffix), 10);
                match near.first() {
                    Some(best) => format!(
                        "the slicer has no process preset '{process_name}'. Did you mean '{best}'? For {}: {}",
                        nozzle.printer_preset,
                        near.join("; ")
                    ),
                    None => format!("the slicer has no process preset '{process_name}', and none for {}", nozzle.printer_preset),
                }
            })?;
        let compatible = process
            .get("compatible_printers")
            .and_then(|v| v.as_array())
            .is_none_or(|a| {
                a.is_empty() || a.iter().any(|p| p.as_str() == Some(nozzle.printer_preset))
            });
        if !compatible {
            warnings.push(format!(
                "the process '{process_name}' does not list '{}' as compatible; the slicer may switch it",
                nozzle.printer_preset
            ));
        }
        let wanted = pad(
            choice.filaments.clone(),
            highest_slot(&project.package.scene),
        );
        let mut filaments = Vec::with_capacity(wanted.len());
        for f in wanted {
            let stock = |warnings: &mut Vec<String>| {
                stock_filament(slicer, machine, &f.material).unwrap_or_else(|| {
                    warnings.push(format!(
                        "slot {}: no stock {} preset for this printer; using {}",
                        f.slot, f.material, machine.slicer_filament
                    ));
                    machine.slicer_filament.to_string()
                })
            };
            let mut name = match &f.preset {
                Some(p) => p.clone(),
                None => stock(&mut warnings),
            };
            if slicer.preset(PresetKind::Filament, &name)?.is_none() {
                if choice.filaments_given {
                    let near = usecase::closest(
                        &name,
                        &slicer.presets(PresetKind::Filament, &filament_suffix(machine)),
                        5,
                    );
                    bail!(
                        "slot {}: the slicer has no filament preset '{name}'{}",
                        f.slot,
                        near.first().map_or(String::new(), |b| format!(
                            ". Did you mean '{b}'? Close: {}",
                            near.join("; ")
                        ))
                    );
                }
                // A user preset that came inside the project, not installed here.
                let fallback = stock(&mut warnings);
                warnings.push(format!(
                    "slot {}: '{name}' came with the project but is not installed in the slicer; using the stock {fallback}. Name another as MATERIAL:COLOR:PRESET in filament",
                    f.slot
                ));
                name = fallback;
            }
            let preset = slicer
                .preset(PresetKind::Filament, &name)?
                .with_context(|| {
                    format!(
                        "slot {}: the slicer has no filament preset '{name}'",
                        f.slot
                    )
                })?;
            filaments.push((
                Filament {
                    preset: Some(name),
                    ..f
                },
                preset,
            ));
        }
        let presets: Vec<Config> = filaments.iter().map(|(_, p)| p.clone()).collect();
        let mut config = slicer.project_settings(&machine_preset, &process, &presets)?;
        let named: Vec<Filament> = filaments.into_iter().map(|(f, _)| f).collect();
        warnings.extend(settings::set_filaments(
            &mut config,
            &named,
            &lookup,
            &known,
        ));
        orca::set_config(project, &config)?;
        return Ok((
            format!("stock presets: {}, {process_name}", nozzle.printer_preset),
            warnings,
        ));
    }
    if !choice.filaments.is_empty() {
        let mut config = orca::config(project)?.unwrap_or_default();
        warnings.extend(settings::set_filaments(
            &mut config,
            &choice.filaments,
            &lookup,
            &known,
        ));
        orca::set_config(project, &config)?;
    }
    Ok((source, warnings))
}

fn highest_slot(scene: &Scene) -> u32 {
    scene
        .objects
        .iter()
        .flat_map(|o| (0..o.parts.len()).map(|k| o.part_slot(k)))
        .max()
        .unwrap_or(1)
}

/// `filaments`, with PLA in palette colours for slots up to `slots` that are missing.
fn pad(mut filaments: Vec<Filament>, slots: u32) -> Vec<Filament> {
    while (filaments.len() as u32) < slots {
        let slot = filaments.len() as u32 + 1;
        let [r, g, b] = usecase::SLOT_PALETTE[(slot as usize - 1) % usecase::SLOT_PALETTE.len()];
        filaments.push(Filament {
            slot,
            material: "PLA".into(),
            color: Color([r, g, b]),
            preset: None,
        });
    }
    filaments
}

pub(crate) fn write_project(project: &Project, output: &Path) -> Result<String> {
    let replaced = output.exists();
    let pictures = plate_pictures(project)?;
    // The installed slicer refuses projects that claim a newer version.
    let application = slicer()?
        .map(|s| s.application())
        .unwrap_or_else(|| orca::DEFAULT_APPLICATION.to_string());
    orca::write(project, output, Some(pictures), &application)?;
    Ok(written(output, replaced))
}

pub fn project(cwd: &Path, args: &ProjectArgs) -> Outcome {
    Outcome::from_result((|| {
        let config = load_config(cwd)?;
        let (printer, machine) =
            fdm_printer(args.printer.as_deref(), config.fdm.printer.as_deref())?;
        let output = place(cwd, &args.output);
        let filaments = if args.filament.is_empty() {
            config.fdm.filaments.clone()
        } else {
            parse_filaments(&args.filament)?
        };
        if filaments.len() > machine.filament_slots as usize {
            bail!(
                "{} has {} filament slots; {} filaments given",
                printer.model,
                machine.filament_slots,
                filaments.len()
            );
        }
        let mut specs: Vec<ObjectSpec> = args
            .input
            .iter()
            .map(|t| spec::parse(t).map_err(anyhow::Error::msg))
            .collect::<Result<_>>()?;
        specs.extend(args.objects.iter().cloned());
        if specs.is_empty() {
            bail!("give input files or objects");
        }
        for s in &specs {
            if s.parts.is_empty() {
                bail!("object {} has no parts", s.name.as_deref().unwrap_or("?"));
            }
            for p in &s.parts {
                p.part_kind().map_err(anyhow::Error::msg)?;
            }
        }
        let mut read: Vec<PathBuf> = specs
            .iter()
            .flat_map(|s| s.parts.iter().map(|p| place(cwd, Path::new(&p.file))))
            .collect();
        read.extend(args.template.as_ref().map(|t| place(cwd, t)));
        refuse_overwrite(
            &output,
            &read.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
        )?;
        let built = build_scene(cwd, &specs, machine.filament_slots)?;
        let mut warnings = built.warnings;
        let mut project = Project::default();
        project.package.scene = built.scene;
        // One input project with settings, and nothing else choosing them: keep them.
        let keep_own = args.template.is_none() && built.configs.len() == 1;
        if keep_own {
            let (_, own) = &built.configs[0];
            for (name, bytes) in &own.package.attachments {
                if name == orca::PROJECT_SETTINGS || name.contains("_settings_") {
                    project.package.set_attachment(name, bytes.clone());
                }
            }
            project.plate_settings.clone_from(&own.plate_settings);
            let cfg = orca::config(&project)?.unwrap_or_default();
            orca::set_config(&mut project, &cfg)?;
        } else if built.configs.len() > 1 && args.template.is_none() {
            warnings.push(
                "several input projects carry settings; none is kept. Give a template".into(),
            );
        }
        let template = args.template.as_ref().map(|t| place(cwd, t));
        let (source, w) = apply_settings(
            &mut project,
            &machine,
            SettingsChoice {
                template: template.as_deref(),
                nozzle: args.nozzle,
                process: args.process.as_deref(),
                filaments,
                filaments_given: !args.filament.is_empty(),
            },
            keep_own,
        )?;
        warnings.extend(w);
        if args.arrange.unwrap_or(true) {
            // Arrange around the purge area only; the tower then finds room.
            let keep: Vec<[f64; 4]> = keepouts(None, &Scene::default())
                .into_iter()
                .map(|(k, _)| k)
                .collect();
            let missing = usecase::arrange(
                &mut project.package.scene,
                [machine.volume[0], machine.volume[1]],
                args.spacing.unwrap_or(5.0),
                &keep,
            );
            if !missing.is_empty() {
                warnings.push(format!("no room on the bed for: {}", missing.join(", ")));
            }
        }
        warnings.extend(fit_tower(&mut project, &machine)?);
        let note = write_project(&project, &output)?;
        let back = orca::read(&output)?;
        let mut r = report(&back, &machine, warnings)?;
        r.settings_source = Some(source);
        deliver(&r, args.format.is_json(), &note)
    })())
}

pub fn settings_cmd(cwd: &Path, args: &SettingsArgs) -> Outcome {
    Outcome::from_result((|| {
        let (input, output) = new_output(cwd, &args.input, &args.output)?;
        let config = load_config(cwd)?;
        let (_, machine) = fdm_printer(None, config.fdm.printer.as_deref())?;
        let mut project = orca::read(&input)?;
        let filaments = if args.filament.is_empty() {
            project.filaments.clone()
        } else {
            parse_filaments(&args.filament)?
        };
        if args.template.is_none()
            && args.nozzle.is_none()
            && args.process.is_none()
            && args.filament.is_empty()
            && args.set.is_empty()
            && args.keep.is_empty()
        {
            bail!("say what changes: template, nozzle, process, filament, or set");
        }
        let template = args.template.as_ref().map(|t| place(cwd, t));
        if let Some(t) = &template {
            refuse_overwrite(&output, &[t])?;
        }
        // Without a template or stock choice, only the filaments change.
        let keep_own = template.is_none() && args.nozzle.is_none() && args.process.is_none();
        // What to carry over, read before the settings change.
        let old = orca::config(&project)?.unwrap_or_default();
        let kept: Vec<(String, Option<serde_json::Value>)> = args
            .keep
            .iter()
            .map(|k| (k.clone(), old.get(k).cloned()))
            .collect();
        let (source, warnings) = apply_settings(
            &mut project,
            &machine,
            SettingsChoice {
                template: template.as_deref(),
                nozzle: args.nozzle,
                process: args.process.as_deref(),
                filaments,
                filaments_given: !args.filament.is_empty(),
            },
            keep_own,
        )?;
        let mut warnings = warnings;
        if !kept.is_empty() {
            let mut config =
                orca::config(&project)?.context("the project has no settings to keep values in")?;
            for (key, value) in kept {
                match value {
                    Some(v) => {
                        config.insert(key, v);
                    }
                    None => {
                        warnings.push(format!("keep: '{key}' was not in the project's settings"))
                    }
                }
            }
            orca::set_config(&mut project, &config)?;
        }
        if !args.set.is_empty() {
            let mut config = orca::config(&project)?
                .context("the project has no settings to change: give a template or nozzle too")?;
            for pair in &args.set {
                warnings.extend(set_setting(&mut config, pair)?);
            }
            orca::set_config(&mut project, &config)?;
        }
        // A tower the caller placed stays where it was put.
        if !args.set.iter().any(|p| p.starts_with("wipe_tower_")) {
            warnings.extend(fit_tower(&mut project, &machine)?);
        }
        let note = write_project(&project, &output)?;
        let back = orca::read(&output)?;
        let mut r = report(&back, &machine, warnings)?;
        r.settings_source = Some(source);
        deliver(&r, args.format.is_json(), &note)
    })())
}

/// `KEY=VALUE` on a project config. A list keeps its form: comma-separated
/// values, or one value for every entry.
fn set_setting(config: &mut Config, pair: &str) -> Result<Option<String>> {
    let (key, value) = pair
        .split_once('=')
        .with_context(|| format!("'{pair}' is not KEY=VALUE"))?;
    let (key, value) = (key.trim(), value.trim());
    let warning = (!config.contains_key(key))
        .then(|| format!("'{key}' was not in the project's settings; check the slicer knows it"));
    let new = match config.get(key) {
        Some(serde_json::Value::Array(old)) => {
            let parts: Vec<&str> = value.split(',').map(str::trim).collect();
            let values: Vec<serde_json::Value> = if parts.len() == 1 {
                vec![serde_json::Value::String(value.to_string()); old.len().max(1)]
            } else {
                parts
                    .iter()
                    .map(|p| serde_json::Value::String((*p).to_string()))
                    .collect()
            };
            serde_json::Value::Array(values)
        }
        _ => serde_json::Value::String(value.to_string()),
    };
    config.insert(key.to_string(), new);
    Ok(warning)
}

fn fdm_machine(cwd: &Path) -> Result<FdmMachine> {
    let config = load_config(cwd)?;
    Ok(fdm_printer(None, config.fdm.printer.as_deref())?.1)
}

pub fn info(cwd: &Path, args: &InfoArgs) -> Outcome {
    Outcome::from_result((|| {
        let machine = fdm_machine(cwd)?;
        let project = orca::read(&place(cwd, &args.input))?;
        let mut r = report(&project, &machine, Vec::new())?;
        if let Some(other) = &args.diff {
            let other = orca::read(&place(cwd, other))?;
            let a = orca::config(&project)?.unwrap_or_default();
            let b = orca::config(&other)?.unwrap_or_default();
            r.diff = Some(settings::diff(&a, &b));
        }
        deliver(&r, args.format.is_json(), "")
    })())
}

/// Slots a project can use: its filaments, or the printer's slots when it
/// does not name its filaments.
fn slots_of(project: &Project) -> u32 {
    if !project.filaments.is_empty() {
        return project.filaments.len() as u32;
    }
    printer::catalog()
        .iter()
        .filter_map(|p| p.fdm())
        .find(|m| {
            project.printer_model.as_deref() == Some(m.slicer_model)
                || m.nozzles
                    .iter()
                    .any(|n| project.printer_preset.as_deref() == Some(n.printer_preset))
        })
        .map_or(16, |m| m.filament_slots)
}

fn new_output(cwd: &Path, input: &Path, output: &Path) -> Result<(PathBuf, PathBuf)> {
    let (input, output) = (place(cwd, input), place(cwd, output));
    refuse_overwrite(&output, &[&input])?;
    Ok((input, output))
}

pub fn assign(cwd: &Path, args: &AssignArgs) -> Outcome {
    Outcome::from_result((|| {
        let (input, output) = new_output(cwd, &args.input, &args.output)?;
        let mut project = orca::read(&input)?;
        let slots = slots_of(&project);
        let mut done = String::new();
        for spec in &args.assign {
            done.push_str(&usecase::assign(&mut project.package.scene, spec, slots)?);
            done.push('\n');
        }
        if let Some(moved) = fit_tower(&mut project, &fdm_machine(cwd)?)? {
            done.push_str(&format!("warning: {moved}\n"));
        }
        let note = write_project(&project, &output)?;
        Ok(Outcome::text(done).after(&note))
    })())
}

/// `OBJECT+=FILE[@SLOT][:TYPE]`.
fn parse_add(text: &str) -> Result<(String, PartSpec)> {
    let (object, part) = text
        .split_once("+=")
        .with_context(|| format!("'{text}' is not OBJECT+=FILE[@SLOT][:TYPE]"))?;
    Ok((
        object.trim().to_string(),
        spec::parse_part(part).map_err(anyhow::Error::msg)?,
    ))
}

pub fn edit(cwd: &Path, args: &EditArgs) -> Outcome {
    Outcome::from_result((|| {
        let (input, output) = new_output(cwd, &args.input, &args.output)?;
        let machine = fdm_machine(cwd)?;
        let frame = edits::Frame::parse(args.frame.as_deref().unwrap_or("object"))?;
        let mut project = orca::read(&input)?;
        // Renames first: later targets may use the new names or the old ones
        // (a rename moves nothing, so indices stay).
        let renames: Vec<Edit> = args
            .rename
            .iter()
            .map(|t| edits::rename(&project.package.scene, t))
            .collect::<Result<_>>()?;
        let original = project.package.scene.clone();
        let mut done = edits::apply(&mut project.package.scene, renames)?;
        let scene = &project.package.scene;
        let either = |f: &dyn Fn(&Scene, &str) -> Result<Edit>, t: &str| {
            f(scene, t).or_else(|e| f(&original, t).map_err(|_| e))
        };
        let mut list: Vec<Edit> = Vec::new();
        for t in &args.kind {
            list.push(either(&edits::kind, t)?);
        }
        for t in &args.set {
            list.push(either(&edits::set, t)?);
        }
        for t in &args.remove {
            list.push(either(&edits::remove, t)?);
        }
        let mut adds = Vec::new();
        for t in &args.add {
            let (object, part) = parse_add(t)?;
            let target = edits::target(scene, &object)
                .or_else(|e| edits::target(&original, &object).map_err(|_| e))?;
            if target.part.is_some() {
                bail!("'{object}': add parts to an object, not a part");
            }
            refuse_overwrite(&output, &[&place(cwd, Path::new(&part.file))])?;
            adds.push((target.object, read_parts(cwd, &part)?));
        }
        if list.is_empty() && adds.is_empty() && done.is_empty() {
            bail!("nothing to do: give rename, type, set, add, or remove");
        }
        let scope = key_scope()?;
        for e in &list {
            if let Edit::Set(_, key, Some(_)) = e {
                edits::refuse_plate_key(key, scope.as_ref())?;
            }
        }
        let mut warnings = Vec::new();
        if let Some(config) = orca::config(&project)? {
            for e in &list {
                if let Edit::Set(_, key, _) = e {
                    if !config.contains_key(key) {
                        warnings.push(format!(
                            "'{key}' is not a setting in this project's settings; the slicer may not know it"
                        ));
                    }
                }
            }
        }
        for (object, parts) in adds {
            let names: Vec<String> = parts.iter().map(|p| p.name.clone()).collect();
            edits::add_parts(&mut project.package.scene, object, parts, frame)?;
            done.push(format!(
                "added {} to {}",
                names.join(", "),
                project.package.scene.objects[object].name
            ));
        }
        done.extend(edits::apply(&mut project.package.scene, list)?);
        warnings.extend(fit_tower(&mut project, &machine)?);
        let note = write_project(&project, &output)?;
        let back = orca::read(&output)?;
        let r = report(&back, &machine, warnings)?;
        let notes = format!(
            "{}{note}",
            done.iter().map(|d| format!("{d}\n")).collect::<String>()
        );
        deliver(&r, args.format.is_json(), &notes)
    })())
}

fn numbers<const N: usize>(text: &str, sep: char, what: &str) -> Result<[f64; N]> {
    let v: Vec<f64> = text
        .split(sep)
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .with_context(|| format!("{what} '{text}'"))?;
    v.try_into()
        .map_err(|_| anyhow::anyhow!("{what} '{text}' needs {N} numbers"))
}

pub fn paint(cwd: &Path, args: &PaintArgs) -> Outcome {
    Outcome::from_result((|| {
        let (input, output) = new_output(cwd, &args.input, &args.output)?;
        let mut project = orca::read(&input)?;
        let slots = slots_of(&project);
        if args.slot == 0 || args.slot > slots.min(slicecraft_domain::fdm::paint::MAX_STATE) {
            bail!("slot {} is outside 1..{}", args.slot, slots);
        }
        let z = match &args.z {
            Some(t) => {
                let (a, b) = t
                    .split_once('-')
                    .with_context(|| format!("z '{t}' is not FROM-TO"))?;
                Some([
                    a.trim().parse::<f64>().context("z from")?,
                    b.trim().parse::<f64>().context("z to")?,
                ])
            }
            None => None,
        };
        let boxed = args
            .boxed
            .as_deref()
            .map(|b| numbers::<6>(b, ',', "box"))
            .transpose()?;
        let facing = Facing::parse(args.facing.as_deref().unwrap_or("any"))?;
        if z.is_none() && boxed.is_none() && facing == Facing::Any {
            bail!("say what to paint: z, box, or facing");
        }
        let scene = &project.package.scene;
        let objects: Vec<usize> = match &args.object {
            Some(key) => vec![usecase::find_object(scene, key)?],
            None => (0..scene.objects.len()).collect(),
        };
        let selection = Selection { z, boxed, facing };
        let r: PaintReport = usecase::paint(
            &mut project.package.scene,
            &objects,
            args.slot,
            &selection,
            args.subdivide,
        );
        if r.whole + r.split == 0 {
            bail!("nothing matched: no triangle is inside the region");
        }
        let moved = fit_tower(&mut project, &fdm_machine(cwd)?)?;
        let note = write_project(&project, &output)?;
        let text = format!(
            "slot {}: {} triangle(s) painted whole, {} split at the edge{}\n",
            args.slot,
            r.whole,
            r.split,
            if r.kept > 0 {
                format!(", {} with older split paint left alone", r.kept)
            } else {
                String::new()
            }
        );
        let text = match moved {
            Some(m) => format!("{text}warning: {m}\n"),
            None => text,
        };
        Ok(Outcome::data(serde_json::to_value(&r)?, text).after(&note))
    })())
}

/// One slot's use in a sliced plate.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SlotUse {
    /// Slot, 1-based; the G-code calls it T(slot-1).
    pub slot: u32,
    /// The filament's colour.
    pub color: Color,
    /// The filament preset.
    pub preset: Option<String>,
    /// Grams.
    pub grams: f64,
    /// Metres.
    pub metres: f64,
}

/// What `fdm_slice` made.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SliceReport {
    /// The G-code file written.
    pub output: String,
    /// The slicer that sliced, and where its presets came from.
    pub slicer: String,
    /// Wall time of the slicer run, s.
    pub slicing_seconds: f64,
    /// Totals from the G-code footer.
    pub summary: GcodeSummary,
    /// Filament per slot that the plate uses.
    pub slots: Vec<SlotUse>,
    /// The slicer's warnings, and slicecraft's.
    pub warnings: Vec<String>,
}

pub fn slice(cwd: &Path, args: &SliceArgs) -> Outcome {
    Outcome::from_result((|| {
        let input = place(cwd, &args.input);
        let output = match &args.output {
            Some(o) => place(cwd, o),
            None => input.with_extension("gcode"),
        };
        refuse_overwrite(&output, &[&input])?;
        let project = orca::read(&input)?;
        if orca::config(&project)?.is_none() {
            bail!("{} has no slicer settings: give it settings with fdm_settings (a template or nozzle) first", input.display());
        }
        // The slicer refuses such a plate without naming the object.
        let machine = fdm_machine(cwd)?;
        let blocking = check::blocking(&project.package.scene, machine.volume);
        if !blocking.is_empty() {
            bail!(
                "the plate cannot be sliced:\n{}\nArrange it (fdm_project with arrange) or move the objects with mesh_transform.",
                blocking.iter().map(|b| format!("  {b}")).collect::<Vec<_>>().join("\n")
            );
        }
        let plate_warnings = report(&project, &machine, Vec::new())?.warnings;
        let slicer = slicer()?.context(
            "no ElegooSlicer or OrcaSlicer found: install one, or set SLICECRAFT_SLICER to its binary",
        )?;
        let scratch = ScratchDir::new("fdm-slice");
        let started = Instant::now();
        let run = slicer.slice(
            &input,
            &scratch,
            Duration::from_secs(args.timeout.unwrap_or(600)),
        )?;
        let elapsed = started.elapsed().as_secs_f64();
        let result = run.result.clone().unwrap_or_default();
        if run.code != 0 || run.gcode.is_empty() {
            let error = result["error_string"].as_str().unwrap_or_default();
            if error.contains("unprintable area") {
                bail!(
                    "the slicer refused the plate: {error}\nThis usually means the prime tower runs off the bed. Move it towards the front, for example fdm_settings with set [\"wipe_tower_y=150\"], or turn it off with set [\"enable_prime_tower=0\"]."
                );
            }
            bail!(
                "the slicer failed (exit {}): {}\n{}",
                run.code,
                result["error_string"].as_str().unwrap_or("no result.json"),
                run.log
            );
        }
        let mut warnings: Vec<String> = result["sliced_plates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["warning_message"].as_str())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        warnings.extend(plate_warnings);
        if run.gcode.len() > 1 {
            warnings.push(format!(
                "{} plates were sliced; only plate 1 is written",
                run.gcode.len()
            ));
        }
        let replaced = output.exists();
        slicecraft_formats::mesh_file::create_parent(&output)?;
        let source = &run.gcode[0];
        if args.thumbnail.unwrap_or(true) {
            let (mesh, colors) = usecase::colored_mesh(&project.package.scene, &project.filaments);
            let picture = slicecraft_render::render_colored(
                &mesh,
                &colors,
                144,
                144,
                &SoftwareRenderer::default(),
            );
            let png = preview_png(&picture)?;
            let reader = BufReader::with_capacity(1 << 20, File::open(source)?);
            let out = BufWriter::with_capacity(
                1 << 20,
                File::create(&output)
                    .with_context(|| format!("cannot write {}", output.display()))?,
            );
            usecase::add_thumbnail(reader, out, &png, (144, 144))?;
        } else {
            std::fs::copy(source, &output)
                .with_context(|| format!("cannot write {}", output.display()))?;
        }
        let mut summary = GcodeSummary::default();
        for line in BufReader::new(File::open(&output)?).lines() {
            summary.line(&line?);
        }
        let slots = project
            .filaments
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let grams = summary.filament_g.get(i).copied().unwrap_or(0.0);
                (grams > 0.0).then(|| SlotUse {
                    slot: f.slot,
                    color: f.color,
                    preset: f.preset.clone(),
                    grams,
                    metres: summary.filament_m.get(i).copied().unwrap_or(0.0),
                })
            })
            .collect();
        let r = SliceReport {
            output: output.display().to_string(),
            slicer: slicer.describe(),
            slicing_seconds: (elapsed * 100.0).round() / 100.0,
            summary,
            slots,
            warnings,
        };
        let outcome = Outcome::report(&r, args.format.is_json(), || slice_text(&r))?;
        Ok(outcome.after(&written(&output, replaced)))
    })())
}

fn slice_text(r: &SliceReport) -> String {
    let s = &r.summary;
    let mut out = format!(
        "sliced in {:.1} s by {}\nprint time {}, {} layers, {} filament change(s), {} tool change(s) in the G-code\n",
        r.slicing_seconds,
        r.slicer.split(" (").next().unwrap_or(&r.slicer),
        s.print_seconds.map_or("?".into(), super::resin::duration),
        s.layers.map_or("?".into(), |l| l.to_string()),
        s.filament_changes.map_or("?".into(), |l| l.to_string()),
        s.tool_changes
    );
    for u in &r.slots {
        out.push_str(&format!(
            "  slot {} {}: {:.2} g, {:.2} m{}\n",
            u.slot,
            u.color.hex(),
            u.grams,
            u.metres,
            u.preset
                .as_ref()
                .map_or(String::new(), |p| format!(" ({p})"))
        ));
    }
    if let Some(g) = s.total_g {
        out.push_str(&format!(
            "  total {g:.2} g{}\n",
            s.total_cost
                .map_or(String::new(), |c| format!(", cost {c:.2}"))
        ));
    }
    for w in &r.warnings {
        out.push_str(&format!("warning: {w}\n"));
    }
    out
}

pub fn thumbnail(cwd: &Path, args: &ThumbnailArgs) -> Outcome {
    Outcome::from_result((|| {
        let gcode = place(cwd, &args.gcode);
        let size = args.size.unwrap_or(144).clamp(16, 512);
        let model = place(cwd, &args.model);
        let picture = if MeshFormat::of_path(&model)? == MeshFormat::ThreeMf {
            let project = orca::read(&model)?;
            let (mesh, colors) = usecase::colored_mesh(&project.package.scene, &project.filaments);
            slicecraft_render::render_colored(
                &mesh,
                &colors,
                size,
                size,
                &SoftwareRenderer::default(),
            )
        } else {
            let scene = MeshFileStore.read(&model)?;
            SoftwareRenderer::default().render_mesh(&scene.world_mesh(), size, size)
        };
        let png = preview_png(&picture)?;
        let temp = gcode.with_extension("gcode.slicecraft-tmp");
        {
            let input = BufReader::with_capacity(
                1 << 20,
                File::open(&gcode).with_context(|| format!("cannot open {}", gcode.display()))?,
            );
            let out = BufWriter::with_capacity(1 << 20, File::create(&temp)?);
            usecase::add_thumbnail(input, out, &png, (size, size))?;
        }
        std::fs::rename(&temp, &gcode)?;
        Ok(Outcome::text(format!(
            "{size}x{size} PNG thumbnail, {} bytes\n",
            png.len()
        ))
        .after(&written(&gcode, true)))
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filament_specs_take_a_preset() {
        let f = parse_filament(2, "petg:black:Elegoo PETG @ECC2").unwrap();
        assert_eq!(f.material, "PETG");
        assert_eq!(f.preset.as_deref(), Some("Elegoo PETG @ECC2"));
        assert!(parse_filament(1, "PLA").is_err());
        assert_eq!(parse_add("Lid+=logo.stl@2:modifier").unwrap().0, "Lid");
        assert!(parse_add("Lid=logo.stl").is_err());
    }
}
