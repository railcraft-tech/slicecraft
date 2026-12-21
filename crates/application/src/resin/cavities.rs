//! Cavities: empty space a model closes in on every side. Resin poured in
//! while printing stays trapped there, and CHITUBOX warns about it.
//!
//! Each layer's dark pixels (the gaps between its lit runs) are joined into
//! regions, and regions into spaces across layers, with union-find, as
//! islands are: no layer bitmap and no voxel grid. Touching diagonally
//! counts, in a layer and between layers, so empty space that leaks through
//! a crack one pixel wide is not taken for a cavity. A space that reaches
//! the edge of the frame, or the space under the first layer or over the
//! last, is outside; every other space is a cavity.

use std::collections::HashMap;

use serde::Serialize;
use slicecraft_domain::geometry::Vec3;
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::islands::{at_edge, gaps, links, regions, Region, Run};

use super::layers::Frame;

/// Cavities smaller than this, mm³, are listed apart by default: the
/// rounding of tight creases (a few pixels), which prints solid.
pub const MIN_VOLUME: f64 = 0.01;

/// The most cavities listed.
const LISTED: usize = 50;

/// One cavity: empty space closed in on every side.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Cavity {
    /// Its volume, mm³: the resin it would trap.
    pub volume: f64,
    /// Its centre, plate mm.
    pub centre: Vec3,
    /// Its lowest X, Y, Z, plate mm.
    pub min: Vec3,
    /// Its highest X, Y, Z, plate mm.
    pub max: Vec3,
    /// Its size along X, Y, Z, mm. A side of one or two pixels or layers is a crack the slicer's rounding closed, rather than a hollow.
    pub size: Vec3,
}

/// The cavities of a model.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct CavityReport {
    /// Layer height the model was sliced at, mm.
    pub layer_height: f64,
    /// Pixel size, mm.
    pub pixel_mm: f64,
    /// Layers looked at.
    pub layers: u32,
    /// Cavities of at least `min_volume`: hollows that trap resin. 0 means none.
    pub count: usize,
    /// Their volume together, mm³.
    pub volume: f64,
    /// The threshold, mm³.
    pub min_volume: f64,
    /// Smaller cavities: specks in tight creases, which print solid.
    pub small: usize,
    /// Their volume together, mm³.
    pub small_volume: f64,
    /// The cavities of at least `min_volume`, largest first, at most 50.
    pub cavities: Vec<Cavity>,
}

/// What is kept of one layer: its dark regions.
struct Layer {
    runs: Vec<Run>,
    labels: Vec<u32>,
    regions: Vec<Region>,
}

/// What a worker reports of one layer.
struct Facts {
    regions: Vec<Region>,
    /// Regions that reach the edge of the frame.
    edge: Vec<bool>,
    /// `(region, region below)` pairs of touching dark regions.
    links: Vec<(u32, u32)>,
}

fn find(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        parent[x as usize] = parent[parent[x as usize] as usize];
        x = parent[x as usize];
    }
    x
}

/// Sums of a space while its regions are gathered.
#[derive(Default)]
struct Space {
    pixels: u64,
    sum: [f64; 3],
    min: [f64; 3],
    max: [f64; 3],
}

