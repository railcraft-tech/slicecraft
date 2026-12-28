//! One layer of a G-code file: what is printed in it, in how many pieces,
//! and the colours to draw it in.

use std::io::{BufRead, Seek};
use std::sync::Arc;

use anyhow::{bail, Result};
use serde::Serialize;
use slicecraft_domain::fdm::layer::{links, pieces, united, Layer, LayerReader, Line, Role, Scan};
use slicecraft_domain::fdm::Color;
use slicecraft_domain::view::ViewFrame;

use crate::task::Task;

/// Which layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pick {
    /// By number, from 0; negative counts from the top, -1 is the last.
    Index(i64),
    /// The one printed at this height, mm.
    Z(f64),
}

/// What the colours of the picture mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coloring {
    /// The filament of each line.
    Slots,
    /// Walls, infill, supports, ... in the slicer preview's colours.
    Kinds,
    /// A colour per separate piece; red for one that rests on nothing.
    Pieces,
}

/// The lines of one kind and slot in a layer.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LineReport {
    /// The slicer's name: `Outer wall`, `Sparse infill`, `Support`, ...
    pub kind: String,
    /// Filament slot, 1-based; the G-code calls it T(slot-1).
    pub slot: u32,
    /// What the picture draws them in; none when it shows pieces.
    pub color: Option<Color>,
    /// Their length together, mm.
    pub length_mm: f64,
    /// The narrowest and the widest line, mm.
    pub width_mm: [f64; 2],
    /// Filament in them, grams. What a filament change purges into the waste
    /// chute or primes the nozzle with is in no line.
    pub grams: f64,
    /// Plate area they cover, X0, Y0, X1, Y1 in mm.
    pub bounds: [f64; 4],
}

/// Lines of the print that touch each other and no others in the layer.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct PieceReport {
    /// A point in it, X and Y in mm.
    pub at: [f64; 2],
    /// Plate area it covers, X0, Y0, X1, Y1 in mm.
    pub bounds: [f64; 4],
    /// Its lines' length times width, mm².
    pub area_mm2: f64,
    /// Filament slots in it, 1-based.
    pub slots: Vec<u32>,
    /// Whether it touches the bed, the layer below, or a support under it.
    /// One that does not is printed in the air. What grows on it in the next
    /// layers touches it, so is held here: `fdm_islands` follows it up.
    pub held: bool,
    /// What the picture draws it in, when it shows pieces.
    pub color: Option<Color>,
}

/// One layer of a G-code file.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LayerReport {
    /// The layer, from 0.
    pub index: u32,
    /// Layers in the file.
    pub layers: u32,
    /// Height of its top, mm.
    pub z: f64,
    /// Its thickness, mm.
    pub height: f64,
    /// What is printed, by kind and slot, in the order it first appears.
    pub lines: Vec<LineReport>,
    /// The separate pieces of the print, the largest first. Supports, skirt,
    /// brim, and prime tower are not counted, nor do they join pieces.
    pub pieces: Vec<PieceReport>,
    /// Times the nozzle goes over the plate without laying filament.
    pub travels: u32,
    /// The length of those moves, mm.
    pub travel_mm: f64,
    /// Times filament is pulled back.
    pub retractions: u32,
    /// How the picture's pixels map to the plate.
    pub frame: ViewFrame,
}

/// A line to draw, with round ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    /// X and Y on the plate, mm.
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub width: f64,
    pub color: Color,
}

/// A layer read from a file.
#[derive(Debug, Clone)]
pub struct LayerView {
    scan: Scan,
    index: usize,
    layer: Layer,
    pieces: Vec<PieceReport>,
    /// The piece each line is in; `None` for a line outside the print.
    piece_of: Vec<Option<u32>>,
}

/// The lines of a G-code file, one after another.
struct Lines<'a, R> {
    input: &'a mut R,
    task: &'a Task,
    buffer: Vec<u8>,
    count: u32,
}

impl<'a, R: BufRead> Lines<'a, R> {
    fn new(input: &'a mut R, task: &'a Task) -> Self {
        Self {
            input,
            task,
            buffer: Vec::new(),
            count: 0,
        }
    }

    fn next(&mut self) -> Result<Option<&str>> {
        self.buffer.clear();
        if self.input.read_until(b'\n', &mut self.buffer)? == 0 {
            return Ok(None);
        }
        self.count += 1;
        if self.count.is_multiple_of(1 << 16) {
            self.task.check()?;
        }
        // Only a comment holds anything but ASCII, a file name for example.
        Ok(Some(std::str::from_utf8(&self.buffer).unwrap_or("").trim()))
    }
}

/// The layers of a G-code file, one after another.
pub(super) struct Layers<'a, R> {
    lines: Lines<'a, R>,
    /// Gone after the last line.
    reader: Option<LayerReader>,
}

