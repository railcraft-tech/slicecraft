//! A model sliced into runs layer by layer, in parallel, for checks that
//! compare each layer with the one below it (islands, cavities).
//!
//! Layers are handed out in small batches from a counter, so slow layers do
//! not hold one thread. A worker slices the layer under its batch first, so
//! every layer is compared with the real one below.

use std::sync::atomic::{AtomicU32, Ordering};

use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::islands::{LayerRuns, Run};
use slicecraft_domain::resin::{cut_triangles, Cutter, Plate, Rasterizer, SliceIndex};

/// Where layers are cut and how pixels map back to plate millimetres: a
/// plate of square pixels over the model, centred on it, with a margin of
/// two dark pixels all round.
pub struct Frame {
    /// The model moved so its box is centred on the plate's.
    local: Mesh,
    pub plate: Plate,
    /// The model's centre in X and Y, plate mm.
    centre: [f64; 2],
    /// Where the first layer starts, mm.
    pub z0: f64,
    pub layers: u32,
    pub layer_height: f64,
    pub pixel_mm: f64,
}

impl Frame {
    /// Layers of `layer_height` from `base` (the plate; `None` is the
    /// mesh's own bottom), pixels of `pixel_mm`. `None` for an empty mesh
    /// or sizes that are not above 0.
    pub fn new(mesh: &Mesh, layer_height: f64, pixel_mm: f64, base: Option<f64>) -> Option<Self> {
        let b = mesh.bounds();
        if b.is_empty()
            || layer_height.is_nan()
            || layer_height <= 0.0
            || pixel_mm.is_nan()
            || pixel_mm <= 0.0
        {
            return None;
        }
        let centre = [(b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0];
        let mut local = mesh.clone();
        for v in &mut local.vertices {
            v[0] = (f64::from(v[0]) - centre[0]) as f32;
            v[1] = (f64::from(v[1]) - centre[1]) as f32;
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
        Some(Self {
            local,
            plate,
            centre,
            z0,
            layers,
            layer_height,
            pixel_mm,
        })
    }

    /// Height of layer `i`'s cut, its middle, mm.
    pub fn z_of(&self, i: u32) -> f64 {
        self.z0 + (f64::from(i) + 0.5) * self.layer_height
    }

    /// Plate millimetres of a point in pixels (column, row).
    pub fn to_mm(&self, px: f64, py: f64) -> [f64; 2] {
        [
            (px - f64::from(self.plate.width_px) / 2.0) * self.pixel_mm + self.centre[0],
            (f64::from(self.plate.height_px) / 2.0 - py) * self.pixel_mm + self.centre[1],
        ]
    }

    /// Slice every layer on `threads` threads. `make` turns a layer's lit
    /// runs into what is kept of it (it also gets the empty layer under
    /// the first); `step` gets layer `i` and the one below it. Returns
    /// `step`'s results in layer order.
    pub fn scan<L, T>(
        &self,
        threads: usize,
        make: impl Fn(Vec<Run>) -> L + Sync,
        step: impl Fn(u32, &L, &L) -> T + Sync,
    ) -> Vec<T>
    where
        T: Send,
    {
        const BATCH: u32 = 24;
        let next = AtomicU32::new(0);
        let index = SliceIndex::new(&self.local);
        let mut done: Vec<(u32, Vec<T>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads.clamp(1, 64))
                .map(|_| {
                    let (index, next, make, step) = (&index, &next, &make, &step);
                    scope.spawn(move || {
                        let mut out = Vec::new();
                        let mut raster = Rasterizer::new(1);
                        let mut edges = Vec::new();
                        loop {
                            let start = next.fetch_add(BATCH, Ordering::Relaxed);
                            if start >= self.layers {
                                break;
                            }
                            let end = (start + BATCH).min(self.layers);
                            let mut cutter = index.cutter();
                            let mut layer = |i: u32, cutter: &mut Cutter<'_, '_>| {
                                edges.clear();
                                let z = self.z_of(i);
                                let active = cutter.advance(z).to_vec();
                                cut_triangles(&self.local, &active, z, &self.plate, &mut edges);
                                let mut runs = LayerRuns::default();
                                raster.fill(
                                    &edges,
                                    self.plate.width_px,
                                    self.plate.height_px,
                                    &mut runs,
                                );
                                make(runs.0)
                            };
                            let mut below = if start > 0 {
                                layer(start - 1, &mut cutter)
                            } else {
                                make(Vec::new())
                            };
                            let mut batch = Vec::with_capacity((end - start) as usize);
                            for i in start..end {
                                let here = layer(i, &mut cutter);
                                batch.push(step(i, &below, &here));
                                below = here;
                            }
                            out.push((start, batch));
                        }
                        out
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().expect("a layer worker panicked"))
                .collect()
        });
        done.sort_by_key(|(start, _)| *start);
        done.into_iter().flat_map(|(_, t)| t).collect()
    }
}
