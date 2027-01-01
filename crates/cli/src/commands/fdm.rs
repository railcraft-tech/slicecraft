//! `fdm project`, `fdm settings`, `fdm info`, `fdm assign`, `fdm edit`,
//! `fdm paint`, `fdm slice`, `fdm thumbnail`.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::{Deserialize, Serialize};
use slicecraft_application::config::Config as AppConfig;
use slicecraft_application::fdm::changes::{self, Baseline, Change, Owner};
use slicecraft_application::fdm::edit::{self as edits, Edit};
use slicecraft_application::fdm::ops::{self, PaintOp};
use slicecraft_application::fdm::paint::{self as painting, Facing, OpSpec};
use slicecraft_application::fdm::presets::{self, StockChoice};
use slicecraft_application::fdm::settings::{
    self, Setting, SettingDiff, SupportChoice, SupportKind,
};
use slicecraft_application::fdm::spec::{self, ObjectSpec, PartSpec};
use slicecraft_application::fdm::{self as usecase, check, PaintReport};
use slicecraft_application::ports::FdmSlicer;
use slicecraft_application::task::Task;
use slicecraft_domain::fdm::gcode::GcodeSummary;
use slicecraft_domain::fdm::{Color, Filament};
use slicecraft_domain::printer::{self, FdmMachine, Printer};
use slicecraft_domain::resin::Preview;
use slicecraft_domain::scene::{Object, ObjectInfo, Part, PartKind, Scene};
use slicecraft_domain::view::ViewFrame;
use slicecraft_formats::mesh_file::MeshFormat;
use slicecraft_formats::orca::{self, Project};
use slicecraft_orca::OrcaSlicer;
use slicecraft_render::{downscale, preview_png, render_items, Item, SoftwareRenderer};

use super::args::{self, one_of, OutputFormat};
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
    /// Supports for the whole plate; the manual kinds only where support paint enforces them.
    #[arg(long, value_parser = one_of::<SupportKind>(args::SUPPORT_KINDS))]
    pub supports: Option<SupportKind>,
    /// Supports for overhangs flatter than this many degrees from horizontal.
    #[arg(long)]
    pub support_angle: Option<f64>,
    /// Supports only from the bed, never standing on the model.
    #[arg(long, num_args = 0..=1, default_missing_value = "true")]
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
    #[arg(long, value_parser = one_of::<edits::Frame>(args::FRAMES))]
    pub frame: Option<edits::Frame>,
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
    /// Only triangles facing this way.
    #[arg(long, value_parser = one_of::<Facing>(args::FACINGS))]
    pub facing: Option<Facing>,
    /// Split edge triangles down to this many mm; defaults to a quarter of the region.
    #[arg(long)]
    pub subdivide: Option<f64>,
    /// Ops applied in order, later over earlier, as JSON objects (see the tool's schema).
    #[arg(long = "op", value_name = "JSON", value_parser = parse_op_json)]
    #[serde(default)]
    pub ops: Vec<PaintOp>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

