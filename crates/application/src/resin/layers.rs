//! A model sliced into runs layer by layer, in parallel, for checks that
//! compare each layer with the one below it (islands, cavities).
//!
//! Layers are handed out in small batches from a counter, so slow layers do
//! not hold one thread. A worker slices the layer under its batch first, so
//! every layer is compared with the real one below.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anyhow::{anyhow, bail, Result};
use slicecraft_domain::geometry::Bounds;
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::islands::{LayerRuns, Run};
use slicecraft_domain::resin::{cut_triangles, Cutter, Plate, Rasterizer, SliceIndex};

use crate::task::Task;

/// The most pixels along a side of the frame, and the most layers. A
/// 450 mm model at 0.01 mm pixels is 45 000 pixels wide; past this a typo
/// (`pixel: 0.0005`) asks for hours of work and most of the memory.
const MAX_SIDE: f64 = 65_535.0;
const MAX_LAYERS: f64 = 200_000.0;

/// Results of a run of layers, and the first layer's number.
type Batch<T> = (u32, Vec<T>);

/// How to slice a model for a check.
#[derive(Clone, Copy)]
pub struct Sampling<'a> {
    /// Layer height, mm.
    pub layer_height: f64,
    /// Pixel size, mm.
    pub pixel_mm: f64,
    /// Where the first layer starts: the plate's height, or `None` for the
    /// model's own bottom.
    pub base: Option<f64>,
    pub threads: usize,
    pub task: &'a Task,
}

/// Where layers are cut and how pixels map back to plate millimetres: a
/// plate of square pixels over the model, centred on it, with a margin of
/// two dark pixels all round.
pub struct Frame<'m> {
    /// The model: the solid that all of these fill together.
    meshes: &'m [&'m Mesh],
    pub plate: Plate,
    /// The model's centre in X and Y, plate mm.
    centre: [f64; 2],
    /// Where the first layer starts, mm.
    pub z0: f64,
    pub layers: u32,
    pub layer_height: f64,
    pub pixel_mm: f64,
}

impl<'m> Frame<'m> {
    /// The frame of `meshes` taken together. `None` when they are empty; an
    /// error for sizes that are not above 0 or make too fine a grid.
    pub fn new(meshes: &'m [&'m Mesh], how: &Sampling<'_>) -> Result<Option<Self>> {
        let (layer_height, pixel_mm) = (how.layer_height, how.pixel_mm);
        for (what, v) in [("layer height", layer_height), ("pixel size", pixel_mm)] {
            if !v.is_finite() || v <= 0.0 {
                bail!("the {what} must be above 0 mm, not {v}");
            }
        }
        let b = meshes
            .iter()
            .fold(Bounds::EMPTY, |b, m| b.union(&m.bounds()));
        if b.is_empty() {
            return Ok(None);
        }
        let side = (b.max[0] - b.min[0]).max(b.max[1] - b.min[1]);
        if side / pixel_mm + 4.0 > MAX_SIDE {
            bail!(
                "pixels of {pixel_mm} mm are too fine for a model {side:.1} mm wide: use {:.4} mm or more",
                side / (MAX_SIDE - 4.0)
            );
        }
        let z0 = how.base.unwrap_or(b.min[2]).min(b.min[2]);
        let layers = ((b.max[2] - z0) / layer_height).ceil().max(1.0);
        if layers > MAX_LAYERS {
            bail!(
                "layers of {layer_height} mm are too thin for a model {:.1} mm tall: use {:.4} mm or more",
                b.max[2] - z0,
                (b.max[2] - z0) / MAX_LAYERS
            );
        }
        let plate = Plate {
            width_px: ((b.max[0] - b.min[0]) / pixel_mm).ceil() as u32 + 4,
            height_px: ((b.max[1] - b.min[1]) / pixel_mm).ceil() as u32 + 4,
            pixel_mm: [pixel_mm, pixel_mm],
            height_mm: f64::INFINITY,
            mirror_x: false,
            mirror_y: false,
        };
        Ok(Some(Self {
            meshes,
            plate,
            centre: [(b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0],
            z0,
            layers: layers as u32,
            layer_height,
            pixel_mm,
        }))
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
    /// `step`'s results in layer order. `what` names the work in progress
    /// reports; the scan ends with an error when `task` is stopped.
    pub fn scan<L, T>(
        &self,
        threads: usize,
        task: &Task,
        what: &str,
        make: impl Fn(Vec<Run>) -> L + Sync,
        step: impl Fn(u32, &L, &L) -> T + Sync,
    ) -> Result<Vec<T>>
    where
        T: Send,
    {
        const BATCH: u32 = 24;
        let next = AtomicU32::new(0);
        let finished = AtomicU32::new(0);
        let failed = AtomicBool::new(false);
        let indexes: Vec<SliceIndex<'_>> = self.meshes.iter().map(|m| SliceIndex::new(m)).collect();
        // The plate is centred on 0 and the model anywhere: every point
        // moves by the same number of pixels, so ends that two edges share
        // stay bit-identical.
        let shift = (
            -self.centre[0] / self.pixel_mm,
            self.centre[1] / self.pixel_mm,
        );
        let work = || -> Result<Vec<Batch<T>>> {
            let mut out = Vec::new();
            let mut raster = Rasterizer::new(1);
            let mut edges = Vec::new();
            loop {
                let start = next.fetch_add(BATCH, Ordering::Relaxed);
                if start >= self.layers || failed.load(Ordering::Relaxed) {
                    return Ok(out);
                }
                task.check()?;
                let end = (start + BATCH).min(self.layers);
                let mut cutters: Vec<Cutter<'_, '_>> =
                    indexes.iter().map(SliceIndex::cutter).collect();
                let mut layer = |i: u32| {
                    edges.clear();
                    let z = self.z_of(i);
                    for (mesh, cutter) in self.meshes.iter().zip(&mut cutters) {
                        cut_triangles(mesh, cutter.advance(z), z, &self.plate, &mut edges);
                    }
                    for e in &mut edges {
                        e.a = (e.a.0 + shift.0, e.a.1 + shift.1);
                        e.b = (e.b.0 + shift.0, e.b.1 + shift.1);
                    }
                    let mut runs = LayerRuns::default();
                    raster.fill(&edges, self.plate.width_px, self.plate.height_px, &mut runs);
                    make(runs.0)
                };
                let mut below = if start > 0 {
                    layer(start - 1)
                } else {
                    make(Vec::new())
                };
                let mut batch = Vec::with_capacity((end - start) as usize);
                for i in start..end {
                    let here = layer(i);
                    batch.push(step(i, &below, &here));
                    below = here;
                }
                out.push((start, batch));
                let done = finished.fetch_add(end - start, Ordering::Relaxed) + end - start;
                task.layers(what, done, self.layers);
            }
        };
        let made: Vec<Result<Vec<Batch<T>>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads.clamp(1, 64))
                .map(|_| {
                    scope.spawn(|| {
                        let made = work();
                        failed.fetch_or(made.is_err(), Ordering::Relaxed);
                        made
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(anyhow!("{what}: a worker crashed")))
                })
                .collect()
        });
        let mut done = Vec::new();
        for part in made {
            done.extend(part?);
        }
        done.sort_by_key(|(start, _)| *start);
        Ok(done.into_iter().flat_map(|(_, t)| t).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn how(task: &Task, layer_height: f64, pixel_mm: f64) -> Sampling<'_> {
        Sampling {
            layer_height,
            pixel_mm,
            base: None,
            threads: 3,
            task,
        }
    }

