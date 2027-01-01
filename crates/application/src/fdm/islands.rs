//! Islands of a sliced FDM print: pieces of a layer that rest on nothing, so
//! that they are printed in the air.
//!
//! The G-code is read once. Every piece is followed up the layers until it
//! joins something that stands on the bed or on a support; what it grew to by
//! then says how much of the print hangs on it, as in `resin::islands`.

use std::collections::{BTreeSet, VecDeque};
use std::io::BufRead;
use std::sync::{Arc, OnceLock};

use anyhow::{bail, Result};
use serde::Serialize;
use slicecraft_domain::fdm::layer::{links, pieces, Layer, LayerMark, Line, Piece, Role};
use slicecraft_domain::sets::DisjointSets;

use super::layer::{rounded, Layers, NO_LAYERS};
use crate::parallel::ordered;
use crate::task::Task;

/// One island: a piece that starts in the air.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FdmIsland {
    /// Its first layer, from 0: the `index` that `fdm_layer` takes.
    pub layer: u32,
    /// Height of that layer's top, mm.
    pub z: f64,
    /// A point in it, X and Y in mm.
    pub at: [f64; 2],
    /// Plate area it covers on its first layer, X0, Y0, X1, Y1 in mm.
    pub bounds: [f64; 4],
    /// Area on its first layer, mm².
    pub area_mm2: f64,
    /// Volume of what grows from it until it joins the rest of the print (or
    /// all of it, if it never does), mm³. Shared by islands that join each
    /// other before that.
    pub volume_mm3: f64,
    /// Filament slots on its first layer, 1-based.
    pub slots: Vec<u32>,
}

/// Every layer of a G-code file, checked for pieces printed in the air.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FdmIslandReport {
    /// Layers in the file.
    pub layers: u32,
    /// Islands found, all of them.
    pub count: usize,
    /// Those with 1 mm³ or more hanging on them, worth a look: less is a
    /// crumb or a hair that joins the print within a few layers.
    pub large: usize,
    /// The islands, the ones most hangs on first, 100 at most.
    pub islands: Vec<FdmIsland>,
    /// Layers in which the print is more than one piece.
    pub split_layers: u32,
    /// Layers in which the nozzle goes over the plate without laying
    /// filament. In vase mode only the bottom layers and the last do.
    pub layers_with_travels: u32,
}

/// Hanging volume from which [`FdmIslandReport::large`] counts an island, mm³.
pub const LARGE: f64 = 1.0;

/// Islands listed at most: the count tells of the rest, which are crumbs.
const LISTED: usize = 100;

/// A layer, and its pieces once a worker has found them.
struct Cut {
    layer: Layer,
    found: OnceLock<Found>,
}

/// The pieces of a layer.
struct Found {
    pieces: Vec<Piece>,
    /// The piece of each line of the print, in the lines' order.
    labels: Vec<u32>,
}

impl Cut {
    fn lines(&self) -> impl Iterator<Item = &Line> {
        self.layer.lines.iter().filter(|l| l.role == Role::Model)
    }

    /// Worked out by the first worker that asks: the one for this layer, or
    /// one for a layer above it.
    fn found(&self) -> &Found {
        self.found.get_or_init(|| {
            let (pieces, labels) = pieces(&self.lines().collect::<Vec<_>>());
            Found { pieces, labels }
        })
    }
}

/// What a piece can lie on: a piece, by its layer and number there, or
/// `None`, a support.
type Rest = Option<(usize, u32)>;

/// What is found in one layer.
struct LayerFacts {
    mark: LayerMark,
    /// Volume of each piece, mm³.
    volumes: Vec<f64>,
    /// What the pieces lie on.
    resting: BTreeSet<(u32, Rest)>,
    /// Pieces that lie on nothing.
    starts: Vec<u32>,
    /// Geometry and slot masks in start order, when details were requested.
    details: Vec<IslandDetails>,
    travels: bool,
}

struct IslandDetails {
    layer: u32,
    z: f64,
    piece: Piece,
    /// One bit per zero-based G-code tool index. Machine accepts T0 through T63.
    slots: u64,
}

