//! Islands of a model: where slicing finds a region with nothing under it.
//!
//! Layers are sliced in parallel, in small batches taken from a counter;
//! each layer's regions and which regions below they rest on are kept.
//! Then one pass up the layers follows every island until it joins
//! material that is held: what it grew to by then (its volume) says how
//! much of the model hangs on it, as PrusaSlicer follows small parts
//! upward before it ignores them.

use std::sync::atomic::{AtomicU32, Ordering};

use serde::Serialize;
use slicecraft_domain::geometry::Vec3;
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::islands::{links, regions, samples, LayerRuns};
use slicecraft_domain::resin::{cut_triangles, Plate, Rasterizer, SliceIndex};

/// One island: a region that starts in mid-air.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Island {
    /// Layer from 0, counted from where slicing started.
    pub layer: u32,
    /// Height of the layer's cut, mm.
    pub z: f64,
    /// Centre, plate mm.
    pub x: f64,
    /// Centre, plate mm.
    pub y: f64,
    /// A point inside it, plate mm: where a support would hold it.
    pub inside: Vec3,
    /// Points spread along it, about 5 mm apart, for an island longer than 1.7 mm (the inside point first).
    pub points: Vec<Vec3>,
    /// Area on its first layer, mm².
    pub area: f64,
    /// Volume of what grows from it until it joins held material (or the whole part, if it never does), mm³. Shared by islands that join before that.
    pub volume: f64,
}

/// What slicing found that starts in mid-air.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct IslandReport {
    /// Layer height used, mm.
    pub layer_height: f64,
    /// Pixel size used, mm.
    pub pixel_mm: f64,
    /// Layers looked at.
    pub layers: u32,
    /// Islands found, all of them.
    pub count: usize,
    /// The islands, lowest first.
    pub islands: Vec<Island>,
}

/// What a worker keeps of one layer.
#[derive(Default)]
struct LayerFacts {
    pixels: Vec<u64>,
    /// `(region, region below)` pairs.
    links: Vec<(u32, u32)>,
    /// Regions with nothing below, and their island.
    starts: Vec<(u32, Island)>,
}

fn find(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        parent[x as usize] = parent[parent[x as usize] as usize];
        x = parent[x as usize];
    }
    x
}

