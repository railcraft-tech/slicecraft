//! `printers list` and `printers show`.

use std::path::Path;

use anyhow::Result;
use clap::Args;
use serde::Deserialize;
use slicecraft_domain::printer::{PrinterKind, Source};

use super::args::OutputFormat;
use super::files::Files;
use super::load_config;
use super::output::Outcome;

#[derive(Debug, Clone, Default, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowArgs {
    /// Printer id, for example saturn4-ultra-16k.
    pub id: String,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

/// `(slicecraft.yaml)` after a project printer's name.
fn from(source: Source) -> &'static str {
    match source {
        Source::BuiltIn => "",
        Source::Project => " (slicecraft.yaml)",
    }
}

pub fn list(cwd: &Path, files: &Files, args: &ListArgs) -> Outcome {
    Outcome::from_result((|| -> Result<Outcome> {
        let config = load_config(cwd)?;
        let all = config.printers.all();
        files.report(&all, args.format.is_json(), || {
            all.iter()
                .map(|p| {
                    let kind = match &p.kind {
                        PrinterKind::Resin(m) => format!(
                            "resin, {} x {} px, {}",
                            m.plate.width_px,
                            m.plate.height_px,
                            m.formats
                                .iter()
                                .map(|f| f.extension())
                                .collect::<Vec<_>>()
                                .join("/")
                        ),
                        PrinterKind::Fdm(m) => format!(
                            "FDM, {} x {} x {} mm, {} filament slot(s)",
                            m.volume[0], m.volume[1], m.volume[2], m.filament_slots
                        ),
                    };
                    format!(
                        "{:<20} {} {} ({kind}){}\n",
                        p.id,
                        p.vendor,
                        p.model,
                        from(p.source)
                    )
                })
                .collect()
        })
    })())
}

pub fn show(cwd: &Path, files: &Files, args: &ShowArgs) -> Outcome {
    Outcome::from_result((|| -> Result<Outcome> {
        let config = load_config(cwd)?;
        let p = config.printers.find(&args.id).map_err(anyhow::Error::msg)?;
        files.report(p, args.format.is_json(), || {
            let mut out = format!("{} {} ({}){}\n", p.vendor, p.model, p.id, from(p.source));
            match &p.kind {
                PrinterKind::Resin(m) => {
                    let [w, d] = m.plate.size_mm();
                    out.push_str(&format!(
                        "resin printer\nLCD {} x {} px, pixel {:.0} x {:.0} µm, {:.2} x {:.2} mm, build height {} mm\nfiles: {}\nmachine name: {}\nmirrored LCD: {}\ntilt vat: {}\n",
                        m.plate.width_px,
                        m.plate.height_px,
                        m.plate.pixel_mm[0] * 1000.0,
                        m.plate.pixel_mm[1] * 1000.0,
                        w,
                        d,
                        m.plate.height_mm,
                        m.formats.iter().map(|f| format!(".{}", f.extension())).collect::<Vec<_>>().join(", "),
                        m.machine_name,
                        m.mirrored,
                        m.tilt_vat
                    ));
                }
                PrinterKind::Fdm(m) => out.push_str(&format!(
                    "FDM printer\nbuild volume {} x {} x {} mm, nozzle {} mm ({} available), {} filament slot(s)\nslicer presets: printer \"{}\", process \"{}\", filament \"{}\"\nthumbnails: {}\nkeep-out areas: {}\n",
                    m.volume[0],
                    m.volume[1],
                    m.volume[2],
                    m.nozzle_diameter,
                    m.nozzles.iter().map(|n| n.diameter.to_string()).collect::<Vec<_>>().join(", "),
                    m.filament_slots,
                    m.slicer_printer,
                    m.slicer_process,
                    m.slicer_filament,
                    m.thumbnails.iter().map(|(w, h)| format!("{w}x{h} PNG")).collect::<Vec<_>>().join(", "),
                    if m.keepouts.is_empty() {
                        "none".to_string()
                    } else {
                        m.keepouts
                            .iter()
                            .map(|k| format!("{} [{}, {}, {}, {}]", k.name, k.area[0], k.area[1], k.area[2], k.area[3]))
                            .collect::<Vec<_>>()
                            .join("; ")
                    }
                )),
            }
            out
        })
    })())
}
