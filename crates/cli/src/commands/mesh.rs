//! `mesh info`, `mesh transform`, `mesh convert`, `mesh render`.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::Deserialize;
use slicecraft_application::mesh::{self, Step};
use slicecraft_application::ports::MeshFiles;
use slicecraft_application::ports::PreviewRenderer;
use slicecraft_domain::units::{parse_mm, parse_vec3};
use slicecraft_formats::mesh_file::MeshFileStore;
use slicecraft_render::{preview_png, SoftwareRenderer, View};

use super::args::OutputFormat;
use super::output::{place, written, MediaType, Outcome, Target};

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
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderArgs {
    /// An STL or 3MF file.
    pub input: PathBuf,
    /// PNG file. inline returns the picture in the response. Defaults to <name>-<view>.png.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// iso, top, front, or right. Defaults to iso.
    #[arg(long)]
    pub view: Option<String>,
    /// Square picture side in pixels. Defaults to 512.
    #[arg(long)]
    pub size: Option<u32>,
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

pub fn info(cwd: &Path, args: &InfoArgs) -> Outcome {
    Outcome::from_result((|| {
        let scene = MeshFileStore.read(&place(cwd, &args.input))?;
        let report = mesh::report(&scene);
        Outcome::report(&report, args.format.is_json(), || {
            mesh::report_text(&report)
        })
    })())
}

pub fn transform(cwd: &Path, args: &TransformArgs) -> Outcome {
    Outcome::from_result((|| {
        use slicecraft_formats::mesh_file::{self, MeshFormat};
        let input = place(cwd, &args.input);
        let output = place(cwd, &args.output);
        super::output::refuse_overwrite(&output, &[&input])?;
        let out_format = MeshFormat::of_path(&output)?;
        let steps = args
            .step
            .iter()
            .map(|s| parse_step(s))
            .collect::<Result<Vec<_>>>()?;
        // A 3MF is read as a project, so names, slots, part types, and the
        // slicer's settings come through, and is written back as one.
        let mut project = if MeshFormat::of_path(&input)? == MeshFormat::ThreeMf {
            slicecraft_formats::orca::read(&input)?
        } else {
            slicecraft_formats::orca::Project {
                package: mesh_file::read_package(&input)?,
                ..Default::default()
            }
        };
        mesh::transform(&mut project.package.scene, &steps);
        let note = match out_format {
            MeshFormat::ThreeMf => super::fdm::write_project(&project, &output)?,
            MeshFormat::Stl => {
                let replaced = output.exists();
                mesh_file::write_package(
                    &project.package,
                    slicecraft_formats::threemf::Layout::Single,
                    &output,
                )?;
                written(&output, replaced)
            }
        };
        let report = mesh::report(&project.package.scene);
        let mut text = mesh::report_text(&report);
        for w in &project.warnings {
            text.push_str(&format!("warning: {w}\n"));
        }
        Ok(Outcome::data(serde_json::to_value(&report)?, text).after(&note))
    })())
}

pub fn convert(cwd: &Path, args: &ConvertArgs) -> Outcome {
    transform(
        cwd,
        &TransformArgs {
            input: args.input.clone(),
            output: args.output.clone(),
            step: Vec::new(),
        },
    )
}

pub fn render(cwd: &Path, args: &RenderArgs) -> Outcome {
    Outcome::from_result((|| {
        let input = place(cwd, &args.input);
        let view_name = args.view.as_deref().unwrap_or("iso");
        let view = View::parse(view_name)
            .with_context(|| format!("view '{view_name}': use iso, top, front, or right"))?;
        let size = args.size.unwrap_or(512).clamp(16, 4096);
        let renderer = SoftwareRenderer {
            view,
            background: [255, 255, 255],
            ..SoftwareRenderer::default()
        };
        // A project is drawn in its filament colours: paint, parts, objects.
        let picture = if slicecraft_formats::mesh_file::MeshFormat::of_path(&input)?
            == slicecraft_formats::mesh_file::MeshFormat::ThreeMf
        {
            let project = slicecraft_formats::orca::read(&input)?;
            let (mesh, colors) = slicecraft_application::fdm::colored_mesh(
                &project.package.scene,
                &project.filaments,
            );
            slicecraft_render::render_colored(&mesh, &colors, size, size, &renderer)
        } else {
            renderer.render(&MeshFileStore.read(&input)?.world_mesh(), size, size)
        };
        let bytes = preview_png(&picture)?;
        let stem = input
            .file_stem()
            .map_or("model".into(), |s| s.to_string_lossy().into_owned());
        let name = format!("{stem}-{view_name}.png");
        Ok(Outcome::file(
            name.clone(),
            MediaType::Png,
            bytes,
            Target::guarded(cwd, args.output.as_deref(), &name, &[&input])?,
        ))
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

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
