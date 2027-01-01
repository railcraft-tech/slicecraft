//! One layer of a sliced FDM print, read back from its G-code: the lines the
//! nozzle lays down, with their width, kind, and filament slot, and which of
//! them touch.
//!
//! G-code is read as a stream. [`LayerReader`] hands over one layer after
//! another, so that only a few are in memory. [`Scan`] is a quicker reading
//! before it, for a caller who asks for one layer: it lists the layers and
//! the filaments, whose colours the slicers write at the end.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::gcode::{comment, Filaments};
use super::moves::{Machine, Move};
use crate::sets::DisjointSets;

/// Where a layer is, from the comments at its start.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LayerMark {
    /// Its top, mm.
    pub z: f64,
    pub height: f64,
}

impl LayerMark {
    /// Its underside, mm.
    pub fn bottom(&self) -> f64 {
        self.z - self.height
    }

    /// Whether it lies on the bed.
    pub fn on_bed(&self) -> bool {
        self.bottom() <= BED
    }

    /// Whether something in the layer `lower`, printed before, can hold this
    /// one up. True for a few layers down, because of the gap left over
    /// supports, and at the same height: vase mode ends with a turn that
    /// rises no more.
    pub fn may_rest_on(&self, lower: &Self) -> bool {
        !self.on_bed() && lower.z <= self.z && lower.z > self.bottom() - SUPPORT_GAP
    }

    /// Whether the model's own lines in `lower`, not only its supports,
    /// touch this layer from below.
    pub fn lies_on(&self, lower: &Self) -> bool {
        lower.z > self.bottom() - MODEL_GAP
    }

    /// Take the layer's height from a comment at its start. Later ones are
    /// those of single lines.
    fn read(&mut self, section: &Section) {
        match section {
            Section::Z(z) if self.z == 0.0 => self.z = *z,
            Section::Height(h) if self.height == 0.0 => self.height = *h,
            _ => {}
        }
    }
}

/// `;LAYER_CHANGE` (OrcaSlicer, ElegooSlicer, PrusaSlicer) or
/// `; CHANGE_LAYER` (BambuStudio).
fn starts_layer(line: &str) -> bool {
    let text = line.strip_prefix(';').unwrap_or_default().trim();
    text == "LAYER_CHANGE" || text == "CHANGE_LAYER"
}

/// What a comment between the moves says about them.
enum Section<'a> {
    Kind(&'a str),
    Width(f64),
    Height(f64),
    Z(f64),
}

fn section(line: &str) -> Option<Section<'_>> {
    let (key, value) = comment(line)?;
    let number = || value.parse().ok().filter(|v: &f64| v.is_finite());
    match key {
        "TYPE" | "FEATURE" => Some(Section::Kind(value)),
        "WIDTH" | "LINE_WIDTH" => number().map(Section::Width),
        "HEIGHT" | "LAYER_HEIGHT" => number().filter(|h| *h > 0.0).map(Section::Height),
        "Z" | "Z_HEIGHT" => number().map(Section::Z),
        _ => None,
    }
}

/// The widest line taken as it says, mm. Wider ones come from damaged files,
/// or from a prime on the spot in a file that names no widths.
const WIDEST: f64 = 5.0;
/// How far from the origin the nozzle can be, mm. A move past it is damaged.
const FARTHEST: f64 = 10_000.0;

/// The first reading: every layer, and the filaments.
#[derive(Debug, Clone, Default)]
pub struct Scan {
    pub layers: Vec<LayerMark>,
    pub filaments: Filaments,
}

impl Scan {
    /// Feed one line, in order.
    pub fn line(&mut self, line: &str) {
        if !line.starts_with(';') {
            return;
        }
        if starts_layer(line) {
            self.layers.push(LayerMark::default());
            return;
        }
        if let Some(section) = section(line) {
            if let Some(mark) = self.layers.last_mut() {
                mark.read(&section);
            }
        } else if let Some((key, value)) = comment(line) {
            self.filaments.read(key, value);
        }
    }

