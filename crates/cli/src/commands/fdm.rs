//! `fdm project`, `fdm info`, `fdm assign`, `fdm paint`, `fdm thumbnail`.

use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::{Deserialize, Serialize};
use slicecraft_application::fdm::{self as usecase, Facing, PaintReport, Selection};
use slicecraft_application::ports::MeshFiles;
use slicecraft_domain::fdm::paint::PaintTree;
use slicecraft_domain::fdm::{Color, Filament};
use slicecraft_domain::printer::{self, FdmMachine, Printer};
use slicecraft_domain::scene::ObjectInfo;
use slicecraft_formats::mesh_file::{read_package, MeshFileStore};
use slicecraft_formats::orca::{self, Project};
use slicecraft_render::{preview_png, SoftwareRenderer};

use super::args::OutputFormat;
use super::load_config;
use super::output::{place, wrote, Outcome};

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectArgs {
    /// STL or 3MF files; FILE@N puts a file on filament slot N.
    #[arg(required = true)]
    pub input: Vec<String>,
    /// The project .3mf.
    #[arg(short, long)]
    pub output: PathBuf,
    /// Printer id. Defaults to fdm.printer in slicecraft.yaml, then centauri-carbon-2.
    #[arg(long)]
    pub printer: Option<String>,
    /// Slots as MATERIAL:COLOR, in slot order, for example PLA:#FFFFFF PLA:black.
    #[arg(long, num_args = 1..)]
    #[serde(default)]
    pub filament: Vec<String>,
    /// A project 3MF saved by the slicer for this printer, whose settings are copied.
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

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InfoArgs {
    /// A .3mf project.
    pub input: PathBuf,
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
    /// Split edge triangles down to this many mm so the paint follows the band.
    #[arg(long)]
    pub subdivide: Option<f64>,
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

fn fdm_printer(id: Option<&str>, config_id: Option<&str>) -> Result<(Printer, FdmMachine)> {
    let id = id.or(config_id).unwrap_or(printer::DEFAULT_FDM);
    let p = printer::find(id).map_err(anyhow::Error::msg)?;
    let m = p
        .fdm()
        .cloned()
        .with_context(|| format!("{id} is not an FDM printer"))?;
    Ok((p, m))
}

fn parse_filament(slot: u32, text: &str) -> Result<Filament> {
    let (material, color) = text.split_once(':').with_context(|| {
        format!("filament '{text}' is not MATERIAL:COLOR, for example PLA:#FFFFFF")
    })?;
    Ok(Filament {
        slot,
        material: material.trim().to_ascii_uppercase(),
        color: Color::parse(color).map_err(anyhow::Error::msg)?,
        preset: None,
    })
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

/// A project 3MF as `fdm_project` and `fdm_info` report it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ProjectReport {
    /// The slicer's printer preset, when the project has slicer settings.
    pub printer: Option<String>,
    /// The slicer's process preset.
    pub process: Option<String>,
    /// The filament slots, 1-based.
    pub filaments: Vec<Filament>,
    /// Each object with its slot.
    pub objects: Vec<ObjectInfo>,
    /// Painted triangles per slot, as `[slot, triangles]`.
    pub painted: Vec<(u32, usize)>,
    /// Whether the project carries `Metadata/project_settings.config`.
    pub has_settings: bool,
}

fn report(project: &Project) -> ProjectReport {
    let scene = &project.package.scene;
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
    ProjectReport {
        printer: project.printer_preset.clone(),
        process: project.process_preset.clone(),
        filaments: project.filaments.clone(),
        objects: scene
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| o.info(i))
            .collect(),
        painted,
        has_settings: project.package.attachment(orca::PROJECT_SETTINGS).is_some(),
    }
}

fn report_text(r: &ProjectReport) -> String {
    let mut out = String::new();
    match (&r.printer, &r.process) {
        (Some(p), Some(q)) => out.push_str(&format!("printer \"{p}\", process \"{q}\"\n")),
        _ if !r.has_settings => out.push_str(
            "no slicer settings: open it with the printer and filaments chosen in the slicer\n",
        ),
        _ => {}
    }
    for f in &r.filaments {
        out.push_str(&format!(
            "  slot {}: {} {}{}\n",
            f.slot,
            f.material,
            f.color.hex(),
            f.preset
                .as_ref()
                .map_or(String::new(), |p| format!(" ({p})"))
        ));
    }
    for o in &r.objects {
        out.push_str(&format!(
            "[{}] {}: {} part(s), {:.1} x {:.1} x {:.1} mm at X {:.1} Y {:.1}, slot {}{}\n",
            o.index,
            o.name,
            o.parts,
            o.size[0],
            o.size[1],
            o.size[2],
            o.bounds.min[0],
            o.bounds.min[1],
            o.filament.unwrap_or(1),
            if o.painted_triangles > 0 {
                format!(", {} painted triangles", o.painted_triangles)
            } else {
                String::new()
            }
        ));
    }
    for (slot, n) in &r.painted {
        out.push_str(&format!("  paint: {n} triangle(s) use slot {slot}\n"));
    }
    out
}

fn detail_parts(project: &Project) -> String {
    let mut out = String::new();
    for (i, o) in project.package.scene.objects.iter().enumerate() {
        if o.parts.len() > 1 {
            for (k, p) in o.parts.iter().enumerate() {
                out.push_str(&format!(
                    "    [{i}/{k}] {} ({:?}), slot {}\n",
                    p.name,
                    p.kind,
                    p.filament.or(o.filament).unwrap_or(1)
                ));
            }
        }
    }
    out
}

pub fn project(cwd: &Path, args: &ProjectArgs) -> Outcome {
    Outcome::from_result((|| {
        let config = load_config(cwd)?;
        let (printer, machine) =
            fdm_printer(args.printer.as_deref(), config.fdm.printer.as_deref())?;
        let output = place(cwd, &args.output);
        let mut filaments: Vec<Filament> = if args.filament.is_empty() {
            config.fdm.filaments.clone()
        } else {
            args.filament
                .iter()
                .enumerate()
                .map(|(i, f)| parse_filament(i as u32 + 1, f))
                .collect::<Result<_>>()?
        };
        if filaments.len() > machine.filament_slots as usize {
            bail!(
                "{} has {} filament slots; {} filaments given",
                printer.model,
                machine.filament_slots,
                filaments.len()
            );
        }
        let mut project = Project::default();
        for spec in &args.input {
            let (file, slot) = match spec.rsplit_once('@') {
                Some((f, s)) if s.chars().all(|c| c.is_ascii_digit()) && !s.is_empty() => {
                    (f, Some(s.parse::<u32>()?))
                }
                _ => (spec.as_str(), None),
            };
            if let Some(s) = slot {
                if s == 0 || s > machine.filament_slots {
                    bail!("{spec}: slot {s} is outside 1..{}", machine.filament_slots);
                }
            }
            let path = place(cwd, Path::new(file));
            let package = read_package(&path)?;
            for mut object in package.scene.objects {
                if slot.is_some() {
                    object.filament = slot;
                }
                project.package.scene.objects.push(object);
            }
        }
        let highest = project
            .package
            .scene
            .objects
            .iter()
            .flat_map(|o| std::iter::once(o.filament).chain(o.parts.iter().map(|p| p.filament)))
            .flatten()
            .max()
            .unwrap_or(1);
        if let Some(template) = &args.template {
            orca::adopt_template(&mut project, &place(cwd, template))?;
            if !filaments.is_empty() {
                project.filaments = filaments.clone();
            }
        } else {
            project.filaments = filaments.clone();
        }
        // Every slot an object uses needs a filament.
        while (project.filaments.len() as u32) < highest {
            let slot = project.filaments.len() as u32 + 1;
            let colours = ["#FFFFFF", "#000000", "#E02020", "#2060E0"];
            project.filaments.push(Filament {
                slot,
                material: "PLA".into(),
                color: Color::parse(colours[(slot as usize - 1) % 4]).expect("colour"),
                preset: None,
            });
        }
        filaments.clone_from(&project.filaments);
        let mut notes = String::new();
        if args.arrange.unwrap_or(true) {
            // The CC2's purge and wiper area, front right, and the prime tower.
            let keepouts = [[246.0, 0.0, 256.0, 20.0], [165.0, 215.0, 205.0, 256.0]];
            let missing = usecase::arrange(
                &mut project.package.scene,
                [machine.volume[0], machine.volume[1]],
                args.spacing.unwrap_or(5.0),
                &keepouts,
            );
            if !missing.is_empty() {
                notes.push_str(&format!(
                    "warning: no room on the bed for: {}\n",
                    missing.join(", ")
                ));
            }
        }
        let bounds = project.package.scene.bounds();
        if bounds.max[2] > machine.volume[2] {
            notes.push_str(&format!(
                "warning: the plate is {:.1} mm tall; {} builds {} mm\n",
                bounds.max[2], printer.model, machine.volume[2]
            ));
        }
        let pictures = plate_pictures(&project)?;
        orca::write(&project, &output, Some(pictures))?;
        let back = orca::read(&output)?;
        let r = report(&back);
        let mut text = report_text(&r);
        text.push_str(&detail_parts(&back));
        if args.template.is_none() {
            text.push_str(&format!(
                "open it in ElegooSlicer or OrcaSlicer with \"{}\" and {} filament(s); objects are already on their slots\n",
                machine.slicer_printer,
                filaments.len()
            ));
        }
        let outcome = if args.format.is_json() {
            Outcome::serialized(&r)?
        } else {
            Outcome::data(serde_json::to_value(&r)?, text)
        };
        Ok(outcome.after(&format!("{notes}{}", wrote(&output))))
    })())
}

pub fn info(cwd: &Path, args: &InfoArgs) -> Outcome {
    Outcome::from_result((|| {
        let project = orca::read(&place(cwd, &args.input))?;
        let r = report(&project);
        Outcome::report(&r, args.format.is_json(), || {
            format!("{}{}", report_text(&r), detail_parts(&project))
        })
    })())
}

fn slots_of(project: &Project) -> u32 {
    let from_printer = printer::catalog()
        .iter()
        .filter_map(|p| p.fdm())
        .find(|m| project.printer_preset.as_deref() == Some(m.slicer_printer))
        .map(|m| m.filament_slots);
    from_printer
        .unwrap_or(16)
        .max(project.filaments.len() as u32)
}

fn new_output(cwd: &Path, input: &Path, output: &Path) -> Result<(PathBuf, PathBuf)> {
    let (input, output) = (place(cwd, input), place(cwd, output));
    if input == output {
        bail!("write to a new file; the input is never changed");
    }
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
        let pictures = plate_pictures(&project)?;
        orca::write(&project, &output, Some(pictures))?;
        Ok(Outcome::text(done).after(&wrote(&output)))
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
                // "10-12", and negative numbers do not occur on a plate.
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
        let pictures = plate_pictures(&project)?;
        orca::write(&project, &output, Some(pictures))?;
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
        Ok(Outcome::data(serde_json::to_value(&r)?, text).after(&wrote(&output)))
    })())
}

pub fn thumbnail(cwd: &Path, args: &ThumbnailArgs) -> Outcome {
    Outcome::from_result((|| {
        let gcode = place(cwd, &args.gcode);
        let size = args.size.unwrap_or(144).clamp(16, 512);
        let scene = MeshFileStore.read(&place(cwd, &args.model))?;
        let picture = SoftwareRenderer::default().render_mesh(&scene.world_mesh(), size, size);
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
        .after(&wrote(&gcode)))
    })())
}
