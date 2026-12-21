//! Masked-SLA (resin) printing: the plate, print settings, and the slicer.
//!
//! Slicing never builds a layer bitmap. [`slice::Cutter`] cuts the mesh at a
//! layer's height into oriented edges, and [`raster::Rasterizer`] fills them
//! with the non-zero rule, one row at a time, handing each lit run to a
//! [`RunSink`]. A 16K layer is 94 megapixels; its runs are a few kilobytes.

pub mod islands;
pub mod job;
pub mod plan;
pub mod plate;
pub mod project;
pub mod raster;
pub mod settings;
pub mod slice;
pub mod supports;

pub use job::{Preview, SliceJob, SliceSummary};
pub use plan::{LayerPlan, PrintPlan};
pub use plate::Plate;
pub use raster::{LayerStats, Rasterizer};
pub use settings::ResinSettings;
pub use slice::{cut_triangles, Cutter, Edge, SliceIndex};

/// Receives one layer as runs of equal pixels, in row-major order.
///
/// Runs never overlap and come with increasing `(y, x)`. Pixels between runs
/// are 0 (dark). `value` is 1..=255; 255 is fully lit.
pub trait RunSink {
    fn run(&mut self, y: u32, x: u32, len: u32, value: u8);
}

impl<T: RunSink + ?Sized> RunSink for &mut T {
    fn run(&mut self, y: u32, x: u32, len: u32, value: u8) {
        (**self).run(y, x, len, value);
    }
}

/// Splits runs that cross row ends, for decoders whose runs flow from one
/// row into the next.
pub struct RowSplitter<S: RunSink> {
    pub sink: S,
    pub width: u32,
}

impl<S: RunSink> RowSplitter<S> {
    /// A run from linear pixel `start`, `len` long.
    pub fn linear(&mut self, start: u64, len: u64, value: u8) {
        if value == 0 || len == 0 {
            return;
        }
        let w = u64::from(self.width);
        let (mut at, end) = (start, start + len);
        while at < end {
            let (y, x) = (at / w, at % w);
            let n = (w - x).min(end - at);
            self.sink.run(y as u32, x as u32, n as u32, value);
            at += n;
        }
    }
}

/// A sink that keeps the runs, for tests and small previews.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Runs(pub Vec<(u32, u32, u32, u8)>);

impl RunSink for Runs {
    fn run(&mut self, y: u32, x: u32, len: u32, value: u8) {
        self.0.push((y, x, len, value));
    }
}

impl Runs {
    /// The value of one pixel.
    pub fn at(&self, x: u32, y: u32) -> u8 {
        self.0
            .iter()
            .find(|(ry, rx, len, _)| *ry == y && x >= *rx && x < rx + len)
            .map_or(0, |r| r.3)
    }

    /// Sum of values / 255: how many fully lit pixels the layer is worth.
    pub fn lit(&self) -> f64 {
        self.0
            .iter()
            .map(|(_, _, len, v)| f64::from(*len) * f64::from(*v) / 255.0)
            .sum()
    }
}

/// Feeds the same runs to two sinks, for example an encoder and a preview.
pub struct Tee<'a, A: RunSink, B: RunSink>(pub &'a mut A, pub &'a mut B);

impl<A: RunSink, B: RunSink> RunSink for Tee<'_, A, B> {
    fn run(&mut self, y: u32, x: u32, len: u32, value: u8) {
        self.0.run(y, x, len, value);
        self.1.run(y, x, len, value);
    }
}