    /// The layer printed at height `z`. The first in the file, when objects
    /// are printed one after another.
    pub fn at(&self, z: f64) -> Option<usize> {
        self.layers
            .iter()
            .position(|l| z > l.bottom() - 1e-4 && z <= l.z + 1e-4)
    }

    /// The first of the layers that can hold up layer `index`, which are the
    /// ones right before it; `index` itself on the bed.
    pub fn below(&self, index: usize) -> usize {
        let mark = self.layers[index];
        let under = self.layers[..index].iter().rev();
        index - under.take_while(|l| mark.may_rest_on(l)).count()
    }
}

/// A layer starting no higher than this lies on the bed, mm.
const BED: f64 = 0.05;
/// How far under a layer the top of a support that holds it can be, mm: the
/// slicers leave a gap so that supports come off.
const SUPPORT_GAP: f64 = 0.35;
/// How far under a layer a layer of the model still touches it, mm.
const MODEL_GAP: f64 = 0.05;
/// Lines this close touch, mm: G-code has three decimals.
const TOUCH: f64 = 0.01;

/// What lines are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The print itself.
    Model,
    Support,
    /// Skirt, brim, prime tower, the printer's own G-code: holds nothing and
    /// joins nothing.
    Aside,
}

impl Role {
    /// By the slicer's name for a kind of line.
    fn of(kind: &str) -> Self {
        let kind = kind.to_ascii_lowercase();
        if kind.starts_with("support") {
            Self::Support
        } else if ["skirt", "brim", "tower", "custom"]
            .iter()
            .any(|other| kind.contains(other))
        {
            Self::Aside
        } else {
            Self::Model
        }
    }
}

/// Filament laid down in a straight line.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub width: f64,
    /// The slicer's name for it: `Outer wall`, `Sparse infill`, ...
    pub kind: Arc<str>,
    pub role: Role,
    /// Filament slot, from 0.
    pub slot: usize,
    /// Filament used, mm.
    pub fed: f64,
}

impl Line {
    pub fn length(&self) -> f64 {
        (self.to[0] - self.from[0]).hypot(self.to[1] - self.from[1])
    }

    /// The area it covers, `[x0, y0, x1, y1]`.
    pub fn bounds(&self) -> [f64; 4] {
        let r = self.width / 2.0;
        [
            self.from[0].min(self.to[0]) - r,
            self.from[1].min(self.to[1]) - r,
            self.from[0].max(self.to[0]) + r,
            self.from[1].max(self.to[1]) + r,
        ]
    }

    /// Whether the plastic of both lines touches, seen from above.
    fn touches(&self, other: &Self) -> bool {
        let reach = (self.width + other.width) / 2.0 + TOUCH;
        distance_squared([self.from, self.to], [other.from, other.to]) <= reach * reach
    }
}