impl<'a, R: BufRead> Layers<'a, R> {
    pub(super) fn new(input: &'a mut R, task: &'a Task) -> Self {
        Self {
            lines: Lines::new(input, task),
            reader: Some(LayerReader::default()),
        }
    }

    pub(super) fn next(&mut self) -> Result<Option<Layer>> {
        while let Some(reader) = &mut self.reader {
            let Some(line) = self.lines.next()? else {
                return Ok(self.reader.take().and_then(LayerReader::finish));
            };
            if let Some(layer) = reader.line(line) {
                return Ok(Some(layer));
            }
        }
        Ok(None)
    }
}

/// Read one layer of the G-code `input`, streaming it twice.
pub fn read(input: &mut (impl BufRead + Seek), pick: Pick, task: &Task) -> Result<LayerView> {
    let mut scan = Scan::default();
    let mut lines = Lines::new(input, task);
    while let Some(line) = lines.next()? {
        scan.line(line);
    }
    let index = find(&scan, pick)?;
    let first = scan.below(index);
    input.rewind()?;
    let mut layers = Layers::new(input, task);
    let mut under: Vec<Layer> = Vec::new();
    let layer = loop {
        match layers.next()? {
            Some(layer) if layer.index == index => break layer,
            Some(layer) if layer.index >= first => under.push(layer),
            Some(_) => {}
            None => bail!("layer {index} is gone: the file changed while it was read"),
        }
    };

    let model: Vec<(usize, &Line)> = layer
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.role == Role::Model)
        .collect();
    let lines: Vec<&Line> = model.iter().map(|(_, l)| *l).collect();
    let below: Vec<(&Line, u32)> = under
        .iter()
        .flat_map(|l| l.lines.iter().map(|line| (&l.mark, line)))
        .filter(|(mark, line)| match line.role {
            Role::Model => layer.mark.lies_on(mark),
            Role::Support => true,
            Role::Aside => false,
        })
        .map(|(_, line)| (line, 0))
        .collect();
    let (found, labels) = pieces(&lines);
    let resting = links(&lines, &labels, &below);
    let mut reports: Vec<PieceReport> = found
        .iter()
        .zip(0..)
        .map(|(p, i)| PieceReport {
            at: p.at.map(|v| rounded(v, 2)),
            bounds: p.bounds.map(|v| rounded(v, 2)),
            area_mm2: rounded(p.area, 3),
            slots: Vec::new(),
            held: layer.mark.on_bed() || resting.contains(&(i, 0)),
            color: None,
        })
        .collect();
    let mut piece_of = vec![None; layer.lines.len()];
    for ((i, line), label) in model.iter().zip(labels) {
        piece_of[*i] = Some(label);
        let slots = &mut reports[label as usize].slots;
        let slot = line.slot as u32 + 1;
        if !slots.contains(&slot) {
            slots.push(slot);
        }
    }
    reports.iter_mut().for_each(|p| p.slots.sort_unstable());
    Ok(LayerView {
        scan,
        index,
        layer,
        pieces: reports,
        piece_of,
    })
}

/// The error for a file that names no layers.
pub(super) const NO_LAYERS: &str = "no layers: the G-code has no LAYER_CHANGE comments, which ElegooSlicer, OrcaSlicer, BambuStudio, and PrusaSlicer write";

fn find(scan: &Scan, pick: Pick) -> Result<usize> {
    let count = scan.layers.len();
    let (Some(first), Some(last)) = (scan.layers.first(), scan.layers.last()) else {
        bail!(NO_LAYERS);
    };
    match pick {
        Pick::Index(index) => {
            let from_start = if index < 0 {
                count as i64 + index
            } else {
                index
            };
            usize::try_from(from_start)
                .ok()
                .filter(|i| *i < count)
                .ok_or_else(|| {
                    anyhow::anyhow!("layer {index} is outside 0..{} ({count} layers)", count - 1)
                })
        }
        Pick::Z(z) => scan.at(z).ok_or_else(|| {
            anyhow::anyhow!(
                "no layer at z {z}: layer 0 ends at {} mm, layer {} at {} mm",
                first.z,
                count - 1,
                last.z
            )
        }),
    }
}

pub(super) fn rounded(v: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (v * k).round() / k
}

