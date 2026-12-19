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
    /// The slice file. Defaults to <name>.goo or <name>.ctb next to the input.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// Printer id. Defaults to resin.printer in slicecraft.yaml, then saturn4-ultra-16k.
    #[arg(long)]
    pub printer: Option<String>,
    /// goo or ctb. Defaults to the output's extension, then the printer's first format.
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
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InfoArgs {
    /// A .goo or .ctb file.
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
    /// A .goo or .ctb file.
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
    /// A .goo or .ctb file.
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
    /// A .goo or .ctb file.
    pub input: PathBuf,
    /// The new file. Its extension picks the format unless file_format is given.
    #[arg(short, long)]
    pub output: PathBuf,
    /// goo or ctb.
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
    let p = printer::find(id).map_err(anyhow::Error::msg)?;
    let machine = p
        .resin()
        .cloned()
        .with_context(|| format!("{id} is not a resin printer"))?;
    Ok((p, machine))
}

fn parse_format(text: &str) -> Result<ResinFormat> {
    ResinFormat::of_extension(text.trim_start_matches('.'))
        .with_context(|| format!("'{text}' is not a resin format: use goo or ctb"))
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
        let scene = files.scene(cwd, &args.input)?;
        let mut mesh = scene.world_mesh();
        if mesh.is_empty() {
            bail!("{} has no triangles", input.display());
        }
        if !args.keep_position {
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
        };
        let outcome = Outcome::report(&report, args.format.is_json(), || {
            format!(
                "{} for {} {}\n{}sliced in {:.2} s\n",
                format.extension().to_uppercase(),
                printer.vendor,
                printer.model,
                summary_text(&summary),
                elapsed
            )
        })?;
        Ok(outcome.after(&written(&output, replaced)))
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
        let known = printer::catalog()
            .iter()
            .filter_map(|p| p.resin().cloned())
            .find(|m| m.machine_name.eq_ignore_ascii_case(&info.machine_name));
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