/// Cavities of `mesh` sliced every `layer_height` mm at `pixel_mm` pixels
/// on `threads` threads; those under `min_volume` mm³ are only counted.
pub fn cavities(
    mesh: &Mesh,
    layer_height: f64,
    pixel_mm: f64,
    threads: usize,
    min_volume: f64,
) -> CavityReport {
    let mut report = CavityReport {
        layer_height,
        pixel_mm,
        layers: 0,
        count: 0,
        volume: 0.0,
        min_volume,
        small: 0,
        small_volume: 0.0,
        cavities: Vec::new(),
    };
    let Some(frame) = Frame::new(mesh, layer_height, pixel_mm, None) else {
        return report;
    };
    report.layers = frame.layers;
    let (w, h) = (frame.plate.width_px, frame.plate.height_px);
    let facts: Vec<Facts> = frame.scan(
        threads,
        |lit| {
            let runs = gaps(&lit, w, h);
            let (labels, regions) = regions(&runs);
            Layer {
                runs,
                labels,
                regions,
            }
        },
        |_, below, here| Facts {
            edge: here.regions.iter().map(|r| at_edge(r, w, h)).collect(),
            links: links(&below.runs, &below.labels, &here.runs, &here.labels),
            regions: here.regions.clone(),
        },
    );
    // Join dark regions up the layers; a space is outside when any of its
    // regions is at the edge, in the first layer, or in the last.
    let mut offset = Vec::with_capacity(facts.len() + 1);
    offset.push(0u32);
    for f in &facts {
        offset.push(offset.last().unwrap() + f.regions.len() as u32);
    }
    let total = *offset.last().unwrap() as usize;
    let mut parent: Vec<u32> = (0..total as u32).collect();
    for (i, f) in facts.iter().enumerate().skip(1) {
        for &(r, b) in &f.links {
            let (x, y) = (
                find(&mut parent, offset[i] + r),
                find(&mut parent, offset[i - 1] + b),
            );
            if x != y {
                parent[x as usize] = y;
            }
        }
    }
    let last = facts.len().saturating_sub(1);
    let mut outside = vec![false; total];
    for (i, f) in facts.iter().enumerate() {
        for (r, edge) in f.edge.iter().enumerate() {
            if *edge || i == 0 || i == last {
                let root = find(&mut parent, offset[i] + r as u32);
                outside[root as usize] = true;
            }
        }
    }
    let mut spaces: HashMap<u32, Space> = HashMap::new();
    for (i, f) in facts.iter().enumerate() {
        let (zlo, zhi) = (
            frame.z0 + f64::from(i as u32) * layer_height,
            frame.z0 + f64::from(i as u32 + 1) * layer_height,
        );
        for (r, g) in f.regions.iter().enumerate() {
            let root = find(&mut parent, offset[i] + r as u32);
            if outside[root as usize] {
                continue;
            }
            let s = spaces.entry(root).or_insert_with(|| Space {
                min: [f64::INFINITY; 3],
                max: [f64::NEG_INFINITY; 3],
                ..Space::default()
            });
            let [x0, y1] = frame.to_mm(f64::from(g.bounds[0]), f64::from(g.bounds[1]));
            let [x1, y0] = frame.to_mm(f64::from(g.bounds[2] + 1), f64::from(g.bounds[3] + 1));
            let [cx, cy] = frame.to_mm(g.centre.0 + 0.5, g.centre.1 + 0.5);
            let n = g.pixels as f64;
            s.pixels += g.pixels;
            s.sum[0] += cx * n;
            s.sum[1] += cy * n;
            s.sum[2] += (zlo + zhi) / 2.0 * n;
            for (k, (lo, hi)) in [(x0, x1), (y0, y1), (zlo, zhi)].into_iter().enumerate() {
                s.min[k] = s.min[k].min(lo);
                s.max[k] = s.max[k].max(hi);
            }
        }
    }
    let voxel = pixel_mm * pixel_mm * layer_height;
    let round = |v: f64, at: f64| (v * at).round() / at + 0.0;
    let mut found: Vec<Cavity> = Vec::new();
    for s in spaces.values() {
        let volume = s.pixels as f64 * voxel;
        if volume < min_volume {
            report.small += 1;
            report.small_volume += volume;
            continue;
        }
        let n = s.pixels as f64;
        found.push(Cavity {
            volume: round(volume, 1e4),
            centre: s.sum.map(|v| round(v / n, 100.0)),
            min: s.min.map(|v| round(v, 100.0)),
            max: s.max.map(|v| round(v, 100.0)),
            size: [0, 1, 2].map(|k| round(s.max[k] - s.min[k], 1000.0)),
        });
        report.volume += volume;
    }
    found.sort_by(|a, b| b.volume.total_cmp(&a.volume));
    report.count = found.len();
    report.volume = round(report.volume, 1e4);
    report.small_volume = round(report.small_volume, 1e4);
    found.truncate(LISTED);
    report.cavities = found;
    report
}