/// `a` and `b` as one area; `None` is no area yet.
pub fn united(a: Option<[f64; 4]>, b: [f64; 4]) -> [f64; 4] {
    a.map_or(b, |a| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// What the G-code does in one layer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layer {
    /// Its number, from 0.
    pub index: usize,
    pub mark: LayerMark,
    /// Lines in the order they are printed.
    pub lines: Vec<Line>,
    /// Times the nozzle goes over the plate without laying filament.
    pub travels: u32,
    pub travel_mm: f64,
    /// Times filament is pulled back.
    pub retractions: u32,
}

/// Reads the layers one after another.
#[derive(Debug)]
pub struct LayerReader {
    /// The layer being read; none in the start G-code.
    layer: Option<Layer>,
    machine: Machine,
    kind: Arc<str>,
    role: Role,
    width: Option<f64>,
    height: f64,
    travelling: bool,
}

impl Default for LayerReader {
    fn default() -> Self {
        Self {
            layer: None,
            machine: Machine::default(),
            kind: "Undefined".into(),
            role: Role::Model,
            width: None,
            height: 0.2,
            travelling: false,
        }
    }
}

impl LayerReader {
    /// Feed one line, in order. Gives a layer once the next one begins.
    pub fn line(&mut self, line: &str) -> Option<Layer> {
        if !line.starts_with(';') {
            self.moves(line);
            return None;
        }
        if starts_layer(line) {
            self.travelling = false;
            let index = self.layer.as_ref().map_or(0, |l| l.index + 1);
            return self.layer.replace(Layer {
                index,
                ..Layer::default()
            });
        }
        let section = section(line)?;
        if let Some(layer) = &mut self.layer {
            layer.mark.read(&section);
        }
        match section {
            Section::Kind(kind) if *kind != *self.kind => {
                self.kind = kind.into();
                self.role = Role::of(kind);
            }
            Section::Width(width) => self.width = Some(width),
            Section::Height(height) => self.height = height,
            _ => {}
        }
        None
    }

    /// The last layer, after the last line.
    pub fn finish(self) -> Option<Layer> {
        self.layer
    }

    fn moves(&mut self, line: &str) {
        let held = self.machine.retracted();
        let Some(m) = self.machine.run(line) else {
            return;
        };
        let Some(layer) = &mut self.layer else {
            return;
        };
        if held == 0.0 && self.machine.retracted() > 0.0 {
            layer.retractions += 1;
        }
        let near = |p: [f64; 2]| p.iter().all(|v| v.abs() <= FARTHEST);
        if !m.over_plate() || !near([m.from[0], m.from[1]]) || !m.points().all(near) {
            return;
        }
        if m.fed > 0.0 {
            self.travelling = false;
            self.lay(&m);
        } else {
            layer.travel_mm += length(&m);
            if !self.travelling {
                self.travelling = true;
                layer.travels += 1;
            }
        }
    }

    fn lay(&mut self, m: &Move) {
        let Some(layer) = &mut self.layer else {
            return;
        };
        let total = length(m);
        // The slicers name every width; a line without one is as wide as
        // its filament (1.75 mm) makes it.
        let width = self.width.filter(|w| *w > 0.0).unwrap_or_else(|| {
            let area = m.fed * 1.75 * 1.75 * std::f64::consts::FRAC_PI_4 / total;
            area / self.height + self.height * (1.0 - std::f64::consts::FRAC_PI_4)
        });
        let width = width.min(WIDEST);
        let mut from = [m.from[0], m.from[1]];
        for to in m.points() {
            let part = (to[0] - from[0]).hypot(to[1] - from[1]);
            layer.lines.push(Line {
                from,
                to,
                width,
                kind: Arc::clone(&self.kind),
                role: self.role,
                slot: self.machine.tool(),
                fed: m.fed * part / total,
            });
            from = to;
        }
    }
}

/// The way a move goes over the plate, mm.
fn length(m: &Move) -> f64 {
    let mut from = [m.from[0], m.from[1]];
    m.points()
        .map(|to| {
            let part = (to[0] - from[0]).hypot(to[1] - from[1]);
            from = to;
            part
        })
        .sum()
}

/// Lines joined by touching.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// The area it covers, `[x0, y0, x1, y1]`.
    pub bounds: [f64; 4],
    /// The middle of its longest line: a point that is surely in it.
    pub at: [f64; 2],
    /// Its lines' length times width, mm².
    pub area: f64,
}

/// Lines within reach of each other, by square cells of the plate.
struct Cells(Vec<([i32; 2], u32)>);

/// Pieces of a cell's length all lines are cut into at most. A layer has some
/// 100 m of lines, a fortieth of this.
const MOST_CUTS: f64 = 4e6;

