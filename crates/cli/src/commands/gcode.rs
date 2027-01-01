//! Sliced G-code, layer by layer: `fdm layer` shows one, `fdm islands` checks
//! them all.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Args, ValueEnum};
use serde::Deserialize;
use slicecraft_application::fdm::islands::{islands as find_islands, FdmIslandReport, LARGE};
use slicecraft_application::fdm::layer::{read, Coloring, LayerReport, LineReport, Pick};
use slicecraft_domain::view::{View, ViewFrame};
use slicecraft_render::{draw_grid, draw_strokes, preview_png};

use super::args::{threads, OutputFormat};
use super::files::Files;
use super::output::{place, Outcome, Target};

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerArgs {
    /// A .gcode file from ElegooSlicer, OrcaSlicer, BambuStudio, or PrusaSlicer.
    pub input: PathBuf,
    /// Layer number from 0. Negative counts from the top: -1 is the last.
    #[arg(allow_negative_numbers = true)]
    pub index: Option<i64>,
    /// Instead of index: the layer printed at this height, mm.
    #[arg(long)]
    pub z: Option<f64>,
    /// PNG file. inline returns the picture in the response. Defaults to <name>-layer-<index>.png.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// slots (default): filament colours; kinds: walls, infill, supports in the slicer preview's colours; pieces: a colour per separate piece, red for one that rests on nothing.
    #[arg(long, value_enum)]
    pub show: Option<Shown>,
    /// The picture's longer side in pixels. Defaults to 1024.
    #[arg(long)]
    pub size: Option<u32>,
    /// Plate X,Y (mm) of the picture's top-left corner; with mm_per_px, fixes the frame.
    #[arg(long, value_delimiter = ',', allow_hyphen_values = true)]
    pub origin: Option<Vec<f64>>,
    /// Millimetres per pixel; with origin, fixes the frame. Below 0.1 every line shows by itself.
    #[arg(long)]
    pub mm_per_px: Option<f64>,
    /// Draw a millimetre grid with labels every this many mm.
    #[arg(long)]
    pub grid: Option<f64>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IslandsArgs {
    /// A .gcode file from ElegooSlicer, OrcaSlicer, BambuStudio, or PrusaSlicer.
    pub input: PathBuf,
    /// Maximum island details to return. Use 0 for totals only.
    #[arg(long)]
    pub limit: Option<usize>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

/// What the colours mean: [`Coloring`] as an argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    /// Filament colours.
    Slots,
    /// Walls, infill, supports, ...
    Kinds,
    /// Separate pieces.
    Pieces,
}

/// Light grey, so that white filament shows.
const PLATE: [u8; 3] = [226, 229, 233];

fn open(path: &Path) -> Result<BufReader<File>> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    Ok(BufReader::with_capacity(1 << 20, file))
}

pub fn islands(cwd: &Path, files: &Files, args: &IslandsArgs) -> Outcome {
    Outcome::from_result((|| {
        let input = place(cwd, &args.input);
        let mut report = find_islands(&mut open(&input)?, threads(None), files.task())
            .with_context(|| format!("cannot check {}", input.display()))?;
        if let Some(limit) = args.limit {
            report.islands.truncate(limit);
        }
        Outcome::report(&report, args.format.is_json(), || {
            islands_text(&report, &args.input)
        })
    })())
}

fn islands_text(r: &FdmIslandReport, input: &Path) -> String {
    let mut out = if r.count == 0 {
        format!("{} layers: nothing starts in the air\n", r.layers)
    } else {
        format!(
            "{} layers: {} piece(s) start in the air, {} with {LARGE} mm³ or more hanging on them (listed first)\n",
            r.layers,
            r.count,
            r.large
        )
    };
    let shown = r.islands.len().min(SHOWN);
    for i in r.islands.iter().take(shown) {
        out.push_str(&format!(
            "  layer {} (z {}): {} mm² at {},{}, slot {}; {} mm³ hangs on it\n",
            i.layer,
            i.z,
            i.area_mm2,
            i.at[0],
            i.at[1],
            slots(&i.slots),
            i.volume_mm3
        ));
    }
    if r.count > shown && shown != 0 {
        out.push_str(&format!("  and {} more\n", r.count - shown));
    }
    out.push_str(&format!(
        "the print is more than one piece in {} layer(s); the nozzle travels without filament in {}\n",
        r.split_layers, r.layers_with_travels
    ));
    if let Some(i) = r.islands.first() {
        out.push_str(&format!(
            "to look at one: slicecraft fdm layer {} {} --show pieces\n",
            input.display(),
            i.layer
        ));
    }
    out
}

fn slots(slots: &[u32]) -> String {
    let names: Vec<String> = slots.iter().map(u32::to_string).collect();
    names.join(", ")
}