/// One line on what was found, for reports.
pub fn summary(r: &CavityReport) -> String {
    if r.count == 0 {
        let specks = if r.small > 0 {
            format!(
                " ({} speck(s) under {} mm³ in tight creases, {:.4} mm³ in all: they print solid)",
                r.small, r.min_volume, r.small_volume
            )
        } else {
            String::new()
        };
        return format!(
            "no cavity: no empty space is closed in at {} mm pixels{specks}",
            r.pixel_mm
        );
    }
    let biggest = &r.cavities[0];
    format!(
        "{} cavit{} closed in on every side, {:.3} mm³ of trapped resin; the largest {:.3} mm³ at X {:.2} Y {:.2} Z {:.2}, {:.2} x {:.2} x {:.2} mm: drill a drain hole into it, fill it, or leave it if the trapped resin does no harm",
        r.count,
        if r.count == 1 { "y" } else { "ies" },
        r.volume,
        biggest.volume,
        biggest.centre[0],
        biggest.centre[1],
        biggest.centre[2],
        biggest.size[0],
        biggest.size[1],
        biggest.size[2]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box with a hollow: an outer box and an inner one facing inward.
    fn hollow_box() -> Mesh {
        let mut m = Mesh::cuboid([0.0; 3], [10.0, 10.0, 10.0]);
        let mut inner = Mesh::cuboid([3.0, 3.0, 3.0], [7.0, 7.0, 7.0]);
        inner.flip();
        m.append(&inner);
        m
    }

    #[test]
    fn a_hollow_box_has_one_cavity_and_a_solid_one_none() {
        let r = cavities(&hollow_box(), 0.1, 0.1, 4, MIN_VOLUME);
        assert_eq!(r.count, 1, "{r:?}");
        let c = &r.cavities[0];
        assert!((c.volume - 64.0).abs() < 3.0, "{c:?}");
        for k in 0..3 {
            assert!((c.centre[k] - 5.0).abs() < 0.1, "{c:?}");
            assert!((c.size[k] - 4.0).abs() < 0.25, "{c:?}");
        }
        assert!(summary(&r).contains("1 cavity"));
        let solid = cavities(
            &Mesh::cuboid([0.0; 3], [10.0, 10.0, 10.0]),
            0.1,
            0.1,
            4,
            MIN_VOLUME,
        );
        assert_eq!((solid.count, solid.small), (0, 0), "{solid:?}");
        assert!(summary(&solid).starts_with("no cavity"));
    }

    #[test]
    fn a_cup_is_open_either_way_up() {
        let mut cup = Mesh::cuboid([0.0, 0.0, 0.0], [10.0, 10.0, 2.0]);
        for (min, max) in [
            ([0.0, 0.0, 2.0], [2.0, 10.0, 10.0]),
            ([8.0, 0.0, 2.0], [10.0, 10.0, 10.0]),
            ([2.0, 0.0, 2.0], [8.0, 2.0, 10.0]),
            ([2.0, 8.0, 2.0], [8.0, 10.0, 10.0]),
        ] {
            cup.append(&Mesh::cuboid(min, max));
        }
        let r = cavities(&cup, 0.1, 0.1, 4, MIN_VOLUME);
        assert_eq!(r.count, 0, "a cup is open at the top: {r:?}");
        // Upside down, a cup is open at the bottom: still no cavity.
        let mut flipped = cup.clone();
        flipped.transform(&slicecraft_domain::geometry::Transform::scale([
            1.0, 1.0, -1.0,
        ]));
        let r = cavities(&flipped, 0.1, 0.1, 4, MIN_VOLUME);
        assert_eq!(r.count, 0, "{r:?}");
    }

    #[test]
    fn a_small_hollow_is_only_counted() {
        let mut m = Mesh::cuboid([0.0; 3], [4.0, 4.0, 4.0]);
        let mut speck = Mesh::cuboid([2.0, 2.0, 2.0], [2.2, 2.2, 2.2]);
        speck.flip();
        m.append(&speck);
        let r = cavities(&m, 0.05, 0.05, 2, MIN_VOLUME);
        assert_eq!((r.count, r.small), (0, 1), "{r:?}");
        assert!(r.small_volume > 0.0 && r.small_volume < MIN_VOLUME);
        let all = cavities(&m, 0.05, 0.05, 2, 0.0);
        assert_eq!(all.count, 1, "{all:?}");
    }
}