impl IslandDetails {
    fn report(&self, volume_mm3: f64) -> FdmIsland {
        let mut mask = self.slots;
        let mut slots = Vec::with_capacity(mask.count_ones() as usize);
        while mask != 0 {
            slots.push(mask.trailing_zeros() + 1);
            mask &= mask - 1;
        }
        FdmIsland {
            layer: self.layer,
            z: rounded(self.z, 4),
            at: self.piece.at.map(|v| rounded(v, 2)),
            bounds: self.piece.bounds.map(|v| rounded(v, 2)),
            area_mm2: rounded(self.piece.area, 3),
            volume_mm3,
            slots,
        }
    }
}

/// Look at one layer. `under` are the layers that can hold it up.
fn look(cut: &Cut, under: &[Arc<Cut>], detailed: bool) -> LayerFacts {
    let (layer, mark) = (&cut.layer, cut.layer.mark);
    let Found { pieces, labels } = cut.found();
    let lines: Vec<_> = cut.lines().collect();
    let mut below: Vec<(&Line, Rest)> = Vec::new();
    for lower in under {
        let lines = lower.layer.lines.iter();
        below.extend(lines.filter(|l| l.role == Role::Support).map(|l| (l, None)));
        if mark.lies_on(&lower.layer.mark) {
            let labels = lower.found().labels.iter();
            let rests = labels.map(|piece| Some((lower.layer.index, *piece)));
            below.extend(lower.lines().zip(rests));
        }
    }
    let resting = links(&lines, labels, &below);
    let mut lies = vec![mark.on_bed(); pieces.len()];
    for (piece, _) in &resting {
        lies[*piece as usize] = true;
    }
    let starts: Vec<u32> = (0..)
        .zip(&lies)
        .filter_map(|(i, &lies)| (!lies).then_some(i))
        .collect();
    let details = if detailed && !starts.is_empty() {
        let mut slots = vec![0_u64; pieces.len()];
        for (line, &piece) in lines.iter().zip(labels) {
            slots[piece as usize] |= 1_u64 << line.slot;
        }
        starts
            .iter()
            .map(|&i| IslandDetails {
                layer: layer.index as u32,
                z: mark.z,
                piece: pieces[i as usize].clone(),
                slots: slots[i as usize],
            })
            .collect()
    } else {
        Vec::new()
    };
    LayerFacts {
        mark,
        volumes: pieces.iter().map(|p| p.area * mark.height).collect(),
        starts,
        details,
        resting,
        travels: layer.travels > 0,
    }
}

/// The print as far as it is known. Pieces are numbered through all layers.
#[derive(Default)]
struct Print {
    /// The number of each layer's first piece.
    first: Vec<u32>,
    /// Whether each piece is held up, by the bed, a support, or a held piece.
    held: Vec<bool>,
    /// Pieces that are not, joined with those they lie on.
    hanging: DisjointSets,
    /// Volume of each piece, mm³.
    volumes: Vec<f64>,
    /// Global piece numbers of every island, in layer and piece order.
    starts: Vec<u32>,
    /// Parallel to starts when details were requested.
    details: Vec<IslandDetails>,
    split_layers: u32,
    layers_with_travels: u32,
}

impl Print {
    /// Put the next layer on.
    fn add(&mut self, facts: LayerFacts) {
        let first = self.held.len() as u32;
        self.first.push(first);
        self.split_layers += u32::from(facts.volumes.len() > 1);
        self.layers_with_travels += u32::from(facts.travels);
        for volume in facts.volumes {
            self.hanging.add();
            self.held.push(facts.mark.on_bed());
            self.volumes.push(volume);
        }
        let number = |rest: Rest| rest.map(|(layer, piece)| self.first[layer] + piece);
        for (piece, rest) in &facts.resting {
            if number(*rest).is_none_or(|b| self.held[b as usize]) {
                self.held[(first + piece) as usize] = true;
            }
        }
        for (piece, rest) in &facts.resting {
            if let Some(b) = number(*rest) {
                if !self.held[(first + piece) as usize] && !self.held[b as usize] {
                    self.hanging.join(first + piece, b);
                }
            }
        }
        self.starts
            .extend(facts.starts.into_iter().map(|i| first + i));
        self.details.extend(facts.details);
    }

