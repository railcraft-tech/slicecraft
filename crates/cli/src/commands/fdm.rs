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
use slicecraft_application::config::Config as AppConfig;
use slicecraft_application::fdm::check;
use slicecraft_application::fdm::edit::{self as edits, Edit};
use slicecraft_application::fdm::paint::{
    self as painting, OpKind, OpSpec, Select, ShellPick, ViewSelect, ViewShape,
};
use slicecraft_application::fdm::settings::{self, Config, Setting, SettingDiff};
use slicecraft_application::fdm::spec::{self, ObjectSpec, PartSpec};
use slicecraft_application::fdm::{self as usecase, Facing, PaintReport};
use slicecraft_application::ports::{FdmSlicer, PresetKind};
use slicecraft_domain::fdm::gcode::GcodeSummary;
use slicecraft_domain::fdm::paint::PaintTree;
use slicecraft_domain::fdm::{Color, Filament};
use slicecraft_domain::printer::{self, FdmMachine, Printer};
use slicecraft_domain::resin::Preview;
use slicecraft_domain::scene::{Object, ObjectInfo, Part, PartKind, Scene};
use slicecraft_domain::view::{View, ViewFrame};
use slicecraft_formats::mesh_file::MeshFormat;
use slicecraft_formats::orca::{self, Project};
use slicecraft_orca::OrcaSlicer;
use slicecraft_render::{downscale, preview_png, render_items, Item, SoftwareRenderer};

use super::args::OutputFormat;
use super::files::{Compression, Files};
use super::load_config;
use super::output::{place, written, Outcome, ScratchDir};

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
    /// off, normal, tree, normal-manual, or tree-manual (manual: only where enforced).
    #[arg(long)]
    pub supports: Option<String>,
    /// Supports for overhangs flatter than this many degrees from horizontal.
    #[arg(long)]
    pub support_angle: Option<f64>,
    /// Supports only from the bed, never standing on the model.
    #[arg(long)]
    pub support_on_plate_only: Option<bool>,
    /// The slot supports print with; 0 is the object's own.
    #[arg(long)]
    pub support_slot: Option<u32>,
    /// The slot of the support's top layers that touch the model; 0 is the object's own.
    #[arg(long)]
    pub interface_slot: Option<u32>,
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
    /// A .3mf project (in scripts, also mem:NAME).
    pub input: PathBuf,
    /// The new .3mf (in scripts, also mem:NAME, which may be the input).
    #[arg(short, long)]
    pub output: PathBuf,
    /// Object index or name. Defaults to every object.
    #[arg(long)]
    pub object: Option<String>,
    /// Filament slot, 1-based, for the one op given by z, box, and facing.
    #[arg(long)]
    pub slot: Option<u32>,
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
    /// Split edge triangles down to this many mm; defaults to a quarter of the region.
    #[arg(long)]
    pub subdivide: Option<f64>,
    /// Ops applied in order, later over earlier, as JSON objects (see the tool's schema).
    #[arg(long = "op", value_name = "JSON", value_parser = parse_op_json)]
    #[serde(default)]
    pub ops: Vec<PaintOp>,
}

fn parse_op_json(text: &str) -> Result<PaintOp, String> {
    serde_json::from_str(text).map_err(|e| format!("op JSON: {e}"))
}

/// One painting op, as `fdm_paint` `ops` takes it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaintOp {
    pub slot: Option<u32>,
    pub supports: Option<String>,
    pub seam: Option<String>,
    pub object: Option<String>,
    pub z: Option<Vec<f64>>,
    #[serde(rename = "box")]
    pub boxed: Option<Vec<f64>>,
    pub facing: Option<String>,
    pub sphere: Option<Vec<f64>>,
    pub ellipsoid: Option<Vec<f64>>,
    pub cylinder: Option<Vec<f64>>,
    pub view: Option<String>,
    pub polygon: Option<Vec<Vec<f64>>>,
    pub frame: Option<FrameArgs>,
    pub image: Option<PathBuf>,
    pub palette: Option<std::collections::BTreeMap<String, u32>>,
    pub tolerance: Option<u32>,
    pub depth: Option<String>,
    pub depth_range: Option<Vec<f64>>,
    pub max_angle: Option<f64>,
    pub shell: Option<usize>,
    pub shell_at: Option<Vec<f64>>,
    pub fill: Option<FillArgs>,
    pub only: Option<Vec<u32>>,
    pub except: Option<Vec<u32>>,
    pub subdivide: Option<f64>,
    pub despeckle: Option<f64>,
    pub grow: Option<f64>,
    pub shrink: Option<f64>,
}

/// Pixel coordinates of a picture: where pixel (0, 0) is and how big a pixel is.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameArgs {
    pub origin: Vec<f64>,
    pub mm_per_px: f64,
}