fn parse_op_json(text: &str) -> Result<PaintOp, String> {
    serde_json::from_str(text).map_err(|e| format!("op JSON: {e}"))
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
    #[arg(long, value_parser = one_of::<Compression>(args::COMPRESSIONS))]
    pub compression: Option<Compression>,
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

/// The installed slicer, or `None`. A server keeps it between calls, and
/// reads its presets again when it or they changed.
pub(crate) fn slicer() -> Result<Option<Arc<OrcaSlicer>>> {
    static KNOWN: Mutex<Option<Arc<OrcaSlicer>>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    *known = OrcaSlicer::find_again(known.take())?;
    Ok(known.clone())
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
    /// Settings that are not as in the presets the project names. Missing
    /// when the slicer or those presets are not installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<Change>>,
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

/// A project's settings against the presets it names.
enum Compared {
    With(settings::Config, Baseline),
    /// No settings, no slicer, or one that does not have the presets.
    Nothing,
    /// The slicer has them but did not give their values; why.
    Failed(String),
}

fn compared(project: &Project, task: &Task) -> Result<Compared> {
    let (Some(config), Some(slicer)) = (orca::config(project)?, slicer()?) else {
        return Ok(Compared::Nothing);
    };
    let baseline = Baseline::of(slicer.as_ref(), &config, task);
    // Stopped by the caller ends the command. A slicer that will not run
    // does not: the project is as good as without one, and says so.
    task.check()?;
    Ok(match baseline {
        Ok(Some(b)) => Compared::With(config, b),
        Ok(None) => Compared::Nothing,
        Err(e) => {
            // A slicer's own message may take several lines.
            let why = format!("{e:#}");
            let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
            Compared::Failed(format!(
                "the slicer did not give the presets' own values ({why}), so changed settings cannot be told from them; the slicer's window may open the project with the presets' values instead"
            ))
        }
    })
}

/// List what the project's settings change about its presets, so that the
/// slicer's window opens the project with them (see `fdm::changes`).
/// Returns what to say after the write's own note.
pub(crate) fn record_changes(project: &mut Project, task: &Task) -> Result<String> {
    match compared(project, task)? {
        Compared::With(mut config, baseline) => {
            baseline.record(&mut config);
            orca::set_config(project, &config)?;
            Ok(String::new())
        }
        Compared::Nothing => Ok(String::new()),
        Compared::Failed(why) => Ok(format!("warning: {why}\n")),
    }
}

/// The warning for a project whose changed settings the slicer's window
/// would replace with the presets' values.
fn unlisted_warning(project: &Project, task: &Task) -> Result<Option<String>> {
    let (config, baseline) = match compared(project, task)? {
        Compared::With(config, baseline) => (config, baseline),
        Compared::Nothing => return Ok(None),
        Compared::Failed(why) => return Ok(Some(why)),
    };
    let lost = baseline.unlisted(&config);
    if lost.is_empty() {
        return Ok(None);
    }
    // One setting may differ in several slots.
    let keys: BTreeSet<&str> = lost.iter().map(|c| c.key.as_str()).collect();
    let shown = keys.iter().take(12).copied().collect::<Vec<_>>().join(", ");
    let more = keys.len().saturating_sub(12);
    Ok(Some(format!(
        "{} setting(s) differ from the presets but the project does not list them as changed, so the slicer's window opens it with the presets' values instead: {shown}{}. To keep them, write the project again (fdm_save); to go back to the presets, use fdm_settings with nozzle, and keep for the settings you want",
        keys.len(),
        if more > 0 { format!(" and {more} more") } else { String::new() }
    )))
}

fn report(
    project: &Project,
    machine: &FdmMachine,
    extra: Vec<String>,
    task: &Task,
) -> Result<ProjectReport> {
    let scene = &project.package.scene;
    let config = orca::config(project)?;
    let paint = painting::paint_counts(scene);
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
        changes: match compared(project, task)? {
            Compared::With(config, baseline) => Some(baseline.changes(&config)),
            Compared::Nothing | Compared::Failed(_) => None,
        },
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
        painted: paint.slots,
        paint_summary: None,
        other_paint: paint.other,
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

/// Changed settings, a line each, as many as a reader wants to see.
fn changes_text(changes: &[Change]) -> String {
    const SHOWN: usize = 40;
    if changes.is_empty() {
        return "settings as in the presets\n".into();
    }
    let mut out = String::from("changed from the presets:\n");
    // A start G-code is a page of text.
    let short = |v: &str| {
        let line = v.replace(['\n', '\r'], " ");
        match line.char_indices().nth(60) {
            Some((end, _)) => format!("{}...", &line[..end]),
            None => line,
        }
    };
    for c in changes.iter().take(SHOWN) {
        let of = match (c.of, c.slot) {
            (Owner::Process, _) => "process".to_string(),
            (Owner::Printer, _) => "printer".into(),
            (Owner::Filament, slot) => format!("slot {}", slot.unwrap_or(1)),
        };
        out.push_str(&format!(
            "  {of}: {} = {} (preset {})\n",
            c.key,
            short(&c.value),
            short(&c.preset)
        ));
    }
    if changes.len() > SHOWN {
        out.push_str(&format!(
            "  and {} more (format json lists them)\n",
            changes.len() - SHOWN
        ));
    }
    out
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
    if let Some(changes) = &r.changes {
        out.push_str(&changes_text(changes));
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

fn deliver(files: &Files, r: &ProjectReport, json: bool, notes: &str) -> Result<Outcome> {
    Ok(files.report(r, json, || report_text(r))?.after(notes))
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

/// Where a project's settings come from, and what that changed.
struct SettingsChoice<'a> {
    template: Option<&'a Path>,
    nozzle: Option<f64>,
    process: Option<&'a str>,
    /// slicecraft.yaml's `fdm.bed_type`.
    bed_type: Option<&'a str>,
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
    task: &Task,
) -> Result<(String, Vec<String>)> {
    let mut warnings = Vec::new();
    let slicer = slicer()?;
    let source;
    if let Some(template) = choice.template {
        orca::adopt_template(project, template)?;
        source = format!("from the template {}", template.display());
        let config = orca::config(project)?.unwrap_or_default();
        if let Some(n) = choice.nozzle {
            let has = config
                .get("nozzle_diameter")
                .map(settings::text)
                .unwrap_or_default();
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
        let filaments = presets::pad(choice.filaments, highest_slot(&project.package.scene));
        let Some(slicer) = slicer else {
            project.package.remove_attachment(orca::PROJECT_SETTINGS);
            warnings.push(
                "no ElegooSlicer or OrcaSlicer is installed (or SLICECRAFT_SLICER set), so the project has no settings: give a template, or open it with the printer and filaments chosen".into(),
            );
            project.filaments = filaments;
            return Ok(("none".into(), warnings));
        };
        let stock = presets::stock_config(
            slicer.as_ref(),
            machine,
            &StockChoice {
                nozzle: choice.nozzle,
                process: choice.process,
                bed_type: choice.bed_type,
                filaments,
                filaments_given: choice.filaments_given,
            },
            task,
        )?;
        orca::set_config(project, &stock.config)?;
        return Ok((
            format!("stock presets: {}, {}", stock.printer, stock.process),
            stock.warnings,
        ));
    }
    if !choice.filaments.is_empty() {
        let mut config = orca::config(project)?.unwrap_or_default();
        warnings.extend(match &slicer {
            Some(slicer) => {
                let (lookup, known) = presets::filament_lookup(slicer.as_ref(), machine);
                settings::set_filaments(&mut config, &choice.filaments, &lookup, &known)
            }
            None => settings::set_filaments(&mut config, &choice.filaments, &|_| None, &[]),
        });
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
                bed_type: config.fdm.bed_type.as_deref(),
                filaments,
                filaments_given: !args.filament.is_empty(),
            },
            keep_own,
            files.task(),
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
        let mut r = report(&project, &machine, warnings, files.task())?;
        r.settings_source = Some(source);
        let note = files.write(cwd, project, &output, Compression::Normal)?;
        deliver(files, &r, args.format.is_json(), &note)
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
        let support_set = SupportChoice {
            kind: args.supports,
            angle: args.support_angle,
            on_plate_only: args.support_on_plate_only,
            slot: args.support_slot,
            interface_slot: args.interface_slot,
        }
        .settings(slots_of(&config, &project))?;
        let set = args
            .set
            .iter()
            .map(|p| settings::parse_pair(p))
            .collect::<Result<Vec<_>>>()?;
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
                bed_type: config.fdm.bed_type.as_deref(),
                filaments,
                filaments_given: !args.filament.is_empty(),
            },
            keep_own,
            files.task(),
        )?;
        let mut warnings = warnings;
        // The slicer's window trusts only settings listed as changed. Writing
        // works the list out from the presets where they are installed.
        let named: Vec<&str> = args
            .keep
            .iter()
            .map(String::as_str)
            .chain(support_set.iter().map(|(k, _)| *k))
            .chain(set.iter().map(|(k, _)| *k))
            .collect();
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
            let pairs = support_set.iter().map(|(k, v)| (*k, v.as_str()));
            for (key, value) in pairs.chain(set.iter().copied()) {
                warnings.extend(settings::set(&mut config, key, value));
            }
            orca::set_config(&mut project, &config)?;
        }
        if let (false, Some(mut config)) = (named.is_empty(), orca::config(&project)?) {
            changes::mark(&mut config, named);
            orca::set_config(&mut project, &config)?;
        }
        // A tower the caller placed stays where it was put.
        if !args.set.iter().any(|p| p.starts_with("wipe_tower_")) {
            warnings.extend(fit_tower(&mut project, &machine)?);
        }
        let mut r = report(&project, &machine, warnings, files.task())?;
        r.settings_source = Some(source);
        let note = files.write(cwd, project, output, Compression::Normal)?;
        deliver(files, &r, args.format.is_json(), &note)
    })())
}