    #[test]
    fn a_grid_too_fine_for_the_model_is_refused_with_the_size_that_works() {
        let cube = Mesh::cuboid([0.0; 3], [100.0, 10.0, 10.0]);
        let meshes = [&cube];
        let frame = |lh, px| Frame::new(&meshes, &how(&Task::FREE, lh, px)).map(|f| f.is_some());
        assert!(frame(0.05, 0.05).unwrap());
        let e = frame(0.05, 0.001).unwrap_err().to_string();
        assert!(e.contains("too fine") && e.contains("0.0015"), "{e}");
        let e = frame(1e-6, 0.05).unwrap_err().to_string();
        assert!(e.contains("too thin"), "{e}");
        assert!(frame(f64::NAN, 0.05).is_err() && frame(0.05, 0.0).is_err());
        assert!(!Frame::new(&[], &how(&Task::FREE, 0.05, 0.05)).is_ok_and(|f| f.is_some()));
    }

    #[test]
    fn a_model_away_from_the_plates_centre_is_sliced_where_it_stands() {
        let cube = Mesh::cuboid([101.0, -52.0, 3.0], [103.0, -48.0, 4.0]);
        let meshes = [&cube];
        let how = how(&Task::FREE, 0.1, 0.1);
        let frame = Frame::new(&meshes, &how).unwrap().unwrap();
        let layers = frame
            .scan(2, &Task::FREE, "slicing", |runs| runs, |_, _, r| r.clone())
            .unwrap();
        assert_eq!(layers.len(), 10);
        for runs in layers {
            assert_eq!(runs.len(), 40);
            let [x, y] = frame.to_mm(f64::from(runs[0].x0), f64::from(runs[0].y));
            assert!(
                (x - 101.0).abs() < 1e-3 && (y + 48.0).abs() < 1e-3,
                "{x} {y}"
            );
        }
    }

    #[test]
    fn a_stopped_task_and_a_crashed_worker_end_the_scan_with_an_error() {
        let cube = Mesh::cuboid([0.0; 3], [2.0, 2.0, 20.0]);
        let meshes = [&cube];
        let late = Task::default().within(Duration::ZERO);
        std::thread::sleep(Duration::from_millis(2));
        let frame = Frame::new(&meshes, &how(&late, 0.1, 0.1)).unwrap().unwrap();
        let e = frame
            .scan(2, &late, "slicing", |_| (), |_, (), ()| ())
            .unwrap_err();
        assert_eq!(e.to_string(), "stopped: the time limit passed");
        let e = frame
            .scan(
                2,
                &Task::FREE,
                "slicing",
                |_| (),
                |i, (), ()| assert!(i != 30, "boom"),
            )
            .unwrap_err();
        assert_eq!(e.to_string(), "slicing: a worker crashed");
    }
}