/// A bucket fill.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FillArgs {
    pub seed: Vec<f64>,
    pub max_angle: Option<f64>,
    pub seed_angle: Option<f64>,
    pub stop_at_paint: Option<bool>,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveArgs {
    /// A project: in scripts a memory project mem:NAME, or any .3mf.
    pub input: PathBuf,
    /// The .3mf (or .stl) file to write.
    #[arg(short, long)]
    pub output: PathBuf,
    /// normal (default), fast (bigger, quicker), or stored.
    #[arg(long)]
    pub compression: Option<String>,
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
    /// Add the thumbnail the printer shows (144 x 144 on the Centauri Carbon 2). Defaults to true.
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
    /// Square side in pixels. Defaults to the FDM printer's thumbnail (slicecraft.yaml's fdm.printer), 144 on the Centauri Carbon 2.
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
    // The slicer's key classification, learnt from the stock presets of
    // the default printer, whichever printer the project is for.
    let catalog = printer::Catalog::built_in();
    let machine = match catalog
        .find(printer::DEFAULT_FDM)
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
    let mut plate = keys(PresetKind::Machine, &nozzle.printer_preset);
    plate.extend(keys(PresetKind::Filament, &machine.slicer_filament));
    Ok(Some(edits::KeyScope {
        process: keys(PresetKind::Process, &nozzle.process_preset),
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

/// The FDM printer a slicer project was made for, by its `printer_model` or
/// printer preset: slicecraft.yaml's `fdm.printer` (else the default FDM
/// printer) when it matches, else a project printer, else a built-in one.
pub(crate) fn printer_of<'a>(
    config: &'a AppConfig,
    printer_model: Option<&str>,
    printer_preset: Option<&str>,
) -> Option<&'a Printer> {
    let chosen = config
        .fdm
        .printer
        .as_deref()
        .unwrap_or(printer::DEFAULT_FDM);
    config
        .printers
        .by_slicer(printer_model, printer_preset, Some(chosen))
}

/// The FDM machine a project is for: the printer its settings name, else
/// slicecraft.yaml's `fdm.printer`, else the default.
fn project_machine(config: &AppConfig, project: &Project) -> Result<FdmMachine> {
    match printer_of(
        config,
        project.printer_model.as_deref(),
        project.printer_preset.as_deref(),
    )
    .and_then(Printer::fdm)
    {
        Some(m) => Ok(m.clone()),
        None => Ok(fdm_printer(config, None)?.1),
    }
}

fn fdm_printer(config: &AppConfig, id: Option<&str>) -> Result<(Printer, FdmMachine)> {
    let id = id
        .or(config.fdm.printer.as_deref())
        .unwrap_or(printer::DEFAULT_FDM);
    let p = config.printers.find(id).map_err(anyhow::Error::msg)?;
    let m = p
        .fdm()
        .cloned()
        .with_context(|| format!("{id} is not an FDM printer"))?;
    Ok((p.clone(), m))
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
    let r = SoftwareRenderer {
        background: [58, 62, 70],
        ..SoftwareRenderer::default()
    };
    // One render; the small picture is the large one averaged down.
    let (large, _) = render_scene(&project.package.scene, &project.filaments, 512, &r, None);
    let small = downscale(&large, 128, 128);
    Ok((preview_png(&large)?, preview_png(&small)?))
}

/// The scene's printed parts in their slot colours (paint by the slot
/// covering most of each triangle), square, in `frame` or fitted.
pub(crate) fn render_scene(
    scene: &Scene,
    filaments: &[Filament],
    size: u32,
    renderer: &SoftwareRenderer,
    frame: Option<ViewFrame>,
) -> (Preview, ViewFrame) {
    render_scene_as(
        scene,
        filaments,
        size,
        renderer,
        frame,
        usecase::Show::Colors,
    )
}

/// [`render_scene`] showing support paint, seam paint, or overhangs instead.
pub(crate) fn render_scene_as(
    scene: &Scene,
    filaments: &[Filament],
    size: u32,
    renderer: &SoftwareRenderer,
    frame: Option<ViewFrame>,
    show: usecase::Show,
) -> (Preview, ViewFrame) {
    let pictures = usecase::part_pictures_as(scene, filaments, show);
    let mut items: Vec<Item<'_>> = Vec::new();
    for p in &pictures {
        let o = &scene.objects[p.object];
        let transform = o.parts[p.part].transform.then(&o.transform);
        items.push(Item {
            mesh: &o.parts[p.part].mesh,
            transform,
            colors: Some(&p.colors),
            hidden: (!p.hidden.is_empty()).then_some(p.hidden.as_slice()),
        });
        if !p.overlay.is_empty() {
            items.push(Item {
                mesh: &p.overlay,
                transform,
                colors: Some(&p.overlay_colors),
                hidden: None,
            });
        }
    }
    render_items(&items, size, size, renderer, frame)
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
    /// fdm_info of a painted project: surface per slot and specks (islands under 1 mm²).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paint_summary: Option<Vec<painting::SlotSummary>>,
    /// Triangles with support or seam paint, as `[kind, triangles]`: supports enforce, supports block, seam enforce, seam block.
    pub other_paint: Vec<(String, usize)>,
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

/// Keep the prime tower on free bed; the slicer refuses a plate whose tower
/// leaves the bed, and only its GUI moves it by itself.
pub(crate) fn fit_tower(project: &mut Project, machine: &FdmMachine) -> Result<Option<String>> {
    let Some(mut config) = orca::config(project)? else {
        return Ok(None);
    };
    let fixed: Vec<[f64; 4]> = machine.keepouts.iter().map(|k| k.area).collect();
    let moved = check::fit_prime_tower(
        &project.package.scene.outline(),
        machine.volume,
        &fixed,
        &mut config,
    );
    if moved.is_some() {
        orca::set_config(project, &config)?;
    }
    Ok(moved)
}

/// Triangles with support or seam paint, per kind and state.
fn other_paint_counts(scene: &Scene) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for part in scene.objects.iter().flat_map(|o| &o.parts) {
        for (name, list) in &part.other_paint {
            let kind = match name.as_str() {
                "paint_supports" => "supports",
                "paint_seam" => "seam",
                _ => continue,
            };
            for (_, code) in list {
                let mut states = Vec::new();
                if let Ok(tree) = PaintTree::decode(code) {
                    tree.states(&mut states);
                }
                for s in states {
                    let label = match s {
                        painting::ENFORCE => format!("{kind} enforce"),
                        painting::BLOCK => format!("{kind} block"),
                        _ => continue,
                    };
                    match out.iter_mut().find(|(k, _)| *k == label) {
                        Some(e) => e.1 += 1,
                        None => out.push((label, 1)),
                    }
                }
            }
        }
    }
    out.sort();
    out
}

/// Objects with overhangs while supports are off for them: a warning each.
fn support_warnings(scene: &Scene, config: Option<&Config>) -> Vec<String> {
    let get = |k: &str| config.and_then(|c| c.get(k)).map(settings::text);
    let on = get("enable_support").is_some_and(|v| v == "1" || v == "true");
    let angle: f64 = get("support_threshold_angle")
        .and_then(|v| v.parse().ok())
        .filter(|a: &f64| *a > 0.0)
        .unwrap_or(30.0);
    let painted = |o: &Object| {
        o.parts.iter().any(|p| {
            p.kind == PartKind::SupportEnforcer
                || p.other_paint.iter().any(|(n, _)| n == "paint_supports")
        })
    };
    let mut out = Vec::new();
    for h in slicecraft_application::mesh::overhangs(scene, angle) {
        let o = &scene.objects[h.object];
        let own = o
            .settings
            .iter()
            .find(|(k, _)| k == "enable_support")
            .map(|(_, v)| v == "1" || v == "true");
        if own.unwrap_or(on) {
            continue;
        }
        if painted(o) {
            out.push(format!(
                "[{}] {}: has support paint or enforcer parts, but supports are off: the slicer ignores them; turn supports on (fdm_settings supports normal-manual or tree-manual for only those)",
                h.object, o.name
            ));
            continue;
        }
        if h.points > 0 || h.area > 5.0 {
            out.push(format!(
                "[{}] {}: {:.0} mm² of overhangs flatter than {angle}° and {} point(s) starting in mid-air, and supports are off: fdm_settings supports, or fdm_paint supports enforce",
                h.object, o.name, h.area, h.points
            ));
        }
    }
    out
}

fn report(project: &Project, machine: &FdmMachine, extra: Vec<String>) -> Result<ProjectReport> {
    let scene = &project.package.scene;
    let config = orca::config(project)?;
    let mut painted: Vec<(u32, usize)> = Vec::new();
    for part in scene.objects.iter().flat_map(|o| &o.parts) {
        for (_, code) in part.paint.iter() {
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
    let outline = scene.outline();
    warnings.extend(check::warnings(
        &outline,
        machine.volume,
        &check::keepouts(machine, config.as_ref(), check::slots_used(&outline)),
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
        paint_summary: None,
        other_paint: other_paint_counts(scene),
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
    for (kind, n) in &r.other_paint {
        out.push_str(&format!("paint: {n} triangle(s) {kind}\n"));
    }
    for a in r.paint_summary.iter().flatten() {
        out.push_str(&format!(
            "slot {}: {:.1} mm² of surface{}\n",
            a.slot,
            a.area,
            if a.small_islands > 0 {
                format!(
                    ", {} speck(s) under 1 mm² (fdm_paint despeckle removes them)",
                    a.small_islands
                )
            } else {
                String::new()
            }
        ));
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
fn read_parts(cwd: &Path, files: &Files, spec: &PartSpec) -> Result<Vec<Part>> {
    let path = place(cwd, Path::new(&spec.file));
    let kind = spec.part_kind().map_err(anyhow::Error::msg)?;
    let stem = path
        .file_name()
        .map_or_else(|| spec.file.clone(), |s| s.to_string_lossy().into_owned());
    let mut parts = Vec::new();
    let memory = Files::is_memory(Path::new(&spec.file));
    match if memory {
        MeshFormat::ThreeMf
    } else {
        MeshFormat::of_path(&path)?
    } {
        MeshFormat::Stl => {
            let scene = files.scene(cwd, Path::new(&spec.file))?;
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
            let project = files.project(cwd, Path::new(&spec.file))?;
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
        bail!(
            "{} has a part with no triangles",
            Files::shown(cwd, Path::new(&spec.file))
        );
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

fn build_scene(cwd: &Path, files: &Files, specs: &[ObjectSpec], max_slot: u32) -> Result<Built> {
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
        let is_3mf = Files::is_memory(Path::new(&first.file))
            || MeshFormat::of_path(&path)? == MeshFormat::ThreeMf;
        if spec.is_plain_file() && is_3mf {
            // A project keeps its objects, parts, slots, types, and settings.
            let project = files.project(cwd, Path::new(&first.file))?;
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
            parts.extend(read_parts(cwd, files, p)?);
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
    let wanted = stock_filament_name(machine, material);
    if slicer
        .preset(PresetKind::Filament, &wanted)
        .ok()
        .flatten()
        .is_some()
    {
        return Some(wanted);
    }
    slicer
        .presets(PresetKind::Filament, &filament_suffix(machine))
        .into_iter()
        .find(|n| names_material(n, material))
}

/// The stock filament preset name for `material`: the maker word the
/// printer's filament presets start with, the material, and their `@`
/// suffix. `Elegoo PLA @ECC2` and PETG give `Elegoo PETG @ECC2`.
fn stock_filament_name(machine: &FdmMachine, material: &str) -> String {
    let vendor = machine
        .slicer_filament
        .split_whitespace()
        .next()
        .unwrap_or_default();
    [vendor, material, &filament_suffix(machine)]
        .iter()
        .filter(|w| !w.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a preset name has `material` as a whole word.
fn names_material(name: &str, material: &str) -> bool {
    name.split_whitespace()
        .any(|w| w.eq_ignore_ascii_case(material))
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
    let known: Vec<String> = lookup(&machine.slicer_filament)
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
        let process_name = choice.process.unwrap_or(&nozzle.process_preset);
        let machine_preset = slicer
            .preset(PresetKind::Machine, &nozzle.printer_preset)?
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
                a.is_empty()
                    || a.iter()
                        .any(|p| p.as_str() == Some(nozzle.printer_preset.as_str()))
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
                    machine.slicer_filament.clone()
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

pub(crate) fn write_project(
    project: &Project,
    output: &Path,
    compression: Compression,
) -> Result<String> {
    let replaced = output.exists();
    let pictures = plate_pictures(project)?;
    orca::write(
        project,
        output,
        Some(pictures),
        &application()?,
        compression,
    )?;
    Ok(written(output, replaced))
}

/// What a written project says made it. The installed slicer refuses
/// projects that claim a newer version.
pub(crate) fn application() -> Result<String> {
    Ok(slicer()?
        .map(|s| s.application())
        .unwrap_or_else(|| orca::DEFAULT_APPLICATION.to_string()))
}

pub fn project(cwd: &Path, files: &Files, args: &ProjectArgs) -> Outcome {
    Outcome::from_result((|| {
        let config = load_config(cwd)?;
        let (printer, machine) = fdm_printer(&config, args.printer.as_deref())?;
        let output = args.output.clone();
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
            .flat_map(|s| s.parts.iter().map(|p| PathBuf::from(&p.file)))
            .collect();
        read.extend(args.template.clone());
        files.guard(
            cwd,
            &output,
            &read.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
        )?;
        let built = build_scene(cwd, files, &specs, machine.filament_slots)?;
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
            // Arrange around the printer's fixed areas only; the tower then
            // finds room.
            let keep: Vec<[f64; 4]> = machine.keepouts.iter().map(|k| k.area).collect();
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
        // The report comes from the project as written, without reading it back.
        let mut r = report(&project, &machine, warnings)?;
        r.settings_source = Some(source);
        let note = files.write(cwd, project, &output, Compression::Normal)?;
        deliver(&r, args.format.is_json(), &note)
    })())
}

pub fn settings_cmd(cwd: &Path, files: &Files, args: &SettingsArgs) -> Outcome {
    Outcome::from_result((|| {
        let output = &args.output;
        files.guard(cwd, output, &[&args.input])?;
        let config = load_config(cwd)?;
        let mut project = files.project(cwd, &args.input)?;
        let machine = project_machine(&config, &project)?;
        let filaments = if args.filament.is_empty() {
            project.filaments.clone()
        } else {
            parse_filaments(&args.filament)?
        };
        let support_set = support_settings(args, slots_of(&config, &project))?;
        if args.template.is_none()
            && args.nozzle.is_none()
            && args.process.is_none()
            && args.filament.is_empty()
            && args.set.is_empty()
            && args.keep.is_empty()
            && support_set.is_empty()
        {
            bail!("say what changes: template, nozzle, process, filament, set, or supports");
        }
        let template = args.template.as_ref().map(|t| place(cwd, t));
        if let Some(t) = &template {
            files.guard(cwd, output, &[t])?;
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
        if !args.set.is_empty() || !support_set.is_empty() {
            let mut config = orca::config(&project)?
                .context("the project has no settings to change: give a template or nozzle too")?;
            // The support shorthand first, so set can still override it.
            for pair in support_set.iter().chain(&args.set) {
                warnings.extend(set_setting(&mut config, pair)?);
            }
            orca::set_config(&mut project, &config)?;
        }
        // A tower the caller placed stays where it was put.
        if !args.set.iter().any(|p| p.starts_with("wipe_tower_")) {
            warnings.extend(fit_tower(&mut project, &machine)?);
        }
        let mut r = report(&project, &machine, warnings)?;
        r.settings_source = Some(source);
        let note = files.write(cwd, project, output, Compression::Normal)?;
        deliver(&r, args.format.is_json(), &note)
    })())
}

/// The settings `supports`, `support_angle`, `support_on_plate_only`,
/// `support_slot`, and `interface_slot` stand for, as `KEY=VALUE`.
fn support_settings(args: &SettingsArgs, slots: u32) -> Result<Vec<String>> {
    let mut out = Vec::new();
    if let Some(kind) = &args.supports {
        let (enable, kind) = match kind.as_str() {
            "off" => ("0", None),
            "normal" => ("1", Some("normal(auto)")),
            "tree" => ("1", Some("tree(auto)")),
            "normal-manual" => ("1", Some("normal(manual)")),
            "tree-manual" => ("1", Some("tree(manual)")),
            other => {
                bail!("supports '{other}': use off, normal, tree, normal-manual, or tree-manual")
            }
        };
        out.push(format!("enable_support={enable}"));
        if let Some(kind) = kind {
            out.push(format!("support_type={kind}"));
        }
    }
    if let Some(a) = args.support_angle {
        if !(0.0..=90.0).contains(&a) {
            bail!("support_angle {a}: give 0 to 90 degrees");
        }
        out.push(format!("support_threshold_angle={}", a.round()));
    }
    if let Some(only) = args.support_on_plate_only {
        out.push(format!("support_on_build_plate_only={}", u8::from(only)));
    }
    for (key, slot) in [
        ("support_filament", args.support_slot),
        ("support_interface_filament", args.interface_slot),
    ] {
        if let Some(slot) = slot {
            if slot > slots {
                bail!("{key}: slot {slot} is outside 0..{slots}");
            }
            out.push(format!("{key}={slot}"));
        }
    }
    Ok(out)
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

/// [`project_machine`] with slicecraft.yaml from `cwd`.
fn fdm_machine(cwd: &Path, project: &Project) -> Result<FdmMachine> {
    project_machine(&load_config(cwd)?, project)
}

pub fn info(cwd: &Path, files: &Files, args: &InfoArgs) -> Outcome {
    Outcome::from_result((|| {
        let project = files.project(cwd, &args.input)?;
        let machine = fdm_machine(cwd, &project)?;
        let mut r = report(&project, &machine, Vec::new())?;
        if !r.painted.is_empty() {
            r.paint_summary = Some(painting::paint_summary(&project.package.scene));
        }
        let config = orca::config(&project)?;
        r.warnings
            .extend(support_warnings(&project.package.scene, config.as_ref()));
        if let Some(other) = &args.diff {
            let other = files.project(cwd, other)?;
            let a = orca::config(&project)?.unwrap_or_default();
            let b = orca::config(&other)?.unwrap_or_default();
            r.diff = Some(settings::diff(&a, &b));
        }
        deliver(&r, args.format.is_json(), "")
    })())
}

/// Slots a project can use: its filaments, or the printer's slots when it
/// does not name its filaments.
fn slots_of(config: &AppConfig, project: &Project) -> u32 {
    if !project.filaments.is_empty() {
        return project.filaments.len() as u32;
    }
    printer_of(
        config,
        project.printer_model.as_deref(),
        project.printer_preset.as_deref(),
    )
    .and_then(Printer::fdm)
    .map_or(16, |m| m.filament_slots)
}

pub fn assign(cwd: &Path, files: &Files, args: &AssignArgs) -> Outcome {
    Outcome::from_result((|| {
        files.guard(cwd, &args.output, &[&args.input])?;
        let mut project = files.project(cwd, &args.input)?;
        let slots = slots_of(&load_config(cwd)?, &project);
        let mut done = String::new();
        for spec in &args.assign {
            done.push_str(&usecase::assign(&mut project.package.scene, spec, slots)?);
            done.push('\n');
        }
        let machine = fdm_machine(cwd, &project)?;
        if let Some(moved) = fit_tower(&mut project, &machine)? {
            done.push_str(&format!("warning: {moved}\n"));
        }
        let note = files.write(cwd, project, &args.output, Compression::Normal)?;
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

pub fn edit(cwd: &Path, files: &Files, args: &EditArgs) -> Outcome {
    Outcome::from_result((|| {
        let output = &args.output;
        files.guard(cwd, output, &[&args.input])?;
        let frame = edits::Frame::parse(args.frame.as_deref().unwrap_or("object"))?;
        let mut project = files.project(cwd, &args.input)?;
        let machine = fdm_machine(cwd, &project)?;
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
            files.guard(cwd, output, &[Path::new(&part.file)])?;
            adds.push((target.object, read_parts(cwd, files, &part)?));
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
        let r = report(&project, &machine, warnings)?;
        let note = files.write(cwd, project, output, Compression::Normal)?;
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

fn exact<const N: usize>(v: &[f64], what: &str) -> Result<[f64; N]> {
    v.try_into()
        .map_err(|_| anyhow!("{what} takes {N} numbers, not {}", v.len()))
}

/// Ops from `fdm_paint` arguments, checked against the project.
pub(crate) fn paint_ops(
    cwd: &Path,
    files: &Files,
    project: &Project,
    args: &PaintArgs,
) -> Result<Vec<OpSpec>> {
    let mut list: Vec<PaintOp> = Vec::new();
    let shorthand =
        args.slot.is_some() || args.z.is_some() || args.boxed.is_some() || args.facing.is_some();
    if shorthand {
        let z = match &args.z {
            Some(t) => {
                let (a, b) = t
                    .split_once('-')
                    .with_context(|| format!("z '{t}' is not FROM-TO"))?;
                Some(vec![
                    a.trim().parse::<f64>().context("z from")?,
                    b.trim().parse::<f64>().context("z to")?,
                ])
            }
            None => None,
        };
        let boxed = args
            .boxed
            .as_deref()
            .map(|b| numbers::<6>(b, ',', "box").map(|v| v.to_vec()))
            .transpose()?;
        list.push(PaintOp {
            slot: Some(args.slot.context("give slot with z, box, or facing")?),
            supports: None,
            seam: None,
            object: None,
            z,
            boxed,
            facing: args.facing.clone(),
            sphere: None,
            ellipsoid: None,
            cylinder: None,
            view: None,
            polygon: None,
            frame: None,
            image: None,
            palette: None,
            tolerance: None,
            depth: None,
            depth_range: None,
            max_angle: None,
            shell: None,
            shell_at: None,
            fill: None,
            only: None,
            except: None,
            subdivide: args.subdivide,
            despeckle: None,
            grow: None,
            shrink: None,
        });
    }
    list.extend(args.ops.iter().cloned());
    if list.is_empty() {
        bail!("say what to paint: slot with z, box, or facing, or ops");
    }
    let slots = slots_of(&load_config(cwd)?, project).min(slicecraft_domain::fdm::paint::MAX_STATE);
    let scene = &project.package.scene;
    let mut out = Vec::new();
    for (i, op) in list.iter().enumerate() {
        let at = |e: anyhow::Error| e.context(format!("op {i}"));
        out.extend(op_specs(cwd, files, scene, op, args.object.as_deref(), slots).map_err(at)?);
    }
    Ok(out)
}

fn check_slot(slot: u32, slots: u32, erase: bool) -> Result<()> {
    if (slot == 0 && !erase) || slot > slots {
        bail!("slot {slot} is outside {}..{slots}", u32::from(!erase));
    }
    Ok(())
}

fn op_specs(
    cwd: &Path,
    files: &Files,
    scene: &Scene,
    op: &PaintOp,
    default_object: Option<&str>,
    slots: u32,
) -> Result<Vec<OpSpec>> {
    let _ = files;
    let objects = match op.object.as_deref().or(default_object) {
        Some(key) => Some(vec![usecase::find_object(scene, key)?]),
        None => None,
    };
    let actions = [
        op.despeckle.is_some(),
        op.grow.is_some(),
        op.shrink.is_some(),
        op.image.is_some(),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    if actions > 1 {
        bail!("give one of despeckle, grow, shrink, or image per op");
    }
    for s in op.only.iter().chain(&op.except).flatten() {
        check_slot(*s, slots, false)?;
    }
    let view = op
        .view
        .as_deref()
        .map(|v| {
            View::parse(v).with_context(|| {
                format!("view '{v}': use front, back, left, right, top, or bottom")
            })
        })
        .transpose()?;
    let frame = |width: u32, height: u32| -> Result<Option<ViewFrame>> {
        let Some(f) = &op.frame else {
            return Ok(None);
        };
        let view = view.context("frame needs view")?;
        if f.mm_per_px.is_nan() || f.mm_per_px <= 0.0 {
            bail!("frame mm_per_px must be above 0");
        }
        Ok(Some(ViewFrame {
            view,
            origin: exact::<2>(&f.origin, "frame origin")?,
            mm_per_px: f.mm_per_px,
            width,
            height,
        }))
    };
    let mut select = Select {
        z: op.z.as_deref().map(|v| exact::<2>(v, "z")).transpose()?,
        boxed: op
            .boxed
            .as_deref()
            .map(|v| exact::<6>(v, "box"))
            .transpose()?,
        facing: Facing::parse(op.facing.as_deref().unwrap_or("any"))?,
        sphere: op
            .sphere
            .as_deref()
            .map(|v| exact::<4>(v, "sphere"))
            .transpose()?,
        ellipsoid: op
            .ellipsoid
            .as_deref()
            .map(|v| exact::<6>(v, "ellipsoid"))
            .transpose()?,
        cylinder: op
            .cylinder
            .as_deref()
            .map(|v| exact::<7>(v, "cylinder"))
            .transpose()?,
        view: None,
        shell: match (op.shell, &op.shell_at) {
            (Some(_), Some(_)) => bail!("give shell or shell_at, not both"),
            (Some(n), None) => Some(ShellPick::Index(n)),
            (None, Some(p)) => Some(ShellPick::At(exact::<3>(p, "shell_at")?)),
            (None, None) => None,
        },
        fill: op
            .fill
            .as_ref()
            .map(|f| -> Result<painting::FillSpec> {
                Ok(painting::FillSpec {
                    seed: exact::<3>(&f.seed, "fill seed")?,
                    max_angle: f.max_angle.unwrap_or(30.0),
                    seed_angle: f.seed_angle.unwrap_or(75.0),
                    stop_at_paint: f.stop_at_paint.unwrap_or(true),
                })
            })
            .transpose()?,
        only: op.only.clone().unwrap_or_default(),
        except: op.except.clone().unwrap_or_default(),
    };
    let visible = match op.depth.as_deref() {
        None | Some("visible") => true,
        Some("through") => false,
        Some(other) => bail!("depth '{other}': use visible or through"),
    };
    let view_select = |shape: ViewShape| -> Result<ViewSelect> {
        Ok(ViewSelect {
            view: view.context("polygon, image, depth, depth_range, and max_angle need view")?,
            shape,
            visible,
            depth_range: op
                .depth_range
                .as_deref()
                .map(|v| exact::<2>(v, "depth_range"))
                .transpose()?,
            max_angle: op.max_angle,
        })
    };
    let wants_view = view.is_some()
        || op.polygon.is_some()
        || op.depth.is_some()
        || op.depth_range.is_some()
        || op.max_angle.is_some();
    // Support or seam paint instead of a slot.
    let other = match (&op.supports, &op.seam) {
        (Some(_), Some(_)) => bail!("give supports or seam, not both"),
        (Some(v), None) => Some((painting::Layer::Supports, v.as_str())),
        (None, Some(v)) => Some((painting::Layer::Seam, v.as_str())),
        (None, None) => None,
    };
    let layer = other.map_or(painting::Layer::Color, |(l, _)| l);
    let spec = |kind: OpKind| OpSpec {
        objects: objects.clone(),
        layer,
        kind,
        subdivide: op.subdivide,
    };
    if let Some((layer, value)) = other {
        if op.slot.is_some()
            || op.despeckle.is_some()
            || op.grow.is_some()
            || op.shrink.is_some()
            || op.image.is_some()
            || !select.only.is_empty()
            || !select.except.is_empty()
        {
            bail!(
                "{} paint takes a selection only: no slot, image, only, except, despeckle, grow, or shrink",
                layer.name()
            );
        }
        let state = match value {
            "enforce" => painting::ENFORCE,
            "block" => painting::BLOCK,
            "none" => 0,
            other => bail!("{}: '{other}': use enforce, block, or none", layer.name()),
        };
        if wants_view {
            let shape = match &op.polygon {
                None => ViewShape::Everything,
                Some(points) => {
                    let frame = frame(0, 0)?;
                    ViewShape::Polygon(
                        points
                            .iter()
                            .map(|p| {
                                let [x, y] = exact::<2>(p, "a polygon point")?;
                                Ok(match &frame {
                                    Some(f) => f.to_view(x, y),
                                    None => [x, y],
                                })
                            })
                            .collect::<Result<Vec<_>>>()?,
                    )
                }
            };
            select.view = Some(view_select(shape)?);
        }
        // `none` alone clears the whole layer.
        if select.is_empty() && state != 0 {
            bail!(
                "say where to paint {}: facing, z, box, a solid, view, shell, or fill",
                layer.name()
            );
        }
        return Ok(vec![spec(OpKind::Paint {
            slot: state,
            select,
        })]);
    }
    if let Some(area) = op.despeckle {
        if op.slot.is_some() || !select.is_empty() || wants_view {
            bail!("despeckle takes only object");
        }
        if area.is_nan() || area <= 0.0 {
            bail!("despeckle is an area in mm² above 0");
        }
        return Ok(vec![spec(OpKind::Despeckle { area })]);
    }
    if let Some(image) = &op.image {
        if op.slot.is_some() || op.polygon.is_some() {
            bail!("an image op takes its slots from palette, and no polygon");
        }
        let palette = op
            .palette
            .as_ref()
            .context("an image op needs palette: colour to slot, for example {\"#ff0000\": 4}")?;
        let path = if Files::is_memory(image) {
            bail!("image is a PNG file, not a memory project");
        } else {
            place(cwd, image)
        };
        let bytes =
            std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let picture = slicecraft_render::read_png(&bytes)
            .with_context(|| format!("in {}", path.display()))?;
        let frame = frame(picture.width, picture.height)?.context(
            "an image op needs frame (origin and mm_per_px, as mesh_render reports them)",
        )?;
        let mut colors = Vec::new();
        for (text, slot) in palette {
            check_slot(*slot, slots, true)?;
            let c = Color::parse(text).map_err(anyhow::Error::msg)?;
            colors.push((c.0, *slot));
        }
        if colors.len() > 250 {
            bail!("palette has more than 250 colours");
        }
        let tolerance = i32::try_from(op.tolerance.unwrap_or(24)).unwrap_or(255);
        let labels: Vec<u8> = picture
            .rgb
            .chunks_exact(3)
            .map(|px| {
                colors
                    .iter()
                    .enumerate()
                    .map(|(i, (c, _))| {
                        let d = (0..3)
                            .map(|k| (i32::from(px[k]) - i32::from(c[k])).abs())
                            .max()
                            .unwrap_or(0);
                        (d, i)
                    })
                    .filter(|(d, _)| *d <= tolerance)
                    .min()
                    .map_or(255, |(_, i)| i as u8)
            })
            .collect();
        let labels = std::sync::Arc::new(labels);
        let mut out = Vec::new();
        for (i, (_, slot)) in colors.iter().enumerate() {
            let mut sel = select.clone();
            sel.view = Some(view_select(ViewShape::Labels {
                frame,
                labels: labels.clone(),
                label: i as u8,
            })?);
            out.push(spec(OpKind::Paint {
                slot: *slot,
                select: sel,
            }));
        }
        return Ok(out);
    }
    if wants_view {
        let shape = match &op.polygon {
            None => ViewShape::Everything,
            Some(points) => {
                let frame = frame(0, 0)?;
                let pts = points
                    .iter()
                    .map(|p| {
                        let [x, y] = exact::<2>(p, "a polygon point")?;
                        Ok(match &frame {
                            Some(f) => f.to_view(x, y),
                            None => [x, y],
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                ViewShape::Polygon(pts)
            }
        };
        select.view = Some(view_select(shape)?);
    } else if op.frame.is_some() {
        bail!("frame needs view and polygon or image");
    }
    if let Some(d) = op.grow.or(op.shrink) {
        let slot = op.slot.context("grow and shrink need slot")?;
        check_slot(slot, slots, false)?;
        if d.is_nan() || d <= 0.0 {
            bail!("grow and shrink take a distance in mm above 0");
        }
        let kind = if op.grow.is_some() {
            OpKind::Grow {
                slot,
                distance: d,
                select,
            }
        } else {
            OpKind::Shrink {
                slot,
                distance: d,
                select,
            }
        };
        return Ok(vec![spec(kind)]);
    }
    let slot = op
        .slot
        .context("give slot (0 erases), or despeckle, grow, shrink, or image")?;
    check_slot(slot, slots, true)?;
    if select.is_empty() {
        bail!("say what to paint: z, box, facing, sphere, ellipsoid, cylinder, view, shell, shell_at, fill, only, or except");
    }
    Ok(vec![spec(OpKind::Paint { slot, select })])
}

fn paint_text(r: &PaintReport) -> String {
    let mut out = String::new();
    for o in &r.ops {
        out.push_str(&format!(
            "op {} {}: {} triangle(s) painted whole, {} split at the edge, {:.1} mm² changed{}\n",
            o.op,
            o.painted,
            o.whole,
            o.split,
            o.area,
            if o.kept > 0 {
                format!(", {} with older split paint left alone", o.kept)
            } else {
                String::new()
            }
        ));
    }
    for a in &r.slots {
        out.push_str(&format!("slot {}: {:.1} mm² of surface\n", a.slot, a.area));
    }
    for w in &r.warnings {
        out.push_str(&format!("warning: {w}\n"));
    }
    out
}

pub fn paint(cwd: &Path, files: &Files, args: &PaintArgs) -> Outcome {
    Outcome::from_result((|| {
        files.guard(cwd, &args.output, &[&args.input])?;
        let mut project = files.project(cwd, &args.input)?;
        let ops = paint_ops(cwd, files, &project, args)?;
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let local = painting::PaintCache::default();
        let cache = files.paint_cache().unwrap_or(&local);
        let mut r: PaintReport = painting::paint(&mut project.package.scene, &ops, threads, cache)?;
        if r.ops.iter().all(|o| o.whole + o.split == 0) {
            bail!("nothing changed: no triangle matched, or they already had those slots");
        }
        let machine = fdm_machine(cwd, &project)?;
        if let Some(m) = fit_tower(&mut project, &machine)? {
            r.warnings.push(m);
        }
        let note = files.write(cwd, project, &args.output, Compression::Normal)?;
        let text = paint_text(&r);
        Ok(Outcome::data(serde_json::to_value(&r)?, text).after(&note))
    })())
}

pub fn save(cwd: &Path, files: &Files, args: &SaveArgs) -> Outcome {
    Outcome::from_result((|| {
        if Files::is_memory(&args.output) {
            bail!("fdm_save writes a file: give a .3mf (or .stl) path as output");
        }
        files.guard(cwd, &args.output, &[&args.input])?;
        let compression =
            super::files::parse_compression(args.compression.as_deref().unwrap_or("normal"))?;
        let project = files.project(cwd, &args.input)?;
        let triangles = project.package.scene.triangles();
        let note = files.write(cwd, project, &args.output, compression)?;
        files.saved(&args.input);
        Ok(Outcome::text(format!(
            "{} saved: {triangles} triangles\n",
            Files::shown(cwd, &args.input)
        ))
        .after(&note))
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

pub fn slice(cwd: &Path, files: &Files, args: &SliceArgs) -> Outcome {
    Outcome::from_result((|| {
        let input = place(cwd, &args.input);
        let memory = Files::is_memory(&args.input);
        let output = match &args.output {
            Some(o) => place(cwd, o),
            None if memory => bail!("give output: {} is a memory project", args.input.display()),
            None => input.with_extension("gcode"),
        };
        files.guard(cwd, &output, &[&args.input])?;
        let project = files.project(cwd, &args.input)?;
        let shown = Files::shown(cwd, &args.input);
        if orca::config(&project)?.is_none() {
            bail!("{shown} has no slicer settings: give it settings with fdm_settings (a template or nozzle) first");
        }
        // The slicer refuses such a plate without naming the object.
        let machine = fdm_machine(cwd, &project)?;
        let blocking = check::blocking(&project.package.scene.outline(), machine.volume);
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
        // A memory project goes to the slicer as a file only it reads: no
        // pictures, light compression.
        let model = if memory {
            let dir = scratch.join("model");
            std::fs::create_dir_all(&dir)?;
            let path = dir.join("project.3mf");
            orca::write(&project, &path, None, &application()?, Compression::Fast)?;
            path
        } else {
            input.clone()
        };
        let started = Instant::now();
        let run = slicer.slice(
            &model,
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
            let (picture, _) = render_scene(
                &project.package.scene,
                &project.filaments,
                machine.thumbnail().0,
                &SoftwareRenderer::default(),
                None,
            );
            let png = preview_png(&picture)?;
            let reader = BufReader::with_capacity(1 << 20, File::open(source)?);
            let out = BufWriter::with_capacity(
                1 << 20,
                File::create(&output)
                    .with_context(|| format!("cannot write {}", output.display()))?,
            );
            usecase::add_thumbnail(reader, out, &png, machine.thumbnail())?;
        } else {
            std::fs::copy(source, &output)
                .with_context(|| format!("cannot write {}", output.display()))?;
        }
        let mut summary = GcodeSummary::default();
        for line in BufReader::new(File::open(&output)?).lines() {
            summary.line(&line?);
        }
        summary.finish();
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
    if let Some(g) = s.support_g.filter(|g| *g > 0.0) {
        let slots: Vec<String> = s
            .support_mm
            .iter()
            .enumerate()
            .filter(|(_, mm)| **mm > 0.0)
            .map(|(i, mm)| format!("slot {} {:.2} m", i + 1, mm / 1000.0))
            .collect();
        out.push_str(&format!("  supports {g:.2} g ({})\n", slots.join(", ")));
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

pub fn thumbnail(cwd: &Path, files: &Files, args: &ThumbnailArgs) -> Outcome {
    Outcome::from_result((|| {
        let gcode = place(cwd, &args.gcode);
        let project = files.project(cwd, &args.model)?;
        let size = match args.size {
            Some(size) => size,
            None => fdm_machine(cwd, &project)?.thumbnail().0,
        }
        .clamp(16, 512);
        let (picture, _) = render_scene(
            &project.package.scene,
            &project.filaments,
            size,
            &SoftwareRenderer::default(),
            None,
        );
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
    fn stock_filament_names_follow_the_printers_presets() {
        let catalog = printer::Catalog::built_in();
        let mut m = catalog
            .find("centauri-carbon-2")
            .unwrap()
            .fdm()
            .unwrap()
            .clone();
        assert_eq!(stock_filament_name(&m, "PETG"), "Elegoo PETG @ECC2");
        m.slicer_filament = "Generic PLA".into();
        assert_eq!(stock_filament_name(&m, "PETG"), "Generic PETG");
        assert!(names_material("Generic PETG", "petg"));
        assert!(names_material("Elegoo PETG Pro @ECC2", "PETG"));
        assert!(!names_material("Elegoo PLA-CF @ECC2", "PLA"));
    }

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
