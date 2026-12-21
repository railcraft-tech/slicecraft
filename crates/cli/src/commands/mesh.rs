//! `mesh info`, `mesh size`, `mesh transform`, `mesh scale`, `mesh convert`,
//! `mesh render`.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::Deserialize;
use slicecraft_application::mesh::{self, Step};
use slicecraft_domain::printer::{self, Printer};
use slicecraft_domain::resize::Resize;
use slicecraft_domain::units::{parse_mm, parse_vec3};
use slicecraft_domain::view::ViewFrame;
use slicecraft_render::{draw_grid, preview_png, SoftwareRenderer, View};

use super::args::OutputFormat;
use super::fdm::PaintOp;
use super::files::{Compression, Files};
use super::output::{place, MediaType, Outcome, Target};

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InfoArgs {
    /// An STL or 3MF file (in scripts, also mem:NAME).
    pub input: PathBuf,
    /// Overhangs: downward faces flatter than this many degrees from horizontal. Defaults to 30.
    #[arg(long)]
    pub overhang_angle: Option<f64>,
    /// Slice each object for cavities: empty space closed in on every side, which traps resin.
    #[arg(long)]
    #[serde(default)]
    pub cavities: bool,
    /// Layer height and pixel of the cavity check, mm. Defaults to 0.05.
    #[arg(long)]
    pub cavity_resolution: Option<f64>,
    /// Cavities smaller than this, mm³, are only counted. Defaults to 0.01.
    #[arg(long)]
    pub min_cavity: Option<f64>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformArgs {
    /// An STL or 3MF file.
    pub input: PathBuf,
    /// The new file, .stl or .3mf. It must differ from the input.
    #[arg(short, long)]
    pub output: PathBuf,
    /// Steps in order: scale=2 or scale=1,1,2; rotate=0,0,90 (degrees);
    /// translate=10,0,0 (mm); mirror=x; center or center=X,Y; drop.
    #[arg(long = "step", value_name = "STEP")]
    #[serde(default)]
    pub step: Vec<String>,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeArgs {
    /// An STL or 3MF file (in scripts, also mem:NAME).
    pub input: PathBuf,
    /// Check the fit against this printer. Defaults to slicecraft.yaml's FDM printer for a project with slicer settings, its resin printer otherwise.
    #[arg(long)]
    pub printer: Option<String>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScaleArgs {
    /// An STL or 3MF file (in scripts, also mem:NAME).
    pub input: PathBuf,
    /// The new .stl or .3mf (in scripts, also mem:NAME). It must differ from the input.
    #[arg(short, long)]
    pub output: PathBuf,
    /// A factor: 1.5 or 150%; X,Y,Z factors change proportions.
    #[arg(long, allow_hyphen_values = true)]
    #[serde(default, deserialize_with = "super::args::text_or_number")]
    pub scale: Option<String>,
    /// Width along X, mm; the other sides follow.
    #[arg(long)]
    pub width: Option<f64>,
    /// Depth along Y, mm; the other sides follow.
    #[arg(long)]
    pub depth: Option<f64>,
    /// Height along Z, mm; the other sides follow.
    #[arg(long)]
    pub height: Option<f64>,
    /// The longest side, mm.
    #[arg(long)]
    pub longest: Option<f64>,
    /// The largest size that fits a box X,Y,Z (mm), or bed: the printer's.
    #[arg(long)]
    pub fit: Option<String>,
    /// OBJECT or OBJECT/PART, by index or name; each is scaled alone. None: the whole model.
    #[arg(long)]
    #[serde(default)]
    pub target: Vec<String>,
    /// Scale the targets as one group.
    #[arg(long)]
    pub together: Option<bool>,
    /// bottom (objects, the whole model) or center (parts): the point that stays.
    #[arg(long)]
    pub pivot: Option<String>,
    /// Arrange the objects on the bed afterwards.
    #[arg(long)]
    pub arrange: Option<bool>,
    /// The printer for fit bed and the fit check; defaults as in mesh size.
    #[arg(long)]
    pub printer: Option<String>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConvertArgs {
    /// An STL or 3MF file.
    pub input: PathBuf,
    /// The new file, .stl or .3mf.
    #[arg(short, long)]
    pub output: PathBuf,
    /// Only this object or part, OBJECT or OBJECT/PART by index or name, whatever its type.
    #[arg(long)]
    pub part: Option<String>,
    /// Coordinates of a part written alone: plate (default) or object, its object's source file.
    #[arg(long)]
    pub frame: Option<String>,
    /// printed (default: STL gets printed parts only) or all (modifiers and blockers too).
    #[arg(long)]
    pub parts: Option<String>,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderArgs {
    /// An STL or 3MF file (in scripts, also mem:NAME).
    pub input: PathBuf,
    /// PNG file. inline returns the picture in the response. Defaults to <name>-<view>.png.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// iso, top, bottom, front, back, left, or right. Defaults to iso.
    #[arg(long)]
    pub view: Option<String>,
    /// Square picture side in pixels. Defaults to 512.
    #[arg(long)]
    pub size: Option<u32>,
    /// View coordinates U,V (mm) of the picture's top-left corner; with mm_per_px, fixes the frame.
    #[arg(long, value_delimiter = ',', allow_hyphen_values = true)]
    pub origin: Option<Vec<f64>>,
    /// Millimetres per pixel; with origin, fixes the frame.
    #[arg(long)]
    pub mm_per_px: Option<f64>,
    /// Draw a millimetre grid with labels every this many mm.
    #[arg(long)]
    pub grid: Option<f64>,
    /// colors (default), supports (support paint), seam (seam paint), or overhangs.
    #[arg(long)]
    pub show: Option<String>,
    /// With show overhangs: faces flatter than this many degrees from horizontal. Defaults to 30.
    #[arg(long)]
    pub overhang_angle: Option<f64>,
    /// fdm_paint ops to show as if applied, without changing the input (JSON objects).
    #[arg(long = "paint", value_name = "JSON", value_parser = parse_paint_op)]
    #[serde(default)]
    pub paint: Vec<PaintOp>,
}

fn parse_paint_op(text: &str) -> Result<PaintOp, String> {
    serde_json::from_str(text).map_err(|e| format!("paint op JSON: {e}"))
}

pub fn parse_step(text: &str) -> Result<Step> {
    let (name, value) = match text.split_once('=') {
        Some((n, v)) => (n.trim(), Some(v.trim())),
        None => (text.trim(), None),
    };
    let need =
        || value.with_context(|| format!("step '{name}' needs a value, for example {name}=1,2,3"));
    Ok(match name {
        "scale" => {
            let v = need()?;
            if v.contains(',') {
                Step::Scale(parse_vec3(v).map_err(anyhow::Error::msg)?)
            } else {
                let f: f64 = v
                    .trim_end_matches('%')
                    .parse()
                    .with_context(|| format!("scale '{v}'"))?;
                let f = if v.ends_with('%') { f / 100.0 } else { f };
                Step::Scale([f; 3])
            }
        }
        "rotate" => Step::Rotate(parse_vec3(need()?).map_err(anyhow::Error::msg)?),
        "translate" | "move" => Step::Translate(parse_vec3(need()?).map_err(anyhow::Error::msg)?),
        "mirror" => {
            let v = need()?.to_ascii_lowercase();
            if v.is_empty() || !v.chars().all(|c| "xyz".contains(c)) {
                bail!("mirror takes axes, for example mirror=x or mirror=xz");
            }
            Step::Mirror([v.contains('x'), v.contains('y'), v.contains('z')])
        }
        "center" | "centre" => match value {
            None => Step::Center([0.0, 0.0]),
            Some(v) => {
                let parts: Vec<&str> = v.split(',').collect();
                if parts.len() != 2 {
                    bail!("center takes X,Y");
                }
                Step::Center([
                    parse_mm(parts[0]).map_err(anyhow::Error::msg)?,
                    parse_mm(parts[1]).map_err(anyhow::Error::msg)?,
                ])
            }
        },
        "drop" => Step::Drop,
        other => {
            bail!("unknown step '{other}'. Steps: scale, rotate, translate, mirror, center, drop")
        }
    })
}

pub fn info(cwd: &Path, files: &Files, args: &InfoArgs) -> Outcome {
    Outcome::from_result((|| {
        let scene = files.scene(cwd, &args.input)?;
        let mut report = mesh::report_at(&scene, args.overhang_angle.unwrap_or(30.0));
        if args.cavities {
            let step = args.cavity_resolution.unwrap_or(0.05);
            let min = args
                .min_cavity
                .unwrap_or(slicecraft_application::resin::cavities::MIN_VOLUME);
            if step.is_nan() || step <= 0.0 || !min.is_finite() || min < 0.0 {
                bail!("cavity_resolution must be above 0 and min_cavity 0 or more");
            }
            report.cavities = mesh::cavities(&scene, step, step, super::args::threads(None), min);
        } else if args.cavity_resolution.is_some() || args.min_cavity.is_some() {
            bail!("cavity_resolution and min_cavity need cavities: true");
        }
        Outcome::report(&report, args.format.is_json(), || {
            mesh::report_text(&report)
        })
    })())
}

pub fn transform(cwd: &Path, files: &Files, args: &TransformArgs) -> Outcome {
    Outcome::from_result((|| {
        files.guard(cwd, &args.output, &[&args.input])?;
        let steps = args
            .step
            .iter()
            .map(|s| parse_step(s))
            .collect::<Result<Vec<_>>>()?;
        // A 3MF is read as a project, so names, slots, part types, and the
        // slicer's settings come through, and is written back as one.
        let mut project = files.project(cwd, &args.input)?;
        mesh::transform(&mut project.package.scene, &steps);
        let report = mesh::report(&project.package.scene);
        let mut text = mesh::report_text(&report);
        for w in &project.warnings {
            text.push_str(&format!("warning: {w}\n"));
        }
        let note = files.write(cwd, project, &args.output, Compression::Normal)?;
        Ok(Outcome::data(serde_json::to_value(&report)?, text).after(&note))
    })())
}

/// What a model was made for: a slicer project's printer model and preset.
struct MadeFor<'a> {
    /// A project with slicer settings.
    project: bool,
    printer_model: Option<&'a str>,
    printer_preset: Option<&'a str>,
}

/// The printer sizes are checked against: the one named, else for a project
/// with slicer settings the printer they name (see `fdm::printer_of`) or
/// slicecraft.yaml's FDM printer, and its resin printer for anything else.
fn fit_printer(cwd: &Path, id: Option<&str>, made_for: MadeFor<'_>) -> Result<Printer> {
    let config = super::load_config(cwd)?;
    if id.is_none() && made_for.project {
        if let Some(p) =
            super::fdm::printer_of(&config, made_for.printer_model, made_for.printer_preset)
        {
            return Ok(p.clone());
        }
    }
    let id = id.map(str::to_string).unwrap_or_else(|| {
        if made_for.project {
            config
                .fdm
                .printer
                .clone()
                .unwrap_or_else(|| printer::DEFAULT_FDM.into())
        } else {
            config
                .resin
                .printer
                .clone()
                .unwrap_or_else(|| printer::DEFAULT_RESIN.into())
        }
    });
    Ok(config
        .printers
        .find(&id)
        .map_err(anyhow::Error::msg)?
        .clone())
}

/// The input as the first line of a report names it.
fn title(path: &Path) -> String {
    if Files::is_memory(path) {
        return path.display().to_string();
    }
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

pub fn size(cwd: &Path, files: &Files, args: &SizeArgs) -> Outcome {
    Outcome::from_result((|| {
        refuse_slice_file(&args.input)?;
        let read = files.outline(cwd, &args.input)?;
        let printer = fit_printer(
            cwd,
            args.printer.as_deref(),
            MadeFor {
                project: read.project,
                printer_model: read.printer_model.as_deref(),
                printer_preset: read.printer_preset.as_deref(),
            },
        )?;
        let report = mesh::size(&read.outline, Some(&printer));
        Outcome::report(&report, args.format.is_json(), || {
            mesh::size_text(&report, &title(&args.input))
        })
    })())
}

/// Slice files hold pictures of layers, not meshes.
fn refuse_slice_file(path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "goo" | "ctb" | "chitubox") {
        bail!(
            "{} is a slice file: its layers are pictures and cannot be measured or scaled. Use the STL or 3MF it was sliced from, then slice again",
            path.display()
        );
    }
    Ok(())
}

/// The one size `args` asks for.
fn resize_of(args: &ScaleArgs, printer: &Printer) -> Result<Resize> {
    let mut given: Vec<Resize> = Vec::new();
    if let Some(text) = &args.scale {
        let text = text.trim();
        given.push(if text.contains(',') {
            Resize::Factors(parse_vec3(text).map_err(anyhow::Error::msg)?)
        } else {
            let f: f64 = text
                .trim_end_matches('%')
                .trim()
                .parse()
                .with_context(|| format!("scale '{text}': give 1.5, 150%, or X,Y,Z"))?;
            Resize::Factors([if text.ends_with('%') { f / 100.0 } else { f }; 3])
        });
    }
    for (axis, mm) in [args.width, args.depth, args.height]
        .into_iter()
        .enumerate()
    {
        if let Some(mm) = mm {
            given.push(Resize::Axis { axis, mm });
        }
    }
    if let Some(mm) = args.longest {
        given.push(Resize::Longest(mm));
    }
    if let Some(text) = &args.fit {
        given.push(Resize::Fit(if text.trim() == "bed" {
            printer.volume()
        } else {
            parse_vec3(text).map_err(|e| anyhow::anyhow!("fit '{text}': {e}; give X,Y,Z or bed"))?
        }));
    }
    match given.as_slice() {
        [one] => Ok(*one),
        [] => bail!("give the size: one of scale, width, depth, height, longest, or fit"),
        _ => bail!(
            "give one size, not {}: scale, width, depth, height, longest, and fit each set it",
            given.len()
        ),
    }
}

pub fn scale(cwd: &Path, files: &Files, args: &ScaleArgs) -> Outcome {
    Outcome::from_result((|| {
        use slicecraft_application::fdm::check;
        use slicecraft_application::fdm::edit;
        use slicecraft_application::mesh::{plan_scale, ScaleReport, ScaleRequest};
        use slicecraft_domain::resize::Pivot;
        refuse_slice_file(&args.input)?;
        refuse_slice_file(&args.output)?;
        files.guard(cwd, &args.output, &[&args.input])?;
        let pivot = args
            .pivot
            .as_deref()
            .map(Pivot::parse)
            .transpose()
            .map_err(anyhow::Error::msg)?;
        // Only transforms change: large files are not read in full when
        // their meshes can be copied as they are.
        let mut model = files.for_transforms(cwd, &args.input, &args.output)?;
        let settings = match model.project() {
            Some(p) => slicecraft_formats::orca::config(p)?,
            None => None,
        };
        let printer = fit_printer(
            cwd,
            args.printer.as_deref(),
            MadeFor {
                project: settings.is_some(),
                printer_model: model.project().and_then(|p| p.printer_model.as_deref()),
                printer_preset: model.project().and_then(|p| p.printer_preset.as_deref()),
            },
        )?;
        let resize = resize_of(args, &printer)?;
        let outline = model.outline().clone();
        let targets = args
            .target
            .iter()
            .map(|t| edit::target(&outline, t))
            .collect::<Result<Vec<_>>>()?;
        let mut plan = plan_scale(
            &outline,
            &ScaleRequest {
                resize,
                targets,
                together: args.together.unwrap_or(false),
                pivot,
            },
        )?;
        let mut warnings = plan.warnings.clone();
        let volume = printer.volume();
        if args.arrange.unwrap_or(false) {
            // An FDM bed starts at 0, 0; a resin plate's centre is 0, 0.
            let (keep, origin): (Vec<[f64; 4]>, [f64; 2]) = if let Some(machine) = printer.fdm() {
                let keep = check::keepouts(machine, None, 0)
                    .into_iter()
                    .map(|(k, _)| k)
                    .collect();
                (keep, [0.0, 0.0])
            } else {
                (Vec::new(), [-volume[0] / 2.0, -volume[1] / 2.0])
            };
            let missing = plan.arrange([volume[0], volume[1]], origin, 5.0, &keep);
            if !missing.is_empty() {
                warnings.push(format!("no room on the bed for: {}", missing.join(", ")));
            }
        }
        for change in &plan.changes {
            model.apply(change)?;
        }
        let mut notes = plan.notes.clone();
        if let (Some(machine), Some(_), Some(project)) =
            (printer.fdm(), settings.as_ref(), model.project_mut())
        {
            notes.extend(super::fdm::fit_tower(project, machine)?);
            let config = slicecraft_formats::orca::config(project)?;
            let slots = (!project.filaments.is_empty()).then_some(project.filaments.len());
            warnings.extend(check::warnings(
                &plan.after,
                machine.volume,
                &check::keepouts(machine, config.as_ref(), check::slots_used(&plan.after)),
                slots,
            ));
        }
        let stl = !Files::is_memory(&args.output)
            && slicecraft_formats::mesh_file::MeshFormat::of_path(&place(cwd, &args.output))?
                == slicecraft_formats::mesh_file::MeshFormat::Stl;
        let shown = if stl {
            as_stl(&plan.after, &args.output)
        } else {
            plan.after.clone()
        };
        let size = mesh::size(&shown, Some(&printer));
        if let Some(fit) = size.fit.as_ref().filter(|f| !f.fits) {
            if settings.is_none() {
                warnings.push(format!(
                    "it no longer fits the {} ({:.2} x {:.2} x {:.2} mm): at most {:.0} % of this size",
                    fit.name,
                    fit.volume[0],
                    fit.volume[1],
                    fit.volume[2],
                    (fit.max_scale * 100.0).floor()
                ));
            }
        }
        let report = ScaleReport {
            scaled: plan.scaled,
            size,
            notes,
            warnings,
        };
        let text = mesh::scale_text(&report, &title(&args.output));
        let note = files.write_transformed(cwd, model, &args.output, Compression::Normal)?;
        Ok(Outcome::data(serde_json::to_value(&report)?, text).after(&note))
    })())
}

/// What an STL of `outline` holds: its printed parts as one object, in
/// plate coordinates.
fn as_stl(
    outline: &slicecraft_domain::scene::Outline,
    output: &Path,
) -> slicecraft_domain::scene::Outline {
    use slicecraft_domain::scene::{ObjectOutline, Outline, PartKind, PartOutline};
    let name = |p: Option<&std::ffi::OsStr>| {
        p.map_or_else(|| "Object".into(), |s| s.to_string_lossy().into_owned())
    };
    let printed = outline
        .objects
        .iter()
        .flat_map(|o| &o.parts)
        .filter(|p| p.kind.is_solid());
    Outline {
        objects: vec![ObjectOutline {
            name: name(output.file_stem()),
            parts: vec![PartOutline {
                name: name(output.file_name()),
                kind: PartKind::Normal,
                bounds: outline.bounds(),
                triangles: printed.map(|p| p.triangles).sum(),
                ..PartOutline::default()
            }],
            slots: vec![1],
            ..ObjectOutline::default()
        }],
    }
}

pub fn convert(cwd: &Path, files: &Files, args: &ConvertArgs) -> Outcome {
    Outcome::from_result((|| {
        use slicecraft_application::fdm::edit::{self, Frame};
        use slicecraft_domain::scene::{Object, PartKind, Scene};
        use slicecraft_formats::mesh_file::MeshFormat;
        files.guard(cwd, &args.output, &[&args.input])?;
        let stl = !Files::is_memory(&args.output)
            && MeshFormat::of_path(&place(cwd, &args.output))? == MeshFormat::Stl;
        let all = match args.parts.as_deref().unwrap_or("printed") {
            "printed" => false,
            "all" => true,
            other => bail!("parts '{other}': use printed or all"),
        };
        let mut project = files.project(cwd, &args.input)?;
        if let Some(spec) = &args.part {
            // One object or part, alone, as a plain mesh of any type.
            let scene = &project.package.scene;
            let target = edit::target(scene, spec)?;
            let o = &scene.objects[target.object];
            let frame = Frame::parse(args.frame.as_deref().unwrap_or("plate"))?;
            let to = match frame {
                Frame::Plate => o.transform,
                Frame::Object => edit::source_frame(o)
                    .inverse()
                    .context("the object's source frame cannot be undone")?,
            };
            let picked: Vec<_> = o
                .parts
                .iter()
                .enumerate()
                .filter(|(k, _)| target.part.is_none_or(|p| p == *k))
                .map(|(_, p)| {
                    let mut p = p.clone();
                    // Part to object, then object to plate or to its source file.
                    p.transform = p.transform.then(&to);
                    p.kind = PartKind::Normal;
                    p
                })
                .collect();
            let name = match target.part {
                Some(k) => o.parts[k].name.clone(),
                None => o.name.clone(),
            };
            project = slicecraft_formats::orca::Project {
                package: slicecraft_formats::threemf::Package {
                    scene: Scene {
                        objects: vec![Object {
                            name,
                            parts: picked,
                            ..Object::default()
                        }],
                        ..Scene::default()
                    },
                    ..Default::default()
                },
                filaments: project.filaments.clone(),
                ..Default::default()
            };
        } else if all {
            for p in project
                .package
                .scene
                .objects
                .iter_mut()
                .flat_map(|o| o.parts.iter_mut())
            {
                p.kind = PartKind::Normal;
            }
        }
        if stl {
            refuse_empty_stl(&project.package.scene)?;
        }
        let report = mesh::report(&project.package.scene);
        let note = files.write(cwd, project, &args.output, Compression::Normal)?;
        Ok(Outcome::data(serde_json::to_value(&report)?, mesh::report_text(&report)).after(&note))
    })())
}

/// An STL holds printed parts only: refuse to write one with none, naming
/// what there is instead of writing an empty file.
fn refuse_empty_stl(scene: &slicecraft_domain::scene::Scene) -> Result<()> {
    if !scene.world_mesh().is_empty() {
        return Ok(());
    }
    let parts: Vec<String> = scene
        .objects
        .iter()
        .enumerate()
        .flat_map(|(i, o)| {
            o.parts
                .iter()
                .enumerate()
                .map(move |(k, p)| format!("{i}/{k} {} ({})", p.name, p.kind.orca_name()))
        })
        .collect();
    bail!(
        "nothing printed to write as STL: the parts are {}. Give parts all, or part with one of them",
        if parts.is_empty() { "none".into() } else { parts.join(", ") }
    )
}

pub fn render(cwd: &Path, files: &Files, args: &RenderArgs) -> Outcome {
    Outcome::from_result((|| {
        let view_name = args.view.as_deref().unwrap_or("iso");
        let view = View::parse(view_name)
            .with_context(|| format!("view '{view_name}': use {}", View::NAMES))?;
        let size = args.size.unwrap_or(512).clamp(16, 4096);
        let renderer = SoftwareRenderer {
            view,
            background: [255, 255, 255],
            ..SoftwareRenderer::default()
        };
        let frame = match (&args.origin, args.mm_per_px) {
            (None, None) => None,
            (Some(o), Some(mm)) if o.len() == 2 && mm > 0.0 => Some(ViewFrame {
                view,
                origin: [o[0], o[1]],
                mm_per_px: mm,
                width: size,
                height: size,
            }),
            _ => bail!("give origin as U,V and mm_per_px above 0 together"),
        };
        // A project is drawn in its filament colours: paint, parts, objects.
        let mut project = files.project(cwd, &args.input)?;
        let mut notes = String::new();
        if !args.paint.is_empty() {
            let paint = super::fdm::PaintArgs {
                input: args.input.clone(),
                output: args.input.clone(),
                object: None,
                slot: None,
                z: None,
                boxed: None,
                facing: None,
                subdivide: None,
                ops: args.paint.clone(),
            };
            let ops = super::fdm::paint_ops(cwd, files, &project, &paint)?;
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
            let local = slicecraft_application::fdm::paint::PaintCache::default();
            let r = slicecraft_application::fdm::paint::paint(
                &mut project.package.scene,
                &ops,
                threads,
                files.paint_cache().unwrap_or(&local),
            )?;
            for o in &r.ops {
                notes.push_str(&format!(
                    "preview op {}: {} whole, {} split, {:.1} mm²\n",
                    o.op, o.whole, o.split, o.area
                ));
            }
        }
        use slicecraft_application::fdm::Show;
        let show = match args.show.as_deref().unwrap_or("colors") {
            "colors" => Show::Colors,
            "supports" => Show::Supports,
            "seam" => Show::Seam,
            "overhangs" => Show::Overhangs(args.overhang_angle.unwrap_or(30.0)),
            other => bail!("show '{other}': use colors, supports, seam, or overhangs"),
        };
        let (mut picture, used) = super::fdm::render_scene_as(
            &project.package.scene,
            &project.filaments,
            size,
            &renderer,
            frame,
            show,
        );
        if let Some(spacing) = args.grid {
            if view == View::Iso {
                bail!("grid needs an axis view: top, bottom, front, back, left, or right");
            }
            draw_grid(&mut picture, &used, spacing);
        }
        notes.push_str(&used.describe());
        notes.push('\n');
        let bytes = preview_png(&picture)?;
        let stem = if Files::is_memory(&args.input) {
            args.input.display().to_string().replace(':', "-")
        } else {
            args.input
                .file_stem()
                .map_or("model".into(), |s| s.to_string_lossy().into_owned())
        };
        let name = format!("{stem}-{view_name}.png");
        let inputs: Vec<PathBuf> = if Files::is_memory(&args.input) {
            Vec::new()
        } else {
            vec![place(cwd, &args.input)]
        };
        Ok(Outcome::file(
            name.clone(),
            MediaType::Png,
            bytes,
            Target::guarded(
                cwd,
                args.output.as_deref(),
                &name,
                &inputs.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
            )?,
        )
        .after(&notes))
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_stl_with_nothing_printed_is_refused() {
        use slicecraft_domain::mesh::Mesh;
        use slicecraft_domain::scene::{Object, PartKind, Scene};
        let mut o = Object::from_mesh("Spod", Mesh::cuboid([0.0; 3], [1.0; 3]));
        o.parts[0].kind = PartKind::SupportBlocker;
        let scene = Scene {
            objects: vec![o],
            ..Scene::default()
        };
        let err = refuse_empty_stl(&scene).unwrap_err().to_string();
        assert!(err.contains("support_blocker"), "{err}");
        let mut printed = scene.clone();
        printed.objects[0].parts[0].kind = PartKind::Normal;
        assert!(refuse_empty_stl(&printed).is_ok());
    }

    fn scale_args(input: &str, output: &str) -> ScaleArgs {
        ScaleArgs {
            input: input.into(),
            output: output.into(),
            scale: None,
            width: None,
            depth: None,
            height: None,
            longest: None,
            fit: None,
            target: Vec::new(),
            together: None,
            pivot: None,
            arrange: None,
            printer: None,
            format: OutputFormat::Json,
        }
    }

    fn value(o: &Outcome) -> serde_json::Value {
        match &o.product {
            super::super::output::Product::Data { value, .. } => value.clone(),
            other => panic!("{other:?} ({})", o.notes),
        }
    }

    fn two_objects() -> slicecraft_formats::orca::Project {
        use slicecraft_domain::mesh::Mesh;
        use slicecraft_domain::scene::{Object, Scene};
        let mut a = Object::from_mesh("Spod", Mesh::cuboid([0.0; 3], [40.0, 20.0, 10.0]));
        a.transform = slicecraft_domain::geometry::Transform::translation([60.0, 60.0, 0.0]);
        let b = Object::from_mesh(
            "Pokrywa",
            Mesh::cuboid([150.0, 60.0, 0.0], [170.0, 80.0, 5.0]),
        );
        slicecraft_formats::orca::Project {
            package: slicecraft_formats::threemf::Package {
                scene: Scene {
                    objects: vec![a, b],
                    ..Scene::default()
                },
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn an_object_is_scaled_to_a_height_and_the_file_reads_back() {
        use super::super::output::ScratchDir;
        let dir = ScratchDir::new("mesh-scale");
        Files::DISK
            .write(&dir, two_objects(), Path::new("in.3mf"), Compression::Fast)
            .unwrap();
        let mut args = scale_args("in.3mf", "out.3mf");
        args.height = Some(30.0);
        args.target = vec!["Spod".into()];
        let o = scale(&dir, &Files::DISK, &args);
        assert_eq!(o.code, 0, "{}", o.notes);
        let v = value(&o);
        assert_eq!(
            v["scaled"][0]["after"],
            serde_json::json!([120.0, 60.0, 30.0])
        );
        let read = Files::DISK.outline(&dir, Path::new("out.3mf")).unwrap();
        let spod = read.outline.objects[0].bounds();
        assert!((spod.size()[2] - 30.0).abs() < 1e-4 && spod.min[2].abs() < 1e-6);
        assert!((spod.center()[0] - 80.0).abs() < 1e-4, "stays in place");
        assert_eq!(read.outline.objects[1].bounds().size(), [20.0, 20.0, 5.0]);
        let size = size(
            &dir,
            &Files::DISK,
            &SizeArgs {
                input: "out.3mf".into(),
                printer: Some("centauri-carbon-2".into()),
                format: OutputFormat::Json,
            },
        );
        let v = value(&size);
        assert_eq!(v["objects"][0]["scale"], serde_json::json!([3.0, 3.0, 3.0]));
        assert_eq!(v["fit"]["printer"], "centauri-carbon-2");
    }

    #[test]
    fn scaling_refuses_unclear_sizes_and_slice_files() {
        use super::super::output::ScratchDir;
        let dir = ScratchDir::new("mesh-scale-refuse");
        Files::DISK
            .write(&dir, two_objects(), Path::new("in.stl"), Compression::Fast)
            .unwrap();
        let mut args = scale_args("in.stl", "out.stl");
        let notes = |a: &ScaleArgs| {
            let o = scale(&dir, &Files::DISK, a);
            assert_ne!(o.code, 0);
            o.notes
        };
        assert!(notes(&args).contains("give the size"), "{}", notes(&args));
        args.scale = Some("2".into());
        args.height = Some(5.0);
        assert!(notes(&args).contains("give one size"));
        args.height = None;
        args.target = vec!["Nope".into()];
        assert!(notes(&args).contains("no object 'Nope'"));
        args.target.clear();
        args.input = "model.goo".into();
        assert!(notes(&args).contains("slice file"));
        args.input = "in.stl".into();
        args.output = "in.stl".into();
        assert!(notes(&args).contains("in.stl"));
    }

    #[test]
    fn a_memory_project_scales_in_place() {
        use super::super::files::Memory;
        use super::super::output::ScratchDir;
        let dir = ScratchDir::new("mesh-scale-mem");
        let memory = Memory::default();
        let files = Files::with_memory(&memory);
        files
            .write(&dir, two_objects(), Path::new("mem:p"), Compression::Fast)
            .unwrap();
        let mut args = scale_args("mem:p", "mem:p");
        args.scale = Some("50%".into());
        args.target = vec!["1".into()];
        args.pivot = Some("center".into());
        let o = scale(&dir, &files, &args);
        assert_eq!(o.code, 0, "{}", o.notes);
        let b = files
            .outline(&dir, Path::new("mem:p"))
            .unwrap()
            .outline
            .objects[1]
            .bounds();
        assert_eq!(b.size(), [10.0, 10.0, 2.5]);
        assert_eq!(b.center(), [160.0, 70.0, 2.5]);
    }

    #[test]
    fn steps_parse() {
        assert_eq!(parse_step("scale=2").unwrap(), Step::Scale([2.0; 3]));
        assert_eq!(parse_step("scale=50%").unwrap(), Step::Scale([0.5; 3]));
        assert_eq!(
            parse_step("rotate=0,0,90").unwrap(),
            Step::Rotate([0.0, 0.0, 90.0])
        );
        assert_eq!(
            parse_step("mirror=xz").unwrap(),
            Step::Mirror([true, false, true])
        );
        assert_eq!(parse_step("center").unwrap(), Step::Center([0.0, 0.0]));
        assert_eq!(parse_step("drop").unwrap(), Step::Drop);
        assert!(parse_step("twist=4").is_err());
        assert!(parse_step("rotate").is_err());
    }
}
