use std::path::Path;

use anyhow::Result;
use serde::Serialize;
use slicecraft_domain::printer::ResinFormat;
use slicecraft_domain::resin::{
    LayerPlan, Plate, Preview, ResinSettings, RunSink, SliceJob, SliceSummary,
};

/// Turns one layer's runs into a format's bytes. Called from many threads
/// at once, one layer each.
pub trait LayerEncoder: Sync {
    /// `draw` feeds the layer's runs to the sink it is given.
    fn encode(
        &self,
        index: u32,
        width: u32,
        height: u32,
        draw: &mut dyn FnMut(&mut dyn RunSink),
    ) -> Vec<u8>;
}

/// Writes a slice file. Layers arrive in order, already encoded.
pub trait SliceWriter {
    fn begin(&mut self, job: &SliceJob) -> Result<()>;
    fn layer(&mut self, job: &SliceJob, layer: &LayerPlan, data: &[u8]) -> Result<()>;
    /// Header values only known at the end: print time, volume.
    fn finish(&mut self, job: &SliceJob, summary: &SliceSummary) -> Result<()>;
}

/// One layer as a file stores it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct LayerRecord {
    /// Height of the layer's top, mm.
    pub z: f64,
    /// Seconds of light.
    pub exposure: f64,
    /// Bytes of encoded image.
    pub data_size: u64,
}

/// What a slice file says about itself.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SliceInfo {
    /// `goo` or `ctb`.
    pub format: ResinFormat,
    /// For example `GOO V3.0` or `CTB encrypted v5`.
    pub version: String,
    /// The printer the file is for, as the file names it.
    pub machine_name: String,
    /// LCD resolution, pixel pitch, and build height from the file.
    pub plate: Plate,
    /// The file says the LCD mirrors the image.
    pub mirrored: bool,
    /// Header settings; per-layer values may differ.
    pub settings: ResinSettings,
    /// The file's own print time estimate, s.
    pub print_seconds: f64,
    /// The file's resin volume, ml.
    pub volume_ml: f64,
    #[serde(skip)]
    pub layers: Vec<LayerRecord>,
}

/// A slice file being read. `Send`, so a pipeline's producer thread can
/// read its layers.
pub trait SliceReader: Send {
    fn info(&self) -> &SliceInfo;
    /// Layer `index` in its codec's plain form: decrypted and un-XORed,
    /// ready for [`ResinFiles::decode`] on any thread.
    fn read_layer(&mut self, index: u32) -> Result<Vec<u8>>;
    /// Decode layer `index` into `sink`, row by row.
    fn decode_layer(&mut self, index: u32, sink: &mut dyn RunSink) -> Result<()>;
    /// Large first, then small.
    fn previews(&mut self) -> Result<Vec<Preview>>;
}

/// Resin slice files: GOO and CTB.
pub trait ResinFiles: Sync {
    fn open(&self, path: &Path) -> Result<Box<dyn SliceReader>>;
    fn create(&self, path: &Path, format: ResinFormat) -> Result<Box<dyn SliceWriter>>;
    fn encoder(&self, format: ResinFormat) -> Box<dyn LayerEncoder>;
    /// Decode one layer that [`SliceReader::read_layer`] gave, into `sink`.
    fn decode(
        &self,
        format: ResinFormat,
        data: &[u8],
        width: u32,
        height: u32,
        sink: &mut dyn RunSink,
    ) -> Result<()>;
}