/// Islands of `mesh` sliced every `layer_height` mm from `base` (the
/// plate; `None` is the mesh's own bottom) at `pixel_mm` pixels, on
/// `threads` threads. The first layer stands on the plate, so it has none.
pub fn islands(
    mesh: &Mesh,
    layer_height: f64,
    pixel_mm: f64,
    threads: usize,
    base: Option<f64>,
) -> IslandReport {
    let b = mesh.bounds();
    let mut report = IslandReport {
        layer_height,
        pixel_mm,
        layers: 0,
        count: 0,
        islands: Vec::new(),
    };
    if b.is_empty() || layer_height <= 0.0 || pixel_mm <= 0.0 {
        return report;
    }
    // A plate of these pixels over the model, centred on it.
    let c = [(b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0];
    let mut local = mesh.clone();
    for v in &mut local.vertices {
        v[0] = (f64::from(v[0]) - c[0]) as f32;
        v[1] = (f64::from(v[1]) - c[1]) as f32;
    }
    let plate = Plate {
        width_px: ((b.max[0] - b.min[0]) / pixel_mm).ceil() as u32 + 4,
        height_px: ((b.max[1] - b.min[1]) / pixel_mm).ceil() as u32 + 4,
        pixel_mm: [pixel_mm, pixel_mm],
        height_mm: f64::INFINITY,
        mirror_x: false,
        mirror_y: false,
    };
    let z0 = base.unwrap_or(b.min[2]).min(b.min[2]);
    let layers = ((b.max[2] - z0) / layer_height).ceil().max(1.0) as u32;
    report.layers = layers;
    let z_of = |i: u32| z0 + (f64::from(i) + 0.5) * layer_height;
    let to_mm = |px: f64, py: f64| {
        [
            (px - f64::from(plate.width_px) / 2.0) * pixel_mm + c[0],
            (f64::from(plate.height_px) / 2.0 - py) * pixel_mm + c[1],
        ]
    };
    let index = SliceIndex::new(&local);
    // Batches of layers from a counter, so slow layers do not hold one thread.
    const BATCH: u32 = 24;
    let next = AtomicU32::new(0);
    let apart_px = 5.0 / pixel_mm;
    let long_px = 1.7 / pixel_mm;
    let mut facts: Vec<(u32, Vec<LayerFacts>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads.clamp(1, 64))
            .map(|_| {
                let (index, plate, local, next) = (&index, &plate, &local, &next);
                scope.spawn(move || {
                    let mut out = Vec::new();
                    let mut raster = Rasterizer::new(1);
                    let mut edges = Vec::new();
                    loop {
                        let start = next.fetch_add(BATCH, Ordering::Relaxed);
                        if start >= layers {
                            break;
                        }
                        let end = (start + BATCH).min(layers);
                        let mut cutter = index.cutter();
                        let mut layer =
                            |i: u32, cutter: &mut slicecraft_domain::resin::Cutter<'_, '_>| {
                                edges.clear();
                                let active = cutter.advance(z_of(i)).to_vec();
                                cut_triangles(local, &active, z_of(i), plate, &mut edges);
                                let mut runs = LayerRuns::default();
                                raster.fill(&edges, plate.width_px, plate.height_px, &mut runs);
                                let (labels, regs) = regions(&runs.0);
                                (runs.0, labels, regs)
                            };
                        let mut below = if start > 0 {
                            let (r, l, _) = layer(start - 1, &mut cutter);
                            (r, l)
                        } else {
                            (Vec::new(), Vec::new())
                        };
                        let mut batch = Vec::new();
                        for i in start..end {
                            let (runs, labels, regs) = layer(i, &mut cutter);
                            let pairs = links(&below.0, &below.1, &runs, &labels);
                            let mut rests = vec![false; regs.len()];
                            for (r, _) in &pairs {
                                rests[*r as usize] = true;
                            }
                            let mut f = LayerFacts {
                                pixels: regs.iter().map(|r| r.pixels).collect(),
                                links: pairs,
                                starts: Vec::new(),
                            };
                            if i > 0 {
                                for (k, r) in regs.iter().enumerate() {
                                    if rests[k] {
                                        continue;
                                    }
                                    let [x, y] = to_mm(r.centre.0 + 0.5, r.centre.1 + 0.5);
                                    let long = f64::from(r.bounds[2] - r.bounds[0])
                                        .max(f64::from(r.bounds[3] - r.bounds[1]))
                                        > long_px;
                                    let pixels = if long {
                                        samples(&runs, &labels, r, k as u32, apart_px)
                                    } else {
                                        vec![r.inside]
                                    };
                                    let points: Vec<Vec3> = pixels
                                        .iter()
                                        .map(|p| {
                                            let [px, py] =
                                                to_mm(f64::from(p.0) + 0.5, f64::from(p.1) + 0.5);
                                            [px, py, z_of(i)]
                                        })
                                        .collect();
                                    f.starts.push((
                                        k as u32,
                                        Island {
                                            layer: i,
                                            z: z_of(i),
                                            x,
                                            y,
                                            inside: points[0],
                                            points,
                                            area: r.pixels as f64 * pixel_mm * pixel_mm,
                                            volume: 0.0,
                                        },
                                    ));
                                }
                            }
                            batch.push(f);
                            below = (runs, labels);
                        }
                        out.push((start, batch));
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("an island worker panicked"))
            .collect()
    });
    facts.sort_by_key(|(start, _)| *start);
    let facts: Vec<LayerFacts> = facts.into_iter().flat_map(|(_, f)| f).collect();
    // Up the layers: a region is held when it rests on a held region (the
    // first layer stands on the plate); regions that are not join the
    // structures they rest on.
    let mut offset = Vec::with_capacity(facts.len() + 1);
    offset.push(0u32);
    for f in &facts {
        offset.push(offset.last().unwrap() + f.pixels.len() as u32);
    }
    let total = *offset.last().unwrap() as usize;
    let mut held = vec![false; total];
    let mut parent: Vec<u32> = (0..total as u32).collect();
    for (i, f) in facts.iter().enumerate() {
        let here = offset[i];
        if i == 0 {
            for r in 0..f.pixels.len() {
                held[(here + r as u32) as usize] = true;
            }
            continue;
        }
        let there = offset[i - 1];
        for &(r, b) in &f.links {
            if held[(there + b) as usize] {
                held[(here + r) as usize] = true;
            }
        }
        for &(r, b) in &f.links {
            let (g, gb) = (here + r, there + b);
            if !held[g as usize] && !held[gb as usize] {
                let (x, y) = (find(&mut parent, g), find(&mut parent, gb));
                if x != y {
                    parent[x as usize] = y;
                }
            }
        }
    }
    let mut volume = vec![0u64; total];
    for (i, f) in facts.iter().enumerate() {
        for (r, px) in f.pixels.iter().enumerate() {
            let g = offset[i] + r as u32;
            if !held[g as usize] {
                let root = find(&mut parent, g);
                volume[root as usize] += px;
            }
        }
    }
    let voxel = pixel_mm * pixel_mm * layer_height;
    let mut found = Vec::new();
    for (i, f) in facts.into_iter().enumerate() {
        for (r, mut island) in f.starts {
            let root = find(&mut parent, offset[i] + r);
            island.volume = (volume[root as usize] as f64 * voxel * 1000.0).round() / 1000.0;
            island.x = (island.x * 100.0).round() / 100.0;
            island.y = (island.y * 100.0).round() / 100.0;
            island.area = (island.area * 1000.0).round() / 1000.0;
            found.push(island);
        }
    }
    found.sort_by(|a, b| a.z.total_cmp(&b.z));
    report.count = found.len();
    report.islands = found;
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_floating_box_is_one_island_and_a_standing_one_none() {
        let mut m = Mesh::cuboid([0.0; 3], [10.0, 10.0, 10.0]);
        m.append(&Mesh::cuboid([20.0, 0.0, 5.0], [24.0, 4.0, 8.0]));
        let r = islands(&m, 0.1, 0.1, 3, None);
        assert_eq!(r.count, 1, "{r:?}");
        let i = &r.islands[0];
        assert!((i.z - 5.05).abs() < 1e-9, "{i:?}");
        assert!((i.x - 22.0).abs() < 0.2 && (i.y - 2.0).abs() < 0.2, "{i:?}");
        assert!((i.area - 16.0).abs() < 1.0, "{i:?}");
        // The whole floating box hangs on it: 4 x 4 x 3 mm.
        assert!((i.volume - 48.0).abs() < 3.0, "{i:?}");
        // Longer than 1.7 mm: points spread over it.
        assert!(!i.points.is_empty());
    }

    #[test]
    fn a_hanging_cone_counts_by_what_hangs_on_its_tip() {
        // An upside-down pyramid: its tip is a pixel, the part on it is big.
        let mut m = Mesh::default();
        let v = [
            [0.0, 0.0, 2.0],
            [-10.0, -10.0, 14.0],
            [10.0, -10.0, 14.0],
            [10.0, 10.0, 14.0],
            [-10.0, 10.0, 14.0],
        ];
        m.vertices = v.iter().map(|p: &[f64; 3]| p.map(|c| c as f32)).collect();
        m.triangles = vec![
            [0, 2, 1],
            [0, 3, 2],
            [0, 4, 3],
            [0, 1, 4],
            [1, 2, 3],
            [1, 3, 4],
        ];
        let mut scene = Mesh::cuboid([30.0, 0.0, 0.0], [31.0, 1.0, 1.0]);
        scene.append(&m);
        let r = islands(&scene, 0.1, 0.1, 2, Some(0.0));
        let tip = r.islands.iter().min_by(|a, b| a.z.total_cmp(&b.z)).unwrap();
        assert!(tip.area < 0.1, "{tip:?}");
        assert!(tip.volume > 1000.0, "{tip:?}");
    }
}