pub fn layer(cwd: &Path, files: &Files, args: &LayerArgs) -> Outcome {
    Outcome::from_result((|| {
        let pick = match (args.index, args.z) {
            (Some(index), None) => Pick::Index(index),
            (None, Some(z)) => Pick::Z(z),
            _ => bail!("give index (from 0, or -1 for the last layer) or z (mm), one of them"),
        };
        let input = place(cwd, &args.input);
        let view = read(&mut open(&input)?, pick, files.task())
            .with_context(|| format!("cannot read a layer of {}", input.display()))?;
        let Some(bounds) = view.bounds() else {
            bail!("layer {} lays no filament", view.index());
        };
        let coloring = match args.show.unwrap_or(Shown::Slots) {
            Shown::Slots => Coloring::Slots,
            Shown::Kinds => Coloring::Kinds,
            Shown::Pieces => Coloring::Pieces,
        };
        let frame = frame(args, bounds)?;
        let mut picture = draw_strokes(&frame, &view.strokes(coloring), PLATE);
        if let Some(spacing) = args.grid {
            draw_grid(&mut picture, &frame, spacing);
        }
        let report = view.report(coloring, frame);
        let stem = input
            .file_stem()
            .map_or("layer".into(), |s| s.to_string_lossy().into_owned());
        let name = format!("{stem}-layer-{}.png", report.index);
        let target = Target::guarded(cwd, args.output.as_deref(), &name, &[&input])?;
        Ok(
            Outcome::report(&report, args.format.is_json(), || text(&report))?.with_picture(
                name,
                preview_png(&picture)?,
                target,
            ),
        )
    })())
}

/// The frame asked for, or one around `bounds`.
fn frame(args: &LayerArgs, [x0, y0, x1, y1]: [f64; 4]) -> Result<ViewFrame> {
    let size = args.size.unwrap_or(1024).clamp(16, 4096);
    match (&args.origin, args.mm_per_px) {
        (None, None) => {
            let (w, h) = (x1 - x0, y1 - y0);
            // Long thin layers keep some height to be seen in.
            let side = |v: f64| {
                let share = (v / w.max(h)).clamp(0.25, 1.0);
                (f64::from(size) * share).round() as u32
            };
            Ok(ViewFrame::fit(
                View::Top,
                [x0, y0],
                [x1, y1],
                side(w),
                side(h),
                0.03,
            ))
        }
        (Some(o), Some(mm)) if o.len() == 2 && mm > 0.0 => Ok(ViewFrame {
            view: View::Top,
            origin: [o[0], o[1]],
            mm_per_px: mm,
            width: size,
            height: size,
        }),
        _ => bail!("give origin as X,Y and mm_per_px above 0 together"),
    }
}

/// Pieces and islands a report for a person lists.
const SHOWN: usize = 12;

fn text(r: &LayerReport) -> String {
    let mut out = format!(
        "layer {} of 0..{}, z {:.3} mm, {} mm thick\n",
        r.index,
        r.layers - 1,
        r.z,
        r.height
    );
    let area = |[x0, y0, x1, y1]: [f64; 4]| format!("X {x0}..{x1}, Y {y0}..{y1}");
    for l in &r.lines {
        let [least, most] = l.width_mm;
        out.push_str(&format!(
            "  {}, slot {}{}: {:.1} mm, {} mm wide, {:.3} g\n",
            l.kind,
            l.slot,
            l.color.map_or(String::new(), |c| format!(" {}", c.hex())),
            l.length_mm,
            if least == most {
                format!("{least}")
            } else {
                format!("{least} to {most}")
            },
            l.grams
        ));
    }
    let loose = r.pieces.iter().filter(|p| !p.held).count();
    out.push_str(&match r.pieces.len() {
        0 => "no lines of the print itself\n".to_string(),
        1 => "the print is one piece here\n".to_string(),
        n => format!("the print is {n} separate pieces here\n"),
    });
    if loose > 0 {
        out.push_str(&format!(
            "warning: {loose} of them rest on nothing in the layer below\n"
        ));
    }
    if r.pieces.len() > 1 || loose > 0 {
        // Loose ones first: they are what to look for.
        let (held, air): (Vec<_>, Vec<_>) = r.pieces.iter().enumerate().partition(|(_, p)| p.held);
        for (i, p) in air.iter().chain(&held).take(SHOWN) {
            out.push_str(&format!(
                "  piece {i}{}: {} mm² at {},{} ({}), slot {}{}\n",
                p.color.map_or(String::new(), |c| format!(" {}", c.hex())),
                p.area_mm2,
                p.at[0],
                p.at[1],
                area(p.bounds),
                slots(&p.slots),
                if p.held { "" } else { ": rests on nothing" }
            ));
        }
        if r.pieces.len() > SHOWN {
            out.push_str(&format!("  and {} more\n", r.pieces.len() - SHOWN));
        }
    }
    out.push_str(&format!(
        "{} travel(s) without filament ({:.0} mm), {} retraction(s)\n{}\n",
        r.travels,
        r.travel_mm,
        r.retractions,
        r.frame.describe()
    ));
    for l in r.lines.iter().filter(|l| !shown(l, &r.frame)) {
        out.push_str(&format!(
            "outside the picture: {}, slot {} ({})\n",
            l.kind,
            l.slot,
            area(l.bounds)
        ));
    }
    out
}

/// Whether any of `l` can be in the picture.
fn shown(l: &LineReport, frame: &ViewFrame) -> bool {
    let [x0, y0, x1, y1] = l.bounds;
    let far = frame.to_view(f64::from(frame.width), f64::from(frame.height));
    x1 > frame.origin[0] && x0 < far[0] && y0 < frame.origin[1] && y1 > far[1]
}