impl Cells {
    /// Lines numbered from 0 in the order given.
    fn new<'a>(lines: impl Iterator<Item = &'a Line> + Clone) -> Self {
        // A few lines wide, so a cell holds a few lines; more for lines so
        // long that a damaged file would fill the memory with cells.
        let total: f64 = lines.clone().map(Line::length).sum();
        let side = (total / MOST_CUTS).max(1.0);
        let mut cells = Vec::new();
        for (i, line) in lines.enumerate() {
            // Cut to a cell's length, so that a long diagonal line does not
            // fill the whole box around it.
            let cuts = (line.length() / side).ceil().max(1.0);
            let reach = (line.width + TOUCH) / 2.0;
            let along = |k: f64, axis: usize| {
                line.from[axis] + (line.to[axis] - line.from[axis]) * k / cuts
            };
            let mut before: Option<[i32; 4]> = None;
            for k in 0..cuts as u32 {
                let (a, b) = (f64::from(k), f64::from(k) + 1.0);
                let cell = |v: f64| (v / side).floor() as i32;
                let span = |axis: usize| {
                    let (p, q) = (along(a, axis), along(b, axis));
                    (cell(p.min(q) - reach), cell(p.max(q) + reach))
                };
                let ((x0, x1), (y0, y1)) = (span(0), span(1));
                for x in x0..=x1 {
                    for y in y0..=y1 {
                        let known = before.is_some_and(|[a0, b0, a1, b1]| {
                            (a0..=a1).contains(&x) && (b0..=b1).contains(&y)
                        });
                        if !known {
                            cells.push(([x, y], i as u32));
                        }
                    }
                }
                before = Some([x0, y0, x1, y1]);
            }
        }
        cells.sort_unstable();
        Self(cells)
    }

    /// The lines of each cell that has any.
    fn groups(&self) -> impl Iterator<Item = &[([i32; 2], u32)]> {
        self.0.chunk_by(|a, b| a.0 == b.0)
    }
}

/// The separate pieces `lines` make, the largest first, and the piece each
/// line is in.
pub fn pieces(lines: &[&Line]) -> (Vec<Piece>, Vec<u32>) {
    let mut sets = DisjointSets::new(lines.len());
    // Lines printed one after another mostly touch; the rest is cheaper then.
    for i in 1..lines.len() {
        if lines[i - 1].touches(lines[i]) {
            sets.join(i as u32 - 1, i as u32);
        }
    }
    for group in Cells::new(lines.iter().copied()).groups() {
        for (k, (_, a)) in group.iter().enumerate() {
            for (_, b) in &group[k + 1..] {
                if sets.find(*a) != sets.find(*b) && lines[*a as usize].touches(lines[*b as usize])
                {
                    sets.join(*a, *b);
                }
            }
        }
    }
    let mut order: Vec<u32> = Vec::new();
    let mut found: Vec<Option<(Piece, f64)>> = vec![None; lines.len()];
    let roots: Vec<u32> = (0..lines.len() as u32).map(|i| sets.find(i)).collect();
    for (line, root) in lines.iter().zip(&roots) {
        let length = line.length();
        let (piece, longest) = found[*root as usize].get_or_insert_with(|| {
            order.push(*root);
            let piece = Piece {
                bounds: line.bounds(),
                at: line.from,
                area: 0.0,
            };
            (piece, -1.0)
        });
        piece.bounds = united(Some(piece.bounds), line.bounds());
        piece.area += length * line.width;
        if length > *longest {
            *longest = length;
            piece.at = [
                (line.from[0] + line.to[0]) / 2.0,
                (line.from[1] + line.to[1]) / 2.0,
            ];
        }
    }
    let area = |root: &u32| found[*root as usize].as_ref().map_or(0.0, |(p, _)| p.area);
    order.sort_by(|a, b| area(b).total_cmp(&area(a)));
    let mut number = vec![0; lines.len()];
    for (n, root) in order.iter().enumerate() {
        number[*root as usize] = n as u32;
    }
    let labels = roots.iter().map(|r| number[*r as usize]).collect();
    let pieces = order
        .iter()
        .filter_map(|root| found[*root as usize].take())
        .map(|(piece, _)| piece)
        .collect();
    (pieces, labels)
}