/// A line's colour in the slicers' preview.
fn kind_color(kind: &str) -> Color {
    Color(match kind {
        "Outer wall" | "External perimeter" => [255, 125, 56],
        "Inner wall" | "Perimeter" => [255, 230, 77],
        "Overhang wall" | "Overhang perimeter" => [31, 31, 255],
        "Sparse infill" | "Internal infill" => [176, 48, 41],
        "Internal solid infill" | "Solid infill" => [150, 84, 204],
        "Top surface" | "Top solid infill" => [240, 64, 64],
        "Bottom surface" => [102, 92, 199],
        "Ironing" => [255, 140, 105],
        "Bridge" | "Internal Bridge" | "Bridge infill" => [77, 128, 186],
        "Gap infill" | "Gap fill" => [128, 128, 128],
        "Support" | "Support material" => [0, 255, 0],
        "Support interface" | "Support material interface" => [0, 128, 0],
        "Support transition" => [0, 204, 102],
        "Skirt" | "Skirt/Brim" => [0, 135, 110],
        "Brim" => [0, 59, 110],
        "Prime tower" | "Wipe tower" => [179, 227, 171],
        _ => [94, 209, 148],
    })
}

/// For a slot whose colour the file does not give.
const UNKNOWN: Color = Color([128, 128, 128]);
/// Lines outside the print, when pieces are shown.
const BESIDE: Color = Color([200, 203, 208]);
/// A piece that rests on nothing.
const LOOSE: Color = Color([230, 25, 25]);
/// Pieces, over and over; no red, which means loose.
const PIECES: [Color; 8] = [
    Color([70, 130, 200]),
    Color([240, 170, 50]),
    Color([60, 165, 90]),
    Color([150, 100, 200]),
    Color([40, 175, 185]),
    Color([150, 105, 70]),
    Color([225, 120, 180]),
    Color([130, 145, 50]),
];

impl LayerView {
    /// The layer, from 0.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The area to show: the print, or all lines when the layer has none of
    /// it. `None` for a layer with no lines.
    pub fn bounds(&self) -> Option<[f64; 4]> {
        let area = |all: bool| {
            let lines = self.layer.lines.iter().zip(&self.piece_of);
            lines
                .filter(|(_, piece)| all || piece.is_some())
                .fold(None, |b, (l, _)| Some(united(b, l.bounds())))
        };
        area(false).or_else(|| area(true))
    }

    fn line_color(&self, line: &Line, piece: Option<u32>, coloring: Coloring) -> Color {
        match (coloring, piece) {
            (Coloring::Slots, _) => self.scan.filaments.color(line.slot).unwrap_or(UNKNOWN),
            (Coloring::Kinds, _) => kind_color(&line.kind),
            (Coloring::Pieces, None) => BESIDE,
            (Coloring::Pieces, Some(p)) => self.piece_color(p as usize),
        }
    }

    fn piece_color(&self, piece: usize) -> Color {
        if self.pieces[piece].held {
            PIECES[piece % PIECES.len()]
        } else {
            LOOSE
        }
    }

    /// The lines to draw, in the order they are printed.
    pub fn strokes(&self, coloring: Coloring) -> Vec<Stroke> {
        let lines = self.layer.lines.iter().zip(&self.piece_of);
        lines
            .map(|(l, piece)| Stroke {
                from: l.from,
                to: l.to,
                width: l.width,
                color: self.line_color(l, *piece, coloring),
            })
            .collect()
    }

    /// The layer in numbers, for a picture taken in `frame`.
    pub fn report(&self, coloring: Coloring, frame: ViewFrame) -> LayerReport {
        let mark = self.scan.layers[self.index];
        let mut groups: Vec<(&Arc<str>, usize, Totals)> = Vec::new();
        for l in &self.layer.lines {
            let known = groups
                .iter_mut()
                .position(|(kind, slot, _)| *slot == l.slot && **kind == l.kind);
            let at = known.unwrap_or_else(|| {
                groups.push((&l.kind, l.slot, Totals::default()));
                groups.len() - 1
            });
            groups[at].2.add(l);
        }
        let lines = groups
            .into_iter()
            .map(|(kind, slot, t)| LineReport {
                kind: kind.to_string(),
                slot: slot as u32 + 1,
                color: match coloring {
                    Coloring::Slots => Some(self.scan.filaments.color(slot).unwrap_or(UNKNOWN)),
                    Coloring::Kinds => Some(kind_color(kind)),
                    Coloring::Pieces => None,
                },
                length_mm: rounded(t.length, 1),
                width_mm: t.width.map(|w| rounded(w, 3)),
                grams: rounded(self.scan.filaments.grams(slot, t.fed), 4),
                bounds: t.bounds.unwrap_or_default().map(|v| rounded(v, 2)),
            })
            .collect();
        let mut pieces = self.pieces.clone();
        if coloring == Coloring::Pieces {
            for (i, p) in pieces.iter_mut().enumerate() {
                p.color = Some(self.piece_color(i));
            }
        }
        LayerReport {
            index: self.index as u32,
            layers: self.scan.layers.len() as u32,
            z: rounded(mark.z, 4),
            height: rounded(mark.height, 4),
            lines,
            pieces,
            travels: self.layer.travels,
            travel_mm: rounded(self.layer.travel_mm, 1),
            retractions: self.layer.retractions,
            frame,
        }
    }
}

