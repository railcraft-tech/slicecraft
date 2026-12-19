//! `mesh info`, `mesh transform`, `mesh convert`, `mesh render`.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::Deserialize;
use slicecraft_application::mesh::{self, Step};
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
    /// An STL or 3MF file.
    pub input: PathBuf,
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
    #[arg(long, value_delimiter = ',', num_args = 2)]
    pub origin: Option<Vec<f64>>,
    /// Millimetres per pixel; with origin, fixes the frame.
    #[arg(long)]
    pub mm_per_px: Option<f64>,
    /// Draw a millimetre grid with labels every this many mm.
    #[arg(long)]
    pub grid: Option<f64>,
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
        let report = mesh::report(&scene);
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
        let (mut picture, used) = super::fdm::render_scene(
            &project.package.scene,
            &project.filaments,
            size,
            &renderer,
            frame,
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