    fn report(mut self, limit: usize) -> FdmIslandReport {
        let mut volumes = vec![0.0; self.held.len()];
        for (piece, volume) in (0..).zip(&self.volumes) {
            if !self.held[piece as usize] {
                volumes[self.hanging.find(piece) as usize] += volume;
            }
        }
        let count = self.starts.len();
        let mut large = 0;
        let mut ranked = Vec::new();
        for (index, piece) in self.starts.into_iter().enumerate() {
            let volume = rounded(volumes[self.hanging.find(piece) as usize], 3);
            large += usize::from(volume >= LARGE);
            if limit != 0 {
                ranked.push((index, volume));
            }
        }
        // On equal rounded volumes, keep the original layer and piece order.
        let most_first =
            |a: &(usize, f64), b: &(usize, f64)| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0));
        if ranked.len() > limit {
            ranked.select_nth_unstable_by(limit, most_first);
            ranked.truncate(limit);
        }
        ranked.sort_unstable_by(most_first);
        let islands = ranked
            .into_iter()
            .map(|(index, volume)| self.details[index].report(volume))
            .collect();
        FdmIslandReport {
            layers: self.first.len() as u32,
            count,
            large,
            islands,
            split_layers: self.split_layers,
            layers_with_travels: self.layers_with_travels,
        }
    }
}

/// Check every layer of the G-code `input`, reading it once.
/// The detail limit is capped at 100 and applies only to the listed islands.
pub fn islands(
    input: &mut impl BufRead,
    threads: usize,
    limit: Option<usize>,
    task: &Task,
) -> Result<FdmIslandReport> {
    task.check()?;
    let limit = limit.unwrap_or(LISTED).min(LISTED);
    let mut layers = Layers::new(input, task);
    // The layers just read, which can hold up the next.
    let mut last: VecDeque<Arc<Cut>> = VecDeque::new();
    let mut print = Print::default();
    ordered(
        threads,
        || {
            let Some(layer) = layers.next()? else {
                return Ok(None);
            };
            let mark = layer.mark;
            let holds = |l: &&Arc<Cut>| mark.may_rest_on(&l.layer.mark);
            let under: Vec<Arc<Cut>> = last.iter().rev().take_while(holds).cloned().collect();
            let cut = Arc::new(Cut {
                layer,
                found: OnceLock::new(),
            });
            last.push_back(Arc::clone(&cut));
            // Supports can have layers of their own between the model's.
            if last.len() > KEPT {
                last.pop_front();
            }
            Ok(Some((cut, under)))
        },
        |(cut, under)| {
            task.check()?;
            Ok(look(&cut, &under, limit != 0))
        },
        |facts| {
            print.add(facts);
            Ok(())
        },
    )?;
    if print.first.is_empty() {
        bail!(NO_LAYERS);
    }
    Ok(print.report(limit))
}

