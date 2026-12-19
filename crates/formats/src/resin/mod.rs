//! Resin slice files: Elegoo GOO v3 and Chitubox CTB.

mod ctb;
mod ctb_rle;
mod goo;
mod goo_rle;
mod preview;

use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{bail, Context, Result};
use slicecraft_application::ports::{LayerEncoder, ResinFiles, SliceReader, SliceWriter};
use slicecraft_domain::printer::ResinFormat;
use slicecraft_domain::resin::{ResinSettings, RunSink};

pub use ctb::LAYER_XOR_KEY;

/// GOO and CTB files on disk.
pub struct ResinFileStore;

impl ResinFiles for ResinFileStore {
    fn open(&self, path: &Path) -> Result<Box<dyn SliceReader>> {
        let mut head = [0u8; 12];
        File::open(path)
            .with_context(|| format!("cannot open {}", path.display()))?
            .read_exact(&mut head)
            .with_context(|| format!("{} is too short for a slice file", path.display()))?;
        if head[4..12] == goo::MAGIC {
            return Ok(Box::new(goo::open(path)?));
        }
        let magic = u32::from_le_bytes(head[..4].try_into().unwrap());
        if ctb::is_ctb(magic) {
            return Ok(Box::new(ctb::open(path)?));
        }
        bail!("{} is neither a GOO nor a CTB file", path.display())
    }

    fn create(&self, path: &Path, format: ResinFormat) -> Result<Box<dyn SliceWriter>> {
        Ok(match format {
            ResinFormat::Goo => Box::new(goo::GooWriter::create(path)?),
            ResinFormat::Ctb => Box::new(ctb::CtbWriter::create(path)?),
        })
    }

    fn decode(
        &self,
        format: ResinFormat,
        data: &[u8],
        width: u32,
        height: u32,
        sink: &mut dyn RunSink,
    ) -> Result<()> {
        match format {
            ResinFormat::Goo => goo_rle::decode(data, width, height, sink),
            ResinFormat::Ctb => ctb_rle::decode(data, width, height, sink),
        }
    }

    fn encoder(&self, format: ResinFormat) -> Box<dyn LayerEncoder> {
        match format {
            ResinFormat::Goo => Box::new(GooLayers),
            ResinFormat::Ctb => Box::new(CtbLayers),
        }
    }
}

struct GooLayers;

impl LayerEncoder for GooLayers {
    fn encode(
        &self,
        _index: u32,
        width: u32,
        height: u32,
        draw: &mut dyn FnMut(&mut dyn RunSink),
    ) -> Vec<u8> {
        let mut enc = goo_rle::GooEncoder::new(width);
        draw(&mut enc);
        enc.finish(u64::from(width) * u64::from(height))
    }
}

struct CtbLayers;

impl LayerEncoder for CtbLayers {
    fn encode(
        &self,
        index: u32,
        width: u32,
        height: u32,
        draw: &mut dyn FnMut(&mut dyn RunSink),
    ) -> Vec<u8> {
        let mut enc = ctb_rle::CtbEncoder::new(width);
        draw(&mut enc);
        let mut data = enc.finish(u64::from(width) * u64::from(height));
        ctb_rle::xor(&mut data, LAYER_XOR_KEY, index);
        data
    }
}

/// One stage set of a layer's motion, as the files store it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Motion {
    pub lift1: f64,
    pub lift1_speed: f64,
    pub lift2: f64,
    pub lift2_speed: f64,
    /// The first, fast part of the way back: total minus `retract2`.
    pub retract1: f64,
    pub retract1_speed: f64,
    pub retract2: f64,
    pub retract2_speed: f64,
}

impl Motion {
    pub fn normal(s: &ResinSettings) -> Self {
        motion(s, false)
    }

    pub fn bottom(s: &ResinSettings) -> Self {
        motion(s, true)
    }

    pub fn total_lift(&self) -> f64 {
        self.lift1 + self.lift2
    }
}

pub(crate) fn motion(s: &ResinSettings, bottom: bool) -> Motion {
    let pick = |b: f64, n: f64| if bottom { b } else { n };
    let lift1 = pick(s.bottom_lift_height, s.lift_height);
    let lift2 = pick(s.bottom_lift_height2, s.lift_height2);
    let retract2 = pick(s.bottom_retract_height2, s.retract_height2).min(lift1 + lift2);
    Motion {
        lift1,
        lift1_speed: pick(s.bottom_lift_speed, s.lift_speed),
        lift2,
        lift2_speed: pick(s.bottom_lift_speed2, s.lift_speed2),
        retract1: lift1 + lift2 - retract2,
        retract1_speed: pick(s.bottom_retract_speed, s.retract_speed),
        retract2,
        retract2_speed: pick(s.bottom_retract_speed2, s.retract_speed2),
    }
}

#[cfg(test)]
mod tests;