/// [`project_machine`] with slicecraft.yaml from `cwd`.
fn fdm_machine(cwd: &Path, project: &Project) -> Result<FdmMachine> {
    project_machine(&load_config(cwd)?, project)
}

pub fn info(cwd: &Path, files: &Files, args: &InfoArgs) -> Outcome {
    Outcome::from_result((|| {
        let project = files.project(cwd, &args.input)?;
        let machine = fdm_machine(cwd, &project)?;
        let mut r = report(&project, &machine, Vec::new(), files.task())?;
        if !r.painted.is_empty() {
            r.paint_summary = Some(painting::paint_summary(&project.package.scene));
        }
        let config = orca::config(&project)?;
        r.warnings.extend(check::support_warnings(
            &project.package.scene,
            config.as_ref(),
        ));
        r.warnings.extend(unlisted_warning(&project, files.task())?);
        if let Some(other) = &args.diff {
            let other = files.project(cwd, other)?;
            let a = orca::config(&project)?.unwrap_or_default();
            let b = orca::config(&other)?.unwrap_or_default();
            r.diff = Some(settings::diff(&a, &b));
        }
        deliver(files, &r, args.format.is_json(), "")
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
        let frame = args.frame.unwrap_or_default();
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
        let scope = match slicer()? {
            Some(slicer) => presets::key_scope(slicer.as_ref())?,
            None => None,
        };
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
        let r = report(&project, &machine, warnings, files.task())?;
        let note = files.write(cwd, project, output, Compression::Normal)?;
        let notes = format!(
            "{}{note}",
            done.iter().map(|d| format!("{d}\n")).collect::<String>()
        );
        deliver(files, &r, args.format.is_json(), &notes)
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

/// Ops from `fdm_paint` arguments, checked against the project.
fn paint_ops(cwd: &Path, project: &Project, args: &PaintArgs) -> Result<Vec<OpSpec>> {
    let mut list: Vec<PaintOp> = Vec::new();
    if args.slot.is_some() || args.z.is_some() || args.boxed.is_some() || args.facing.is_some() {
        list.push(PaintOp {
            slot: Some(args.slot.context("give slot with z, box, or facing")?),
            z: args
                .z
                .as_deref()
                .map(|t| numbers::<2>(t, '-', "z FROM-TO").map(Vec::from))
                .transpose()?,
            boxed: args
                .boxed
                .as_deref()
                .map(|t| numbers::<6>(t, ',', "box").map(Vec::from))
                .transpose()?,
            facing: args.facing,
            subdivide: args.subdivide,
            ..PaintOp::default()
        });
    }
    list.extend(args.ops.iter().cloned());
    if list.is_empty() {
        bail!("say what to paint: slot with z, box, or facing, or ops");
    }
    checked_ops(cwd, project, &list, args.object.as_deref())
}

/// `list` checked against the project, its label pictures read.
pub(crate) fn checked_ops(
    cwd: &Path,
    project: &Project,
    list: &[PaintOp],
    object: Option<&str>,
) -> Result<Vec<OpSpec>> {
    let slots = slots_of(&load_config(cwd)?, project).min(slicecraft_domain::fdm::paint::MAX_STATE);
    let picture = |image: &Path| {
        if Files::is_memory(image) {
            bail!("image is a PNG file, not a memory project");
        }
        let path = place(cwd, image);
        let bytes =
            std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
        slicecraft_render::read_png(&bytes).with_context(|| format!("in {}", path.display()))
    };
    ops::specs(
        list,
        &ops::Context {
            scene: &project.package.scene,
            object,
            slots,
            picture: &picture,
        },
    )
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
        // The project, and the label pictures the ops read.
        let read: Vec<&Path> = std::iter::once(&args.input)
            .chain(args.ops.iter().filter_map(|op| op.image.as_ref()))
            .map(PathBuf::as_path)
            .collect();
        files.guard(cwd, &args.output, &read)?;
        let mut project = files.project(cwd, &args.input)?;
        let ops = paint_ops(cwd, &project, args)?;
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
        Ok(files
            .report(&r, args.format.is_json(), || paint_text(&r))?
            .after(&note))
    })())
}

pub fn save(cwd: &Path, files: &Files, args: &SaveArgs) -> Outcome {
    Outcome::from_result((|| {
        if Files::is_memory(&args.output) {
            bail!("fdm_save writes a file: give a .3mf (or .stl) path as output");
        }
        files.guard(cwd, &args.output, &[&args.input])?;
        let compression = args.compression.unwrap_or_default();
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
        let mut plate_warnings = report(&project, &machine, Vec::new(), files.task())?.warnings;
        plate_warnings.extend(unlisted_warning(&project, files.task())?);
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
            files.task(),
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
        // Beside its name first: a failure leaves an earlier file as it was.
        let (pending, file) = slicecraft_formats::mesh_file::Pending::create(&output)?;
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
            let out = BufWriter::with_capacity(1 << 20, file);
            usecase::add_thumbnail(reader, out, &png, machine.thumbnail())?;
        } else {
            let mut file = file;
            std::io::copy(&mut File::open(source)?, &mut file)
                .with_context(|| format!("cannot write {}", output.display()))?;
        }
        pending.commit()?;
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
        let outcome = files.report(&r, args.format.is_json(), || slice_text(&r))?;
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
        let input = BufReader::with_capacity(
            1 << 20,
            File::open(&gcode).with_context(|| format!("cannot open {}", gcode.display()))?,
        );
        let (pending, file) = slicecraft_formats::mesh_file::Pending::create(&gcode)?;
        let out = BufWriter::with_capacity(1 << 20, file);
        usecase::add_thumbnail(input, out, &png, (size, size))?;
        pending.commit()?;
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
