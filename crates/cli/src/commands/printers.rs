//! `printers list` and `printers show`.

use std::path::Path;

use anyhow::Result;
use clap::Args;
use serde::Deserialize;
use slicecraft_domain::printer::{self, PrinterKind};

use super::args::OutputFormat;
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

pub fn list(_cwd: &Path, args: &ListArgs) -> Outcome {
    Outcome::from_result({
        let all = printer::catalog();
        Outcome::report(&all, args.format.is_json(), || {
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
                    format!("{:<20} {} {} ({kind})\n", p.id, p.vendor, p.model)
                })
                .collect()
        })
    })
}

pub fn show(_cwd: &Path, args: &ShowArgs) -> Outcome {
    Outcome::from_result((|| -> Result<Outcome> {
        let p = printer::find(&args.id).map_err(anyhow::Error::msg)?;
        Outcome::report(&p, args.format.is_json(), || {
            let mut out = format!("{} {} ({})\n", p.vendor, p.model, p.id);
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
                    "FDM printer\nbuild volume {} x {} x {} mm, nozzle {} mm, {} filament slot(s)\nslicer presets: printer \"{}\", process \"{}\", filament \"{}\"\nthumbnails: {}\n",
                    m.volume[0],
                    m.volume[1],
                    m.volume[2],
                    m.nozzle_diameter,
                    m.filament_slots,
                    m.slicer_printer,
                    m.slicer_process,
                    m.slicer_filament,
                    m.thumbnails.iter().map(|(w, h)| format!("{w}x{h} PNG")).collect::<Vec<_>>().join(", ")
                )),
            }
            out
        })
    })())
}