/// Lines added up.
#[derive(Default)]
struct Totals {
    length: f64,
    fed: f64,
    width: [f64; 2],
    bounds: Option<[f64; 4]>,
}

impl Totals {
    fn add(&mut self, l: &Line) {
        let [least, most] = self.width;
        self.width = if self.bounds.is_none() {
            [l.width; 2]
        } else {
            [least.min(l.width), most.max(l.width)]
        };
        self.length += l.length();
        self.fed += l.fed;
        self.bounds = Some(united(self.bounds, l.bounds()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::view::View;
    use std::io::Cursor;

    /// A 10 mm bar with a skirt, and over it the bar in slot 2 with a loose
    /// dash beside it.
    const GCODE: &str = "\
; model caf\u{e9}.stl
M83
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.199997
T0
;TYPE:Skirt
;WIDTH:0.5
G1 X0 Y0
G1 X40 Y0 E1
;TYPE:Outer wall
;WIDTH:0.4
G1 X10 Y10
G1 X20 Y10 E.4
;LAYER_CHANGE
;Z:0.4
;HEIGHT:0.2
T1
G1 X10 Y10
G1 X20 Y10 E.4
G1 X10 Y10.35 F9000
G1 X20 Y10.35 E.4
;TYPE:Bridge
G1 X10 Y14
G1 X12 Y14 E.08
; filament_colour = #FF0000;#00FF00
; filament_density = 1.25,1.25
; filament_diameter = 1.75,1.75
";

    fn view(pick: Pick) -> Result<LayerView> {
        read(&mut Cursor::new(GCODE), pick, &Task::FREE)
    }

    fn report(pick: Pick, coloring: Coloring) -> LayerReport {
        let view = view(pick).unwrap();
        let frame = ViewFrame::fit(View::Top, [0.0; 2], [40.0; 2], 40, 40, 0.0);
        view.report(coloring, frame)
    }

    #[test]
    fn a_layer_is_told_in_numbers() {
        let r = report(Pick::Index(-1), Coloring::Slots);
        assert_eq!((r.index, r.layers, r.z, r.height), (1, 2, 0.4, 0.2));
        let wall = &r.lines[0];
        assert_eq!((wall.kind.as_str(), wall.slot), ("Outer wall", 2));
        assert_eq!(wall.color.unwrap().hex(), "#00FF00");
        assert_eq!((wall.length_mm, wall.width_mm), (20.0, [0.4, 0.4]));
        assert_eq!(wall.bounds, [9.8, 9.8, 20.2, 10.55]);
        // 0.8 mm of 1.75 mm filament at 1.25 g/cm³.
        assert_eq!(wall.grams, 0.0024);
        assert_eq!((r.travels, r.retractions), (3, 0));

        let held: Vec<bool> = r.pieces.iter().map(|p| p.held).collect();
        assert_eq!(held, [true, false], "the dash hangs in the air");
        assert_eq!(r.pieces[1].at, [11.0, 14.0]);
        assert_eq!(r.pieces[0].slots, [2]);
    }

    #[test]
    fn colours_mean_what_was_asked() {
        let kinds = report(Pick::Z(0.1), Coloring::Kinds);
        assert_eq!((kinds.index, kinds.height), (0, 0.2));
        assert_eq!(kinds.lines[1].color, Some(kind_color("Outer wall")));
        assert_eq!(kinds.pieces.len(), 1);
        assert!(kinds.pieces[0].held, "on the bed");

        let v = view(Pick::Index(1)).unwrap();
        let colors: Vec<Color> = v
            .strokes(Coloring::Pieces)
            .iter()
            .map(|s| s.color)
            .collect();
        assert_eq!(colors, [PIECES[0], PIECES[0], LOOSE]);
        let first = view(Pick::Index(0)).unwrap();
        assert_eq!(first.strokes(Coloring::Pieces)[0].color, BESIDE);
        // The picture is framed on the print, not on the skirt.
        assert_eq!(first.bounds(), Some([9.8, 9.8, 20.2, 10.2]));
    }

    #[test]
    fn a_layer_that_is_not_there_is_refused_with_the_ones_that_are() {
        let error = |pick| view(pick).unwrap_err().to_string();
        assert_eq!(error(Pick::Index(2)), "layer 2 is outside 0..1 (2 layers)");
        assert_eq!(
            error(Pick::Index(-3)),
            "layer -3 is outside 0..1 (2 layers)"
        );
        assert_eq!(
            error(Pick::Z(3.0)),
            "no layer at z 3: layer 0 ends at 0.2 mm, layer 1 at 0.4 mm"
        );
        let other = read(&mut Cursor::new("G28\n"), Pick::Index(0), &Task::FREE);
        assert!(other.unwrap_err().to_string().starts_with("no layers"));
    }
}
