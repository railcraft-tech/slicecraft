//! `resin slice`, `resin info`, `resin layer`, `resin preview`,
//! `resin edit`, `resin settings`.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::Deserialize;
use slicecraft_application::config::Config;
use slicecraft_application::ports::{ResinFiles, SliceInfo};
use slicecraft_application::resin::{self as usecase, RewriteRequest, SliceRequest};
use slicecraft_domain::printer::{self, Printer, ResinFormat, ResinMachine};
use slicecraft_domain::resin::project::PieceKind;
use slicecraft_domain::resin::{ResinSettings, Runs, SliceSummary};
use slicecraft_formats::resin::ResinFileStore;
use slicecraft_render::{preview_png, LayerPng, LayerPngOptions, SoftwareRenderer};

use super::args::{parse_pairs, threads, OutputFormat};
use super::files::Files;
use super::load_config;
use super::output::{place, refuse_overwrite, written, MediaType, Outcome, Target, INLINE};

/// Live progress on stderr, set by the CLI when stderr is a terminal.
pub static PROGRESS: AtomicBool = AtomicBool::new(false);

pub fn enable_progress() {
    PROGRESS.store(std::io::stderr().is_terminal(), Ordering::Relaxed);
}

fn progress(label: &'static str) -> impl Fn(u32, u32) + Sync {
    move |done, total| {
        if PROGRESS.load(Ordering::Relaxed) && (done % 25 == 0 || done == total) {
            eprint!("\r{label} {done}/{total}");
            if done == total {
                eprintln!();
            }
        }
    }
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliceArgs {
    /// An STL or 3MF file.
    pub input: PathBuf,
    /// The slice file. Defaults to <name>.goo next to the input.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// Printer id. Defaults to resin.printer in slicecraft.yaml, then saturn4-ultra-16k.
    #[arg(long)]
    pub printer: Option<String>,
    /// goo (the only format). Defaults to the output's extension, then the printer's first format.
    #[arg(long)]
    pub file_format: Option<String>,
    /// Setting changes, for example exposure=2.5 bottom_layers=6. resin settings lists them.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    #[serde(default)]
    pub set: Vec<String>,
    /// Keep the model where it is instead of centring it and dropping it onto the plate.
    #[arg(long)]
    #[serde(default)]
    pub keep_position: bool,
    /// Worker threads. Defaults to every core.
    #[arg(long)]
    pub threads: Option<usize>,
    /// Add supports before slicing: light, medium, or heavy (none: as it is).
    #[arg(long)]
    pub supports: Option<String>,
    /// Support settings as KEY=VALUE, for example tip_diameter=0.35 lift=3.
    #[arg(long = "support-set", value_name = "KEY=VALUE")]
    #[serde(default)]
    pub support_set: Vec<String>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IslandsArgs {
    /// An STL or 3MF file (in scripts, also mem:NAME).
    pub input: PathBuf,
    /// Layer height, mm. Defaults to the printer's (slicecraft.yaml included).
    #[arg(long)]
    pub layer_height: Option<f64>,
    /// Pixel size, mm. Defaults to 0.05.
    #[arg(long)]
    pub pixel: Option<f64>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SupportsArgs {
    /// An STL or 3MF file (in scripts, also mem:NAME).
    pub input: PathBuf,
    /// The model with supports: .3mf, .stl, or (in scripts) mem:NAME.
    #[arg(short, long)]
    pub output: PathBuf,
    /// light, medium (default), or heavy.
    #[arg(long)]
    pub preset: Option<String>,
    /// Settings as KEY=VALUE over the preset, for example tip_diameter=0.35.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    #[serde(default)]
    pub set: Vec<String>,
    /// Extra support points X,Y,Z (plate mm, on or near the surface).
    #[arg(long = "point", value_name = "X,Y,Z")]
    #[serde(default)]
    pub points: Vec<String>,
    /// No automatic support point within R of X,Y,Z.
    #[arg(long, value_name = "X,Y,Z,R")]
    #[serde(default)]
    pub remove: Vec<String>,
    /// Keep the model's XY instead of centring it on the plate.
    #[arg(long)]
    #[serde(default)]
    pub keep_position: bool,
    /// Layer height of the island check, mm. Defaults to the printer's.
    #[arg(long)]
    pub layer_height: Option<f64>,
    /// Pixel size of the island check, mm. Defaults to 0.05.
    #[arg(long)]
    pub pixel: Option<f64>,
    /// Islands with less than this hanging on them, mm³, get no support of their own. Defaults to 0.03.
    #[arg(long)]
    pub min_island: Option<f64>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectArgs {
    /// An STL or 3MF file (in scripts, also mem:NAME). Supports slicecraft added (resin supports output) become CHITUBOX supports.
    pub input: PathBuf,
    /// The CHITUBOX project, .chitubox. Defaults to <name>.chitubox next to the input.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// Printer id. Defaults to resin.printer in slicecraft.yaml, then saturn4-ultra-16k.
    #[arg(long)]
    pub printer: Option<String>,
    /// Print setting changes for the profile, for example exposure=2.5. resin settings lists them.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    #[serde(default)]
    pub set: Vec<String>,
    /// Keep the models where they are instead of centring them on the plate.
    #[arg(long)]
    #[serde(default)]
    pub keep_position: bool,
    /// Add supports first: light, medium, or heavy (none: as it is).
    #[arg(long)]
    pub supports: Option<String>,
    /// Support settings as KEY=VALUE, for example tip_diameter=0.35 lift=3.
    #[arg(long = "support-set", value_name = "KEY=VALUE")]
    #[serde(default)]
    pub support_set: Vec<String>,
    /// The CHITUBOX profile with the print settings. Defaults to <output name>.cfgx; none: no profile.
    #[arg(long)]
    pub profile: Option<PathBuf>,
    /// The CHITUBOX profile to start from. Defaults to the installed CHITUBOX's profile for the printer.
    #[arg(long)]
    pub profile_template: Option<PathBuf>,
    /// Worker threads for supports and the cavity check. Defaults to every core.
    #[arg(long)]
    pub threads: Option<usize>,
    /// Skip the check for cavities (empty space closed in on every side, which traps resin).
    #[arg(long)]
    #[serde(default)]
    pub no_cavity_check: bool,
    /// Cavities smaller than this, mm³, are only counted (specks in tight creases print solid). Defaults to 0.01.
    #[arg(long)]
    pub min_cavity: Option<f64>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InfoArgs {
    /// A .goo file.
    pub input: PathBuf,
    /// List every layer's height, exposure, and size too.
    #[arg(long)]
    #[serde(default)]
    pub layers: bool,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerArgs {
    /// A .goo file.
    pub input: PathBuf,
    /// Layer number from 0. Negative counts from the top: -1 is the last.
    #[arg(allow_negative_numbers = true)]
    pub index: i64,
    /// PNG file. inline returns the picture. Defaults to <name>-layer-<index>.png.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// Keep every n-th pixel. Defaults to 1, or to what fits 2048 px when inline.
    #[arg(long)]
    pub step: Option<u32>,
    /// auto (the lit area plus a margin), full, or X0,Y0,X1,Y1 in pixels. Defaults to full, or auto when inline.
    #[arg(long)]
    pub crop: Option<String>,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewArgs {
    /// A .goo file.
    pub input: PathBuf,
    /// PNG file. inline returns the picture. Defaults to <name>-preview.png.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// large or small. Defaults to large.
    #[arg(long)]
    pub which: Option<String>,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditArgs {
    /// A .goo file.
    pub input: PathBuf,
    /// The new file. Its extension picks the format unless file_format is given.
    #[arg(short, long)]
    pub output: PathBuf,
    /// goo (the only format).
    #[arg(long)]
    pub file_format: Option<String>,
    /// Setting changes, for example exposure=2.5. layer_height cannot change.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    #[serde(default)]
    pub set: Vec<String>,
    /// Keep each layer's exposure from the file instead of recomputing it from the settings.
    #[arg(long)]
    #[serde(default)]
    pub keep_layer_exposure: bool,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Default, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsArgs {
    /// Printer id. Defaults to resin.printer in slicecraft.yaml, then saturn4-ultra-16k.
    #[arg(long)]
    pub printer: Option<String>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

/// What `resin_slice` made.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct SliceReport {
    /// The slice file written.
    pub output: String,
    /// Printer id, for example `saturn4-ultra-16k`.
    pub printer: String,
    /// The file format written.
    pub format: ResinFormat,
    #[serde(flatten)]
    pub summary: SliceSummary,
    /// Wall time of the slicing itself, s.
    pub slicing_seconds: f64,
    /// The supports added before slicing, when asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports: Option<slicecraft_application::resin::supports::SupportReport>,
}

/// What resin_project wrote.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ProjectReport {
    /// The CHITUBOX project written.
    pub output: String,
    /// Its size, bytes.
    pub bytes: u64,
    /// The printer id.
    pub printer: String,
    /// The models in it, with their supports.
    pub models: Vec<slicecraft_application::resin::project::ModelSummary>,
    /// What adding supports did, when supports was given.
    pub supports: Option<slicecraft_application::resin::supports::SupportReport>,
    /// The CHITUBOX profile with the print settings, when one was written.
    pub profile: Option<slicecraft_application::ports::ProfileWritten>,
    /// The print settings, as slicecraft would slice them.
    pub settings: ResinSettings,
    /// What would go wrong printing it, and why no profile was written.
    pub warnings: Vec<String>,
}

/// What `resin_info` read from a slice file.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct InfoReport {
    #[serde(flatten)]
    pub info: SliceInfo,
    /// Layers in the file.
    pub layer_count: usize,
    /// Every layer, when `layers` was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<slicecraft_application::ports::LayerRecord>>,
}

fn resin_printer(config: &Config, id: Option<&str>) -> Result<(Printer, ResinMachine)> {
    let id = id
        .or(config.resin.printer.as_deref())
        .unwrap_or(printer::DEFAULT_RESIN);
    let p = config.printers.find(id).map_err(anyhow::Error::msg)?;
    let machine = p
        .resin()
        .cloned()
        .with_context(|| format!("{id} is not a resin printer"))?;
    Ok((p.clone(), machine))
}

fn parse_format(text: &str) -> Result<ResinFormat> {
    ResinFormat::of_extension(text.trim_start_matches('.'))
        .with_context(|| {
            if text.trim_start_matches('.').eq_ignore_ascii_case("ctb") {
                "slicecraft does not write .ctb (newer CTB files are encrypted with CHITUBOX's key): use goo, or resin_project to open the print in CHITUBOX and save CTB there".to_string()
            } else {
                format!("'{text}' is not a resin format: use goo")
            }
        })
}

/// The printer's defaults, then slicecraft.yaml, then `set`.
fn settings(machine: &ResinMachine, config: &Config, set: &[String]) -> Result<ResinSettings> {
    let mut s = machine.defaults.clone();
    for (key, value) in &config.resin.settings {
        s.set(key, value)
            .map_err(|e| anyhow::anyhow!("slicecraft.yaml resin.settings: {e}"))?;
    }
    for (key, value) in parse_pairs(set)? {
        s.set(&key, &value).map_err(anyhow::Error::msg)?;
    }
    Ok(s)
}

fn summary_text(s: &SliceSummary) -> String {
    let mut out = format!(
        "{} layers, {:.2} mm tall\nprint time {} (estimate)\nresin {:.2} ml, {:.1} g, cost {:.2}\nlargest layer {:.1} mm²\n",
        s.layers,
        s.height_mm,
        duration(s.print_seconds),
        s.volume_ml,
        s.grams,
        s.cost,
        s.max_area_mm2
    );
    if !s.empty_layers.is_empty() {
        let shown: Vec<String> = s.empty_layers.iter().take(10).map(u32::to_string).collect();
        out.push_str(&format!(
            "warning: {} empty layer(s): {}{} — the model floats or has gaps; add supports or check the mesh\n",
            s.empty_layers.len(),
            shown.join(", "),
            if s.empty_layers.len() > 10 { ", ..." } else { "" }
        ));
    }
    out
}

pub fn duration(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}h {:02}m {:02}s", s / 3600, s % 3600 / 60, s % 60)
}

pub fn slice(cwd: &Path, files: &Files, args: &SliceArgs) -> Outcome {
    Outcome::from_result((|| {
        let config = load_config(cwd)?;
        let (printer, machine) = resin_printer(&config, args.printer.as_deref())?;
        let input = place(cwd, &args.input);
        let format = match (&args.file_format, &args.output) {
            (Some(f), _) => parse_format(f)?,
            (None, Some(out)) if out.extension().is_some() => {
                parse_format(&out.extension().unwrap().to_string_lossy())?
            }
            _ => match config.resin.format.as_deref() {
                Some(f) => parse_format(f)?,
                None => machine.formats[0],
            },
        };
        let output = match &args.output {
            Some(path) => place(cwd, path),
            None if Files::is_memory(&args.input) => {
                bail!("give output: {} is a memory project", args.input.display())
            }
            None => input.with_extension(format.extension()),
        };
        files.guard(cwd, &output, &[&args.input])?;
        if let Some(ext) = output.extension().and_then(|e| e.to_str()) {
            if let Some(named) = ResinFormat::of_extension(ext) {
                if named != format {
                    bail!(
                        "the output {} says .{} but file_format is {}: make them agree",
                        output.display(),
                        named.extension(),
                        format.extension()
                    );
                }
            }
        }
        let settings = settings(&machine, &config, &args.set)?;
        let mut scene = files.scene(cwd, &args.input)?;
        let preset = args.supports.as_deref().filter(|p| *p != "none");
        let support_report = match preset {
            Some(preset) => {
                let replaced = slicecraft_application::resin::supports::remove_supports(&mut scene);
                if !args.keep_position {
                    center_scene(&mut scene);
                }
                let request = support_request(
                    preset,
                    &args.support_set,
                    &[],
                    &[],
                    settings.layer_height,
                    None,
                    None,
                    threads(args.threads),
                )?;
                let mut r =
                    slicecraft_application::resin::supports::add_supports(&mut scene, &request)?;
                r.replaced |= replaced;
                Some(r)
            }
            None => {
                if !args.support_set.is_empty() {
                    bail!("support_set needs supports (light, medium, or heavy)");
                }
                None
            }
        };
        let mut mesh = scene.world_mesh();
        if mesh.is_empty() {
            bail!("{} has no triangles", input.display());
        }
        if !args.keep_position && support_report.is_none() {
            mesh.center_xy(0.0, 0.0);
            mesh.drop_to_bed();
        }
        let replaced = output.exists();
        let started = Instant::now();
        let request = SliceRequest {
            mesh: &mesh,
            machine: &machine,
            settings,
            format,
            output: &output,
            threads: threads(args.threads),
        };
        let summary = usecase::slice(
            &request,
            &ResinFileStore,
            &SoftwareRenderer::default(),
            &progress("slicing layer"),
        )?;
        let elapsed = started.elapsed().as_secs_f64();
        let report = SliceReport {
            output: output.display().to_string(),
            printer: printer.id.to_string(),
            format,
            summary: summary.clone(),
            slicing_seconds: (elapsed * 100.0).round() / 100.0,
            supports: support_report.clone(),
        };
        let outcome = Outcome::report(&report, args.format.is_json(), || {
            format!(
                "{} for {} {}\n{}{}sliced in {:.2} s\n",
                format.extension().to_uppercase(),
                printer.vendor,
                printer.model,
                support_report.as_ref().map_or(String::new(), supports_text),
                summary_text(&summary),
                elapsed
            )
        })?;
        Ok(outcome.after(&written(&output, replaced)))
    })())
}

/// Centre the scene's XY on the plate and stand it on Z = 0. Returns how
/// far it moved.
fn center_scene(scene: &mut slicecraft_domain::scene::Scene) -> [f64; 3] {
    let b = scene.bounds();
    if b.is_empty() {
        return [0.0; 3];
    }
    let c = b.center();
    let d = [-c[0], -c[1], -b.min[2]];
    let t = slicecraft_domain::geometry::Transform::translation(d);
    for o in &mut scene.objects {
        o.transform = o.transform.then(&t);
    }
    d
}

fn numbers(text: &str, n: usize, what: &str) -> Result<Vec<f64>> {
    let v: Vec<f64> = text
        .split(',')
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .with_context(|| format!("{what} '{text}'"))?;
    if v.len() != n {
        bail!("{what} '{text}' needs {n} numbers");
    }
    Ok(v)
}

/// A support request from a preset, settings, points, and removals.
#[allow(clippy::too_many_arguments)]
fn support_request(
    preset: &str,
    set: &[String],
    points: &[String],
    remove: &[String],
    layer_height: f64,
    pixel: Option<f64>,
    min_island: Option<f64>,
    threads: usize,
) -> Result<slicecraft_application::resin::supports::SupportRequest> {
    use slicecraft_domain::resin::supports::SupportSettings;
    let mut settings = SupportSettings::preset(preset)
        .with_context(|| format!("supports '{preset}': use {}", SupportSettings::PRESETS))?;
    for (key, value) in parse_pairs(set)? {
        let text = match &value {
            serde_json::Value::String(t) => t.clone(),
            other => other.to_string(),
        };
        settings.set(&key, &text).map_err(anyhow::Error::msg)?;
    }
    let given = points
        .iter()
        .map(|p| numbers(p, 3, "point").map(|v| [v[0], v[1], v[2]]))
        .collect::<Result<Vec<_>>>()?;
    let remove = remove
        .iter()
        .map(|p| numbers(p, 4, "remove").map(|v| [v[0], v[1], v[2], v[3]]))
        .collect::<Result<Vec<_>>>()?;
    let pixel = pixel.unwrap_or(0.05);
    if pixel.is_nan() || pixel <= 0.0 || layer_height.is_nan() || layer_height <= 0.0 {
        bail!("pixel and layer_height must be above 0");
    }
    if min_island.is_some_and(|m| !m.is_finite() || m < 0.0) {
        bail!("min_island must be 0 or more mm³");
    }
    Ok(slicecraft_application::resin::supports::SupportRequest {
        settings,
        given,
        remove,
        layer_height,
        pixel_mm: pixel,
        min_island: min_island.unwrap_or(0.03),
        threads,
    })
}

fn supports_text(r: &slicecraft_application::resin::supports::SupportReport) -> String {
    let s = &r.stats;
    let mut out = format!(
        "supports: {} points ({} minima, {} islands, {} on overhangs, {} given{}), {} trunks, {} joins, {} detours, {} standing on the model; {:.0} mm³; model lifted {:.2} mm, {:.2} mm tall in all\n",
        s.points,
        s.minima,
        s.islands,
        s.overhangs,
        s.given,
        if s.dropped > 0 {
            format!(", {} dropped where no head fits", s.dropped)
        } else {
            String::new()
        },
        s.trunks,
        s.merges,
        s.detours,
        s.on_model,
        r.support_volume_mm3,
        r.lifted_mm,
        r.height_mm,
    );
    if r.islands_after == 0 {
        out.push_str(&format!(
            "islands: {} on the lifted model with {} mm³ or more hanging on them; none left unsupported{}\n",
            r.islands_before,
            r.min_island,
            if r.tiny_islands_after > 0 {
                format!(
                    " ({} smaller ones left: hair tips and edges that join the model within a few layers)",
                    r.tiny_islands_after
                )
            } else {
                String::new()
            }
        ));
    } else {
        out.push_str(&format!(
            "warning: {} island(s) still start in mid-air, at {} (output coordinates; in the input they are {:.2} mm lower); look there with mesh_render and add points (point X,Y,Z) where a head fits\n",
            r.islands_after,
            r.unsupported
                .iter()
                .take(5)
                .map(|p| format!("({:.1}, {:.1}, {:.2})", p[0], p[1], p[2]))
                .collect::<Vec<_>>()
                .join(", "),
            r.lifted_mm
        ));
    }
    let at = |list: &[[f64; 3]]| {
        list.iter()
            .take(5)
            .map(|p| format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if s.dropped > 0 {
        out.push_str(&format!(
            "no head fits at {} point(s), e.g. {}\n",
            s.dropped,
            at(&s.dropped_at)
        ));
    }
    if s.on_model > 0 {
        out.push_str(&format!(
            "{} branch(es) stand on the model (marks on its surface there), e.g. {}\n",
            s.on_model,
            at(&s.on_model_at)
        ));
    }
    if s.forced > 0 {
        out.push_str(&format!(
            "{} branch(es) found no clear way and touch the model on their way down\n",
            s.forced
        ));
    }
    if s.stranded > 0 {
        out.push_str(&format!(
            "{} head(s) left out: their branch found no way down and nothing to stand on, e.g. at {}\n",
            s.stranded,
            at(&s.stranded_at)
        ));
    }
    if r.replaced {
        out.push_str("supports added earlier were replaced\n");
    }
    out
}

/// The layer height slices use: the printer's, with slicecraft.yaml's.
fn layer_height(cwd: &Path) -> Result<f64> {
    let config = load_config(cwd)?;
    let (_, machine) = resin_printer(&config, None)?;
    Ok(settings(&machine, &config, &[])?.layer_height)
}

pub fn islands(cwd: &Path, files: &Files, args: &IslandsArgs) -> Outcome {
    Outcome::from_result((|| {
        let scene = files.scene(cwd, &args.input)?;
        let mesh = scene.world_mesh();
        if mesh.is_empty() {
            bail!("{} has nothing printed", Files::shown(cwd, &args.input));
        }
        let lh = match args.layer_height {
            Some(h) => h,
            None => layer_height(cwd)?,
        };
        let pixel = args.pixel.unwrap_or(0.05);
        if lh.is_nan() || lh <= 0.0 || pixel.is_nan() || pixel <= 0.0 {
            bail!("layer_height and pixel must be above 0");
        }
        let mut r =
            slicecraft_application::resin::islands::islands(&mesh, lh, pixel, threads(None), None);
        // The biggest hanging parts first, 500 at most.
        r.islands.sort_by(|a, b| b.volume.total_cmp(&a.volume));
        r.islands.truncate(500);
        let big = r.islands.iter().filter(|i| i.volume >= 0.03).count();
        Outcome::report(&r, args.format.is_json(), || {
            let mut out = format!(
                "{} island(s) in {} layers of {} mm at {} mm pixels; {big} with 0.03 mm³ or more hanging on them (listed first)\n",
                r.count, r.layers, r.layer_height, r.pixel_mm
            );
            for i in r.islands.iter().take(40) {
                out.push_str(&format!(
                    "  layer {} (Z {:.2}): {:.3} mm² at X {:.2} Y {:.2}, {:.3} mm³ hangs on it\n",
                    i.layer, i.z, i.area, i.x, i.y, i.volume
                ));
            }
            if r.count > 40 {
                out.push_str(&format!("  and {} more in format json\n", r.count - 40));
            }
            out
        })
    })())
}

pub fn supports(cwd: &Path, files: &Files, args: &SupportsArgs) -> Outcome {
    Outcome::from_result((|| {
        files.guard(cwd, &args.output, &[&args.input])?;
        let mut project = files.project(cwd, &args.input)?;
        // Supports from an earlier run come off before the model is
        // centred, so it centres where it did then.
        let replaced =
            slicecraft_application::resin::supports::remove_supports(&mut project.package.scene);
        let moved = if args.keep_position {
            [0.0; 3]
        } else {
            center_scene(&mut project.package.scene)
        };
        let lh = match args.layer_height {
            Some(h) => h,
            None => layer_height(cwd)?,
        };
        let request = support_request(
            args.preset.as_deref().unwrap_or("medium"),
            &args.set,
            &args.points,
            &args.remove,
            lh,
            args.pixel,
            args.min_island,
            threads(None),
        )?;
        // Points and removals are in the input's coordinates.
        let mut request = request;
        for p in &mut request.given {
            *p = [p[0] + moved[0], p[1] + moved[1], p[2] + moved[2]];
        }
        for p in &mut request.remove {
            *p = [p[0] + moved[0], p[1] + moved[1], p[2] + moved[2], p[3]];
        }
        let mut r = slicecraft_application::resin::supports::add_supports(
            &mut project.package.scene,
            &request,
        )?;
        r.replaced |= replaced;
        let mut fit = String::new();
        if let Ok((_, machine)) = resin_printer(&load_config(cwd)?, None) {
            if let Err(e) = machine.plate.fits(&project.package.scene.bounds()) {
                fit = format!("warning: with supports, {e}\n");
            }
        }
        let note = files.write(
            cwd,
            project,
            &args.output,
            super::files::Compression::Normal,
        )?;
        Ok(Outcome::report(&r, args.format.is_json(), || {
            format!("{}{fit}", supports_text(&r))
        })?
        .after(&note))
    })())
}

fn piece_name(kind: PieceKind, n: usize) -> String {
    let (one, many) = match kind {
        PieceKind::Tip => ("tip", "tips"),
        PieceKind::StandTip => ("tip on the model", "tips on the model"),
        PieceKind::Pillar => ("pillar", "pillars"),
        PieceKind::Base => ("base", "bases"),
        PieceKind::Joint => ("joint", "joints"),
        PieceKind::Pad => ("pad", "pads"),
        PieceKind::Other => ("other piece", "other pieces"),
    };
    format!("{n} {}", if n == 1 { one } else { many })
}

fn project_text(r: &ProjectReport, machine: &str) -> String {
    let mut out = format!(
        "CHITUBOX project for {machine}: {} model(s)\n",
        r.models.len()
    );
    for m in &r.models {
        let supports = if m.supports.is_empty() {
            "no supports".to_string()
        } else {
            m.supports
                .iter()
                .map(|c| piece_name(c.kind, c.count))
                .collect::<Vec<_>>()
                .join(", ")
        };
        out.push_str(&format!(
            "  {} at X {:.2} Y {:.2}, bottom Z {:.2}; {:.1} x {:.1} x {:.1} mm, {} triangles; {supports}\n",
            m.name,
            m.position[0],
            m.position[1],
            m.position[2],
            m.size[0],
            m.size[1],
            m.size[2],
            m.triangles
        ));
        if let Some(c) = &m.cavities {
            out.push_str(&format!(
                "    {}\n",
                slicecraft_application::resin::cavities::summary(c)
            ));
        }
    }
    if let Some(s) = &r.supports {
        out.push_str(&supports_text(s));
    }
    if let Some(p) = &r.profile {
        out.push_str(&format!(
            "profile: {} with the print settings as material '{}' for {} (made from {}); CHITUBOX projects hold no settings: import it once with Settings > Import Profile, then pick that material\n",
            p.path, p.material, p.machine, p.template
        ));
        for n in &p.notes {
            out.push_str(&format!("  note: {n}\n"));
        }
    }
    for w in &r.warnings {
        out.push_str(&format!("warning: {w}\n"));
    }
    out
}

/// Whether `path` is in `dir`, symbolic links and `..` resolved: the
/// deepest folder of `path` that exists is made canonical.
fn inside(path: &Path, dir: &Path) -> bool {
    let Ok(dir) = dir.canonicalize() else {
        return false;
    };
    let mut rest = Vec::new();
    let mut at = path.to_path_buf();
    loop {
        if let Ok(c) = at.canonicalize() {
            let full = rest.iter().rev().fold(c, |p: PathBuf, part| p.join(part));
            return full.starts_with(&dir);
        }
        match (at.file_name(), at.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                at = parent.to_path_buf();
            }
            _ => return false,
        }
    }
}

/// Pixel size of the cavity check, mm: fine enough for creases, coarse
/// enough to take about a second per figure.
const CAVITY_PIXEL: f64 = 0.05;

pub fn project(cwd: &Path, files: &Files, args: &ProjectArgs) -> Outcome {
    use slicecraft_application::ports::ResinProfiles;
    use slicecraft_application::resin::project as usecase_project;
    use slicecraft_formats::chitubox::profile::ChituboxProfiles;
    use slicecraft_formats::chitubox::ChituboxFiles;
    Outcome::from_result((|| {
        let config = load_config(cwd)?;
        let (printer, machine) = resin_printer(&config, args.printer.as_deref())?;
        let input = place(cwd, &args.input);
        for (what, path) in [("output", &args.output), ("profile", &args.profile)] {
            if path.as_deref().is_some_and(Files::is_memory) {
                bail!("{what} must be a file: CHITUBOX opens files, not memory projects");
            }
        }
        let output = match &args.output {
            Some(path) => place(cwd, path),
            None if Files::is_memory(&args.input) => {
                bail!("give output: {} is a memory project", args.input.display())
            }
            None => input.with_extension("chitubox"),
        };
        if output.extension().is_none_or(|e| e != "chitubox") {
            bail!(
                "the output {} must end in .chitubox, the only name CHITUBOX opens as a project",
                output.display()
            );
        }
        let profile = match &args.profile {
            Some(p) if p.as_os_str() == "none" => None,
            Some(p) => Some(place(cwd, p)),
            None => Some(output.with_extension("cfgx")),
        };
        let given = args.profile_template.as_ref().map(|t| place(cwd, t));
        if profile.is_none() && given.is_some() {
            bail!("profile_template needs a profile to write: leave profile out or name a file");
        }
        let profiles = ChituboxProfiles;
        // The template, given or installed, is found before anything is
        // guarded or written: the profile must never land on it.
        let template = match &profile {
            Some(_) => given
                .clone()
                .or_else(|| profiles.installed(&machine.machine_name)),
            None => None,
        };
        files.guard(cwd, &output, &[&args.input])?;
        let chitubox = slicecraft_formats::chitubox::profile::data_folder();
        for path in std::iter::once(&output).chain(profile.as_ref()) {
            if let Some(dir) = &chitubox {
                if inside(path, dir) {
                    bail!(
                        "{} is in CHITUBOX's own folder {}: slicecraft never writes there; write elsewhere and import it in CHITUBOX",
                        path.display(),
                        dir.display()
                    );
                }
            }
        }
        if let Some(p) = &profile {
            if p.extension().is_none_or(|e| e != "cfgx") {
                bail!(
                    "the profile {} must end in .cfgx, as CHITUBOX profiles do",
                    p.display()
                );
            }
            let mut reads: Vec<&Path> = vec![&output];
            if !Files::is_memory(&args.input) {
                reads.push(&input);
            }
            if let Some(t) = &template {
                reads.push(t);
            }
            refuse_overwrite(p, &reads)?;
        }
        let mut settings = settings(&machine, &config, &args.set)?;
        if machine.tilt_vat {
            settings = settings.for_tilt_vat();
        }
        settings.check().map_err(anyhow::Error::msg)?;
        // The profile is made, and its template checked, before anything
        // is written.
        let mut warnings = Vec::new();
        let made = match (&profile, &template) {
            (Some(_), Some(t)) => {
                let made = profiles.make(t, &settings, "slicecraft")?;
                if !made
                    .report
                    .machine
                    .trim()
                    .eq_ignore_ascii_case(machine.machine_name.trim())
                {
                    bail!(
                        "the CHITUBOX profile {} is for {}, not for {} ({}): give the printer's own profile, or printer for that machine",
                        t.display(),
                        made.report.machine,
                        machine.machine_name,
                        printer.id
                    );
                }
                Some(made)
            }
            (Some(_), None) => {
                warnings.push(format!(
                    "no profile written: CHITUBOX has no profile for {} installed here (looked in {}); export one from CHITUBOX (Settings > Export single profile) and give it as profile_template",
                    machine.machine_name,
                    chitubox.as_ref().map_or_else(
                        || "nowhere: HOME is not set".into(),
                        |d| d.join("Conf/MachineConfig").display().to_string()
                    )
                ));
                None
            }
            (None, _) => None,
        };
        let mut scene = files.scene(cwd, &args.input)?;
        let preset = args.supports.as_deref().filter(|p| *p != "none");
        let support_report = match preset {
            Some(preset) => {
                let replaced = slicecraft_application::resin::supports::remove_supports(&mut scene);
                if !args.keep_position {
                    center_scene(&mut scene);
                }
                let request = support_request(
                    preset,
                    &args.support_set,
                    &[],
                    &[],
                    settings.layer_height,
                    None,
                    None,
                    threads(args.threads),
                )?;
                let mut r =
                    slicecraft_application::resin::supports::add_supports(&mut scene, &request)?;
                r.replaced |= replaced;
                Some(r)
            }
            None => {
                if !args.support_set.is_empty() {
                    bail!("support_set needs supports (light, medium, or heavy)");
                }
                if !args.keep_position {
                    center_scene(&mut scene);
                }
                None
            }
        };
        let built = usecase_project::build(&scene)?;
        warnings.extend(usecase_project::warnings(&built, &machine.plate));
        let min_cavity = args
            .min_cavity
            .unwrap_or(slicecraft_application::resin::cavities::MIN_VOLUME);
        if !min_cavity.is_finite() || min_cavity < 0.0 {
            bail!("min_cavity must be 0 or more mm³");
        }
        let cavities = (!args.no_cavity_check).then(|| {
            usecase_project::check_cavities(
                &built,
                settings.layer_height,
                CAVITY_PIXEL,
                threads(args.threads),
                min_cavity,
            )
        });
        let replaced = output.exists();
        let bytes = usecase_project::write(
            &built,
            &ChituboxFiles,
            &SoftwareRenderer::default(),
            &output,
        )?;
        let mut notes = written(&output, replaced);
        let written_profile = match (made, &profile) {
            (Some(mut made), Some(path)) => {
                let had = path.exists();
                profiles.write(&made, path)?;
                notes.push_str(&written(path, had));
                made.report.path = path.display().to_string();
                Some(made.report)
            }
            _ => None,
        };
        let mut models = usecase_project::summarize(&built);
        for (m, c) in models.iter_mut().zip(cavities.into_iter().flatten()) {
            if c.count > 0 {
                warnings.push(format!(
                    "{}: {}",
                    m.name,
                    slicecraft_application::resin::cavities::summary(&c)
                ));
            }
            m.cavities = Some(c);
        }
        let report = ProjectReport {
            output: output.display().to_string(),
            bytes,
            printer: printer.id.to_string(),
            models,
            supports: support_report,
            profile: written_profile,
            settings,
            warnings,
        };
        Ok(Outcome::report(&report, args.format.is_json(), || {
            project_text(&report, &format!("{} {}", printer.vendor, printer.model))
        })?
        .after(&notes))
    })())
}

fn info_text(info: &SliceInfo, layers: bool) -> String {
    let p = &info.plate;
    let s = &info.settings;
    let [w, d] = p.size_mm();
    let mut out = format!(
        "{} for \"{}\"\n{} x {} px, {:.0} x {:.0} µm, {:.2} x {:.2} mm, Z {:.0} mm{}\n{} layers of {} mm, {:.2} mm tall\nexposure {} s, bottom {} s x {} layers, transition {}\nwaits: before cure {} s, after cure {} s, after lift {} s (bottom {} / {} / {})\nlift {} mm @ {} + {} mm @ {}, retract @ {} mm/min\nlight PWM {} (bottom {}), anti-aliasing {}\nprint time {}, resin {:.2} ml\n",
        info.version,
        info.machine_name,
        p.width_px,
        p.height_px,
        p.pixel_mm[0] * 1000.0,
        p.pixel_mm[1] * 1000.0,
        w,
        d,
        p.height_mm,
        if info.mirrored { ", mirrored LCD" } else { "" },
        info.layers.len(),
        s.layer_height,
        info.layers.last().map_or(0.0, |l| l.z),
        s.exposure,
        s.bottom_exposure,
        s.bottom_layers,
        s.transition_layers,
        s.wait_before_cure,
        s.wait_after_cure,
        s.wait_after_lift,
        s.bottom_wait_before_cure,
        s.bottom_wait_after_cure,
        s.bottom_wait_after_lift,
        s.lift_height,
        s.lift_speed,
        s.lift_height2,
        s.lift_speed2,
        s.retract_speed,
        s.light_pwm,
        s.bottom_light_pwm,
        s.anti_aliasing,
        duration(info.print_seconds),
        info.volume_ml
    );
    if layers {
        out.push_str("layer       z  exposure      bytes\n");
        for (i, l) in info.layers.iter().enumerate() {
            out.push_str(&format!(
                "{i:>5} {:>7.3} {:>9.2} {:>10}\n",
                l.z, l.exposure, l.data_size
            ));
        }
    }
    out
}

pub fn info(cwd: &Path, args: &InfoArgs) -> Outcome {
    Outcome::from_result((|| {
        let reader = ResinFileStore.open(&place(cwd, &args.input))?;
        let info = reader.info().clone();
        let report = InfoReport {
            info: info.clone(),
            layer_count: info.layers.len(),
            layers: args.layers.then(|| info.layers.clone()),
        };
        Outcome::report(&report, args.format.is_json(), || {
            info_text(&info, args.layers)
        })
    })())
}

fn parse_crop(text: &str) -> Result<[u32; 4]> {
    let v: Vec<u32> = text
        .split(',')
        .map(|p| p.trim().parse())
        .collect::<Result<_, _>>()
        .with_context(|| format!("crop '{text}': use auto, full, or X0,Y0,X1,Y1"))?;
    match v.as_slice() {
        [a, b, c, d] if c > a && d > b => Ok([*a, *b, *c, *d]),
        _ => bail!("crop '{text}': use auto, full, or X0,Y0,X1,Y1 with X1 > X0 and Y1 > Y0"),
    }
}

pub fn layer(cwd: &Path, args: &LayerArgs) -> Outcome {
    Outcome::from_result((|| {
        let input = place(cwd, &args.input);
        let mut reader = ResinFileStore.open(&input)?;
        let info = reader.info().clone();
        let count = info.layers.len() as i64;
        let index = if args.index < 0 {
            count + args.index
        } else {
            args.index
        };
        if !(0..count).contains(&index) {
            bail!(
                "layer {} is outside 0..{} ({} layers)",
                args.index,
                count - 1,
                count
            );
        }
        let index = index as u32;
        let inline = args.output.as_deref() == Some(Path::new(INLINE));
        let (w, h) = (info.plate.width_px, info.plate.height_px);
        let crop = match args
            .crop
            .as_deref()
            .unwrap_or(if inline { "auto" } else { "full" })
        {
            "full" => None,
            "auto" => {
                let mut runs = Runs::default();
                reader.decode_layer(index, &mut runs)?;
                let margin = 40;
                runs.0
                    .iter()
                    .fold(None, |b: Option<[u32; 4]>, r| {
                        let [x0, y0, x1, y1] = b.unwrap_or([r.1, r.0, r.1 + r.2, r.0 + 1]);
                        Some([x0.min(r.1), y0.min(r.0), x1.max(r.1 + r.2), y1.max(r.0 + 1)])
                    })
                    .map(|[x0, y0, x1, y1]| {
                        [
                            x0.saturating_sub(margin),
                            y0.saturating_sub(margin),
                            (x1 + margin).min(w),
                            (y1 + margin).min(h),
                        ]
                    })
            }
            other => Some(parse_crop(other)?),
        };
        let [cx0, cy0, cx1, cy1] = crop.unwrap_or([0, 0, w, h]);
        let longest = (cx1 - cx0).max(cy1 - cy0);
        let step = args
            .step
            .unwrap_or(if inline { longest.div_ceil(2048) } else { 1 })
            .max(1);
        let buffer = SharedBuffer::default();
        let mut png = LayerPng::new(buffer.clone(), w, h, LayerPngOptions { step, crop })?;
        reader.decode_layer(index, &mut png)?;
        let size = png.size();
        png.finish()?;
        let bytes = buffer.take();
        let stem = input
            .file_stem()
            .map_or("slice".into(), |s| s.to_string_lossy().into_owned());
        let name = format!("{stem}-layer-{index}.png");
        let record = &info.layers[index as usize];
        let note = format!(
            "layer {index} of {count}, z {:.3} mm, exposure {} s, picture {} x {} px (step {step}{})\n",
            record.z,
            record.exposure,
            size.0,
            size.1,
            crop.map_or(String::new(), |c| format!(", crop {},{},{},{}", c[0], c[1], c[2], c[3]))
        );
        Ok(Outcome::file(
            name.clone(),
            MediaType::Png,
            bytes,
            Target::guarded(cwd, args.output.as_deref(), &name, &[&input])?,
        )
        .after(&note))
    })())
}

/// A `Write` the PNG encoder can own while the command keeps a handle.
#[derive(Clone, Default)]
struct SharedBuffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl SharedBuffer {
    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.0.lock().expect("buffer lock"))
    }
}

impl std::io::Write for SharedBuffer {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("buffer lock").extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn preview(cwd: &Path, args: &PreviewArgs) -> Outcome {
    Outcome::from_result((|| {
        let input = place(cwd, &args.input);
        let mut reader = ResinFileStore.open(&input)?;
        let which = args.which.as_deref().unwrap_or("large");
        let index = match which {
            "large" => 0,
            "small" => 1,
            other => bail!("which '{other}': use large or small"),
        };
        let previews = reader.previews()?;
        let p = previews
            .get(index)
            .context("the file has no such preview")?;
        let stem = input
            .file_stem()
            .map_or("slice".into(), |s| s.to_string_lossy().into_owned());
        let name = format!("{stem}-preview.png");
        Ok(Outcome::file(
            name.clone(),
            MediaType::Png,
            preview_png(p)?,
            Target::guarded(cwd, args.output.as_deref(), &name, &[&input])?,
        ))
    })())
}

pub fn edit(cwd: &Path, args: &EditArgs) -> Outcome {
    Outcome::from_result((|| {
        let input = place(cwd, &args.input);
        let output = place(cwd, &args.output);
        refuse_overwrite(&output, &[&input])?;
        let format = match &args.file_format {
            Some(f) => parse_format(f)?,
            None => parse_format(
                &output
                    .extension()
                    .map(|e| e.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            )?,
        };
        let info = ResinFileStore.open(&input)?.info().clone();
        let config = load_config(cwd)?;
        let chosen = config
            .resin
            .printer
            .as_deref()
            .unwrap_or(printer::DEFAULT_RESIN);
        let known = config
            .printers
            .by_machine_name(&info.machine_name, Some(chosen));
        let tilt_vat = match known {
            Some(m) => m.tilt_vat.then_some(m.tilt_seconds),
            // UVtools' rule: any Saturn 4 Ultra has a tilt vat.
            None => info
                .machine_name
                .to_ascii_lowercase()
                .contains("saturn 4 ultra")
                .then_some(printer::TILT_CYCLE_SECONDS),
        };
        let changes = parse_pairs(&args.set)?;
        let replaced = output.exists();
        let started = Instant::now();
        let summary = usecase::rewrite(
            &RewriteRequest {
                input: &input,
                output: &output,
                format,
                changes: &changes,
                keep_layer_exposure: args.keep_layer_exposure,
                tilt_vat,
                threads: threads(None),
            },
            &ResinFileStore,
            &progress("rewriting layer"),
        )?;
        let elapsed = started.elapsed().as_secs_f64();
        let outcome = Outcome::report(&summary, args.format.is_json(), || {
            format!("{}rewritten in {:.2} s\n", summary_text(&summary), elapsed)
        })?;
        Ok(outcome.after(&written(&output, replaced)))
    })())
}

/// Each setting with its description, from the `///` comments on
/// `ResinSettings` (through its JSON schema).
pub fn setting_help() -> Vec<(String, String)> {
    let schema = schemars::schema_for!(ResinSettings);
    schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .map(|props| {
            props
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        v["description"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn settings_list(cwd: &Path, args: &SettingsArgs) -> Outcome {
    Outcome::from_result((|| {
        let config = load_config(cwd)?;
        let (printer, machine) = resin_printer(&config, args.printer.as_deref())?;
        let s = settings(&machine, &config, &[])?;
        let value = serde_json::to_value(&s)?;
        Outcome::report(&s, args.format.is_json(), || {
            let mut out = format!(
                "{} {} settings (printer defaults, then slicecraft.yaml)\n",
                printer.vendor, printer.model
            );
            if machine.tilt_vat {
                out.push_str("tilt vat: lift and retract are fixed at 0.05 and the second stage at 0 when a file is written\n");
            }
            for (key, help) in setting_help() {
                out.push_str(&format!(
                    "{key:<24} {:<8} {help}\n",
                    value[&key].to_string()
                ));
            }
            out
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_has_help() {
        let value = serde_json::to_value(ResinSettings::default()).unwrap();
        let help = setting_help();
        assert_eq!(value.as_object().unwrap().len(), help.len());
        for (key, text) in help {
            assert!(!text.is_empty(), "{key} has no doc comment");
        }
    }
}