/// What pieces lie on: every pair of a piece, by the `labels` of its
/// `lines`, and the label of a line under it that it touches. Each once.
pub fn links<L: Copy + Ord>(
    lines: &[&Line],
    labels: &[u32],
    under: &[(&Line, L)],
) -> BTreeSet<(u32, L)> {
    let mut found = BTreeSet::new();
    if lines.is_empty() || under.is_empty() {
        return found;
    }
    // The lines under are numbered after the layer's own.
    let count = lines.len() as u32;
    let all = lines.iter().copied().chain(under.iter().map(|(l, _)| *l));
    let mut last = None;
    for group in Cells::new(all).groups() {
        let (own, below) = group.split_at(group.partition_point(|(_, i)| *i < count));
        for (_, a) in own {
            for (_, b) in below {
                let (line, label) = under[(*b - count) as usize];
                let pair = (labels[*a as usize], label);
                // Nearly always one that is known already.
                if last == Some(pair) || found.contains(&pair) {
                    continue;
                }
                if lines[*a as usize].touches(line) {
                    found.insert(pair);
                    last = Some(pair);
                }
            }
        }
    }
    found
}

/// The smallest distance between two segments, squared.
fn distance_squared(a: [[f64; 2]; 2], b: [[f64; 2]; 2]) -> f64 {
    let cross = |o: [f64; 2], p: [f64; 2], q: [f64; 2]| {
        (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0])
    };
    let apart = |[p, q]: [[f64; 2]; 2], [r, s]: [[f64; 2]; 2]| {
        let (c, d) = (cross(p, q, r), cross(p, q, s));
        (c > 0.0 && d < 0.0) || (c < 0.0 && d > 0.0)
    };
    if apart(a, b) && apart(b, a) {
        return 0.0;
    }
    let to_segment = |p: [f64; 2], [q, r]: [[f64; 2]; 2]| {
        let (dx, dy) = (r[0] - q[0], r[1] - q[1]);
        let l = dx * dx + dy * dy;
        let t = if l > 0.0 {
            (((p[0] - q[0]) * dx + (p[1] - q[1]) * dy) / l).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (x, y) = (q[0] + dx * t - p[0], q[1] + dy * t - p[1]);
        x * x + y * y
    };
    to_segment(a[0], b)
        .min(to_segment(a[1], b))
        .min(to_segment(b[0], a))
        .min(to_segment(b[1], a))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two layers as ElegooSlicer writes them: a square with a skirt, then
    /// the square and a loose dash in slot 2.
    const TWO: &str = "\
; filament_density: 1.26,1.20
M83
;TYPE:Custom
G1 X5 Y5 E9
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
T0
;TYPE:Skirt
;WIDTH:0.5
G1 X0 Y0 Z.2 F30000
G1 X30 Y0 E1
;TYPE:Outer wall
;WIDTH:0.42
G1 X10 Y10 F30000
G1 X20 Y10 E.4
G1 X20 Y20 E.4
G1 X10 Y20 E.4
G1 X10 Y10 E.4
;LAYER_CHANGE
;Z:0.5
;HEIGHT:0.3
G1 E-.8
G1 X12 Y12 E-.1
G1 X10 Y10 F30000
G1 E.9
G1 X20 Y10 E.4
G1 X20 Y20 E.4
;HEIGHT:0.2
;WIDTH:0.6
T1
G1 X25 Y15
G1 X26 Y15 E.1
; filament_colour = #FF0000;#00FF00
";

    fn read(text: &str) -> (Scan, Vec<Layer>) {
        let mut scan = Scan::default();
        let mut reader = LayerReader::default();
        let mut layers = Vec::new();
        for line in text.lines() {
            scan.line(line);
            layers.extend(reader.line(line));
        }
        layers.extend(reader.finish());
        (scan, layers)
    }

    #[test]
    fn layers_and_filaments_are_listed() {
        let (scan, layers) = read(TWO);
        let marks: Vec<(f64, f64)> = scan.layers.iter().map(|l| (l.z, l.height)).collect();
        assert_eq!(marks, [(0.2, 0.2), (0.5, 0.3)]);
        assert_eq!(scan.filaments.color(1).unwrap().hex(), "#00FF00");
        assert_eq!(scan.filaments.color(2), None);
        assert_eq!(
            [0.0, 0.2, 0.21, 0.5].map(|z| scan.at(z)),
            [0, 0, 1, 1].map(Some)
        );
        assert_eq!(scan.at(0.6), None);
        assert_eq!((scan.layers[0].on_bed(), scan.below(0)), (true, 0));
        assert_eq!((scan.layers[1].on_bed(), scan.below(1)), (false, 0));
        // Both readings agree.
        assert!(scan.layers.iter().eq(layers.iter().map(|l| &l.mark)));
        assert_eq!((layers[0].index, layers[1].index), (0, 1));
    }

    #[test]
    fn a_layer_has_its_lines_with_width_kind_and_slot() {
        let (_, layers) = read(TWO);
        let kinds: Vec<&str> = layers[0].lines.iter().map(|l| &*l.kind).collect();
        assert_eq!(kinds[..2], ["Skirt", "Outer wall"]);
        assert_eq!(kinds.len(), 5, "the start G-code is in no layer");
        assert_eq!(layers[0].lines[0].width, 0.5);
        let dash = &layers[1].lines[2];
        assert_eq!((dash.slot, dash.width, dash.length()), (1, 0.6, 1.0));
        assert_eq!((layers[1].travels, layers[1].retractions), (2, 1));
    }

    #[test]
    fn bambu_comments_are_read_too() {
        let text = "M83\n; CHANGE_LAYER\n; Z_HEIGHT: 0.24\n; LAYER_HEIGHT: 0.24\n; FEATURE: Inner wall\n; LINE_WIDTH: 0.45\nG1 X1 Y0\nG1 X9 E1\n";
        let (scan, layers) = read(text);
        assert_eq!(scan.layers[0].z, 0.24);
        assert_eq!(&*layers[0].lines[0].kind, "Inner wall");
        assert_eq!(layers[0].lines[0].width, 0.45);
    }

    #[test]
    fn touching_lines_are_one_piece_and_a_loose_one_has_no_link() {
        let (_, layers) = read(TWO);
        let model = |layer: usize| -> Vec<&Line> {
            let lines = layers[layer].lines.iter();
            lines.filter(|l| l.role == Role::Model).collect()
        };
        let first = model(0);
        assert_eq!(first.len(), 4, "a skirt is not the print");
        let (found, labels) = pieces(&first);
        assert_eq!((found.len(), labels), (1, vec![0; 4]));
        assert_eq!(found[0].bounds, [9.79, 9.79, 20.21, 20.21]);

        let second = model(1);
        let (found, labels) = pieces(&second);
        assert_eq!(labels, [0, 0, 1]);
        assert_eq!(found[1].at, [25.5, 15.0]);
        let under: Vec<(&Line, u32)> = first.iter().map(|l| (*l, 7)).collect();
        let on: Vec<(u32, u32)> = links(&second, &labels, &under).into_iter().collect();
        assert_eq!(on, [(0, 7)], "the dash touches nothing");
    }

    #[test]
    fn damaged_numbers_do_not_make_endless_lines() {
        let layer = |text: &str| {
            let start = ";LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;WIDTH:0.4\nM83\nG1 X10 Y0\n";
            let (_, mut layers) = read(&format!("{start}{text}\nG1 X20 Y0 E1\n"));
            let lines = layers.remove(0).lines;
            let count = pieces(&lines.iter().collect::<Vec<_>>()).0.len();
            (lines, count)
        };
        for width in ["inf", "nan", "1e300", "0", "-1"] {
            for height in ["0", "inf", "nan", "0.2"] {
                let (lines, _) = layer(&format!(";WIDTH:{width}\n;HEIGHT:{height}"));
                let w = lines[0].width;
                assert!(w > 0.0 && w <= WIDEST, "{width} {height}: {w}");
            }
        }
        // A prime while moving 1 µm, in a file without widths.
        assert_eq!(layer(";WIDTH:0\nG1 X10.001 Y0 E5").0[0].width, WIDEST);
        // Moves off any plate are left out, there and back.
        let far = format!("G1 X1{} E1\nG1 X10 E1", "0".repeat(400));
        for text in [
            "G1 X100000000 Y90000000 E1\nG1 X10 Y0 E1",
            "G3 X11 I1e9 E1",
            &far,
        ] {
            let (lines, count) = layer(text);
            assert!(lines.iter().all(|l| l.length() < 11.0), "{text}");
            assert_eq!(count, 1);
        }
    }

    #[test]
    fn very_long_lines_share_wider_cells_and_still_meet() {
        let long: Vec<Line> = (0..2000)
            .map(|i| line([-9000.0, f64::from(i) * 0.4], [9000.0, f64::from(i) * 0.4]))
            .collect();
        assert_eq!(pieces(&long.iter().collect::<Vec<_>>()).0.len(), 1);
    }

    #[test]
    fn slicers_name_lines_that_are_not_the_print() {
        let of = |kinds: &[&str]| -> Vec<Role> { kinds.iter().map(|k| Role::of(k)).collect() };
        let print = ["Outer wall", "Bridge", "External perimeter"];
        assert_eq!(of(&print), [Role::Model; 3]);
        let supports = ["Support", "Support interface", "Support material"];
        assert_eq!(of(&supports), [Role::Support; 3]);
        let aside = ["Skirt/Brim", "Brim", "Prime tower", "Wipe tower", "Custom"];
        assert_eq!(of(&aside), [Role::Aside; 5]);
    }

    fn line(from: [f64; 2], to: [f64; 2]) -> Line {
        Line {
            from,
            to,
            width: 0.4,
            kind: "Outer wall".into(),
            role: Role::Model,
            slot: 0,
            fed: 1.0,
        }
    }

    #[test]
    fn lines_touch_within_their_widths() {
        let a = line([0.0, 0.0], [200.0, 130.0]);
        let count = |b: Line| pieces(&[&a, &line([-9.0, 0.0], [-8.0, 0.0]), &b]).0.len();
        // Crossing far from both ends, and beside each other.
        assert_eq!(count(line([90.0, 70.0], [110.0, 60.0])), 2);
        let beside = |gap: f64| line([0.0, 130.0 + gap], [200.0, 260.0 + gap]);
        assert_eq!(count(beside(0.0)), 3);
        let up = 0.4 * (200f64.hypot(130.0) / 200.0);
        assert_eq!(count(line([0.0, up], [200.0, 130.0 + up])), 2);
        assert_eq!(count(line([0.0, up * 1.1], [200.0, 130.0 + up * 1.1])), 3);
        // End to end.
        assert_eq!(count(line([200.3, 130.0], [210.0, 130.0])), 2);
        assert_eq!(count(line([200.5, 130.0], [210.0, 130.0])), 3);
    }

    #[test]
    fn layers_a_support_gap_away_may_hold_but_only_the_next_is_lain_on() {
        let mark = |z: f64| LayerMark { z, height: 0.2 };
        let scan = Scan {
            layers: vec![mark(0.2), mark(0.4), mark(0.6), mark(0.8)],
            ..Scan::default()
        };
        assert_eq!(scan.below(3), 1);
        assert!(mark(0.8).lies_on(&mark(0.6)));
        assert!(!mark(0.8).lies_on(&mark(0.4)));
        // The last turn of a vase.
        assert!(mark(0.8).may_rest_on(&mark(0.8)) && mark(0.8).lies_on(&mark(0.8)));
        // The next object, printed from the bed again after this one.
        assert!(!mark(0.2).may_rest_on(&mark(0.8)));
        assert!(!mark(0.4).may_rest_on(&mark(0.8)));
    }
}