/// Layers kept to look for what holds the next one.
const KEPT: usize = 16;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;
    use std::io::Cursor;

    /// G-code of layers 0.2 mm thick, each given as `(kind, x0, x1, y)`
    /// lines.
    fn gcode(layers: &[&[(&str, f64, f64, f64)]]) -> String {
        let mut out = String::from("M83\n");
        for (i, lines) in layers.iter().enumerate() {
            let z = (i + 1) as f64 * 0.2;
            write!(out, ";LAYER_CHANGE\n;Z:{z:.3}\n;HEIGHT:0.2\n;WIDTH:0.5\n").unwrap();
            for (kind, x0, x1, y) in *lines {
                write!(out, ";TYPE:{kind}\nG1 X{x0} Y{y}\nG1 X{x1} Y{y} E1\n").unwrap();
            }
        }
        out
    }

    fn check(text: &str) -> FdmIslandReport {
        let one = islands(&mut Cursor::new(text), 1, None, &Task::FREE).unwrap();
        let many = islands(&mut Cursor::new(text), 4, None, &Task::FREE).unwrap();
        assert_eq!(one, many);
        one
    }

    const WALL: (&str, f64, f64, f64) = ("Outer wall", 0.0, 20.0, 0.0);

    #[test]
    fn an_island_counts_what_hangs_on_it_until_it_joins_the_print() {
        // A dash beside the wall starts in layer 2 and grows from 2 to 4 mm;
        // a line in layer 4 fills the gap between them.
        let r = check(&gcode(&[
            &[WALL],
            &[WALL],
            &[WALL, ("Outer wall", 1.0, 3.0, 1.0)],
            &[WALL, ("Outer wall", 1.0, 5.0, 1.0)],
            &[
                WALL,
                ("Inner wall", 1.0, 5.0, 0.5),
                ("Outer wall", 1.0, 5.0, 1.0),
            ],
            &[WALL, ("Outer wall", 1.0, 5.0, 1.0)],
        ]));
        assert_eq!((r.layers, r.count, r.split_layers), (6, 1, 3));
        let i = &r.islands[0];
        assert_eq!((i.layer, i.z, i.at), (2, 0.6, [2.0, 1.0]));
        assert_eq!((i.area_mm2, i.slots.as_slice()), (1.0, &[1][..]));
        // 2 and 4 mm of a line 0.5 mm wide, 0.2 mm thick.
        assert_eq!(i.volume_mm3, 0.6);
    }

    #[test]
    fn a_support_holds_what_lies_over_its_gap() {
        let support = ("Support interface", 1.0, 3.0, 5.0);
        let dash = ("Outer wall", 1.0, 3.0, 5.0);
        let held = check(&gcode(&[&[WALL, support], &[WALL], &[WALL, dash]]));
        assert_eq!(held.count, 0);
        let beside = ("Support", 1.0, 3.0, 9.0);
        let loose = check(&gcode(&[&[WALL, beside], &[WALL], &[WALL, dash]]));
        assert_eq!(loose.count, 1);
        // Nor does a brim hold anything.
        let brim = check(&gcode(&[&[WALL, ("Brim", 1.0, 3.0, 5.0)], &[WALL, dash]]));
        assert_eq!(brim.count, 1);
    }

    #[test]
    fn islands_list_their_own_slots_once_in_order() {
        let text = gcode(&[&[WALL], &[WALL]]);
        let loose = "\
T63
G1 X1 Y5
G1 X2 Y5 E1
T0
G1 X3 Y5 E1
T63
G1 X4 Y5 E1
T1
G1 X1 Y8
G1 X2 Y8 E1
";
        let r = check(&format!("{text}{loose}"));
        assert_eq!(r.count, 2);
        assert_eq!(r.islands[0].slots, [1, 64]);
        assert_eq!(r.islands[1].slots, [2]);
    }

    #[test]
    fn the_most_hangs_first_and_objects_one_after_another_stand_alone() {
        let far = ("Outer wall", 0.0, 9.0, 50.0);
        let small = ("Outer wall", 0.0, 1.0, 30.0);
        let first = gcode(&[&[WALL], &[WALL, small], &[WALL, far], &[WALL, far]]);
        // The next object starts from the bed again, beside the first.
        let second = gcode(&[&[far], &[far]]);
        let r = check(&format!("{first}{second}"));
        let found: Vec<(u32, f64)> = r.islands.iter().map(|i| (i.layer, i.volume_mm3)).collect();
        assert_eq!(found, [(2, 1.8), (1, 0.1)]);
        assert_eq!((r.count, r.large), (2, 1));
        // The first line starts where the nozzle is.
        assert_eq!(r.layers_with_travels, 5);
    }

    #[test]
    fn detail_limits_preserve_totals_and_the_order_of_ties() {
        let kind = "Outer wall";
        let mut starts = vec![WALL, (kind, 0.0, 3.0, 2.0), (kind, 5.0, 8.0, 2.0)];
        starts.push((kind, 0.0, 9.996, 5.0));
        starts.extend((0..105).map(|i| (kind, 0.0, 1.0, 10.0 + f64::from(i) * 2.0)));
        let text = gcode(&[&[WALL], &starts, &[WALL, (kind, 0.0, 8.0, 2.0)]]);
        let report = check(&text);
        assert_eq!(
            (report.count, report.large, report.islands.len()),
            (108, 3, 100)
        );
        let volumes: Vec<_> = report.islands[..3].iter().map(|i| i.volume_mm3).collect();
        assert_eq!(volumes, [1.4, 1.4, 1.0]);
        assert_eq!(report.islands[0].at, [1.5, 2.0]);
        assert_eq!(report.islands[1].at, [6.5, 2.0]);
        assert_eq!(report.islands[3].at, [0.5, 10.0]);
        assert_eq!(report.islands[99].at, [0.5, 202.0]);
        for limit in [0, 1, 2, 4, 99, 100, 101] {
            let limited = islands(&mut Cursor::new(&text), 4, Some(limit), &Task::FREE).unwrap();
            assert_eq!(
                limited,
                FdmIslandReport {
                    islands: report.islands[..limit.min(100)].to_vec(),
                    ..report.clone()
                }
            );
        }
    }

    #[test]
    fn a_file_without_layers_is_refused() {
        let r = islands(&mut Cursor::new("G28\n"), 2, None, &Task::FREE);
        assert!(r.unwrap_err().to_string().starts_with("no layers"));
    }
}
