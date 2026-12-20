//! Elegoo GOO v3: big-endian header with raw previews, then each layer's
//! definition and image, back to back.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use slicecraft_application::ports::{LayerRecord, SliceInfo, SliceReader, SliceWriter};
use slicecraft_domain::printer::ResinFormat;
use slicecraft_domain::resin::{
    LayerPlan, Plate, Preview, ResinSettings, RunSink, SliceJob, SliceSummary,
};

use super::{goo_rle, preview, Motion};
use crate::bytes::{timestamp, In, Order, Out};

pub const VERSION: &str = "V3.0";
pub const MAGIC: [u8; 8] = [0x07, 0, 0, 0, b'D', b'L', b'P', 0];
pub const HEADER_SIZE: usize = 195_477;
const LAYER_DEF_SIZE: usize = 70;
const SMALL: (u32, u32) = (116, 116);
const LARGE: (u32, u32) = (290, 290);
const DELIMITER: [u8; 2] = [0x0D, 0x0A];

/// Whether timing comes from wait times (GOO `DelayMode` 1) rather than a
/// light-off delay: any wait, bottom or normal, set.
fn uses_waits(s: &ResinSettings) -> bool {
    [
        s.wait_before_cure,
        s.wait_after_cure,
        s.wait_after_lift,
        s.bottom_wait_before_cure,
        s.bottom_wait_after_cure,
        s.bottom_wait_after_lift,
    ]
    .iter()
    .any(|w| *w > 0.0)
}

pub struct GooWriter {
    out: BufWriter<File>,
}

impl GooWriter {
    pub fn create(path: &Path) -> Result<Self> {
        crate::mesh_file::create_parent(path)?;
        let file =
            File::create(path).with_context(|| format!("cannot write {}", path.display()))?;
        Ok(Self {
            out: BufWriter::with_capacity(1 << 20, file),
        })
    }
}

fn header(job: &SliceJob, summary: &SliceSummary) -> Vec<u8> {
    let s = &job.settings;
    let p = &job.plate;
    let [w, d] = p.size_mm();
    let n = Motion::normal(s);
    let b = Motion::bottom(s);
    let waits = uses_waits(s);
    let mut o = Out::with_capacity(Order::Big, HEADER_SIZE);
    o.bytes(VERSION.as_bytes())
        .bytes(&MAGIC)
        .fixed("slicecraft", 32)
        .fixed(env!("CARGO_PKG_VERSION"), 24)
        .fixed(&timestamp(), 24)
        .fixed(&job.machine_name, 32)
        .fixed("DLP", 32)
        .fixed("slicecraft", 32)
        .u16(s.anti_aliasing as u16)
        .u16(1)
        .u16(0);
    let previews = previews_for(job);
    o.bytes(&preview::rgb565_be(&previews[1]))
        .bytes(&DELIMITER)
        .bytes(&preview::rgb565_be(&previews[0]))
        .bytes(&DELIMITER)
        .u32(job.plan.len() as u32)
        .u16(p.width_px as u16)
        .u16(p.height_px as u16)
        .u8(u8::from(job.mirrored))
        .u8(0)
        .f32(w)
        .f32(d)
        .f32(p.height_mm)
        .f32(s.layer_height)
        .f32(s.exposure)
        .u8(u8::from(waits))
        .f32(if waits { 0.0 } else { s.light_off_delay })
        .f32(s.bottom_wait_after_cure)
        .f32(s.bottom_wait_after_lift)
        .f32(s.bottom_wait_before_cure)
        .f32(s.wait_after_cure)
        .f32(s.wait_after_lift)
        .f32(s.wait_before_cure)
        .f32(s.bottom_exposure)
        .u32(s.bottom_layers)
        .f32(b.lift1)
        .f32(b.lift1_speed)
        .f32(n.lift1)
        .f32(n.lift1_speed)
        .f32(b.retract1)
        .f32(b.retract1_speed)
        .f32(n.retract1)
        .f32(n.retract1_speed)
        .f32(b.lift2)
        .f32(b.lift2_speed)
        .f32(n.lift2)
        .f32(n.lift2_speed)
        .f32(b.retract2)
        .f32(b.retract2_speed)
        .f32(n.retract2)
        .f32(n.retract2_speed)
        .u16(u16::from(s.bottom_light_pwm))
        .u16(u16::from(s.light_pwm))
        .u8(1)
        .u32(summary.print_seconds.round() as u32)
        .f32(summary.volume_mm3)
        .f32(summary.grams)
        .f32(summary.cost)
        .fixed("$", 8)
        .u32(HEADER_SIZE as u32)
        .u8(1)
        .u16(s.transition_layers as u16);
    debug_assert_eq!(o.len(), HEADER_SIZE);
    o.data
}

/// Small and large previews at GOO's sizes: index 0 large, 1 small.
fn previews_for(job: &SliceJob) -> [Preview; 2] {
    let pick = |i: usize| job.previews.get(i).or(job.previews.first());
    let fit = |p: Option<&Preview>, (w, h): (u32, u32)| {
        p.map_or_else(|| Preview::blank(w, h), |p| p.fit(w, h))
    };
    [fit(pick(0), LARGE), fit(pick(1), SMALL)]
}

impl SliceWriter for GooWriter {
    fn begin(&mut self, job: &SliceJob) -> Result<()> {
        ResinFormat::Goo
            .holds(&job.plate, &job.machine_name)
            .map_err(anyhow::Error::msg)?;
        // The header is written again at the end with the totals.
        self.out.write_all(&header(job, &SliceSummary::default()))?;
        Ok(())
    }

    fn layer(&mut self, job: &SliceJob, layer: &LayerPlan, data: &[u8]) -> Result<()> {
        let s = &job.settings;
        let m = if layer.bottom {
            Motion::bottom(s)
        } else {
            Motion::normal(s)
        };
        let pick = |bottom: f64, normal: f64| if layer.bottom { bottom } else { normal };
        let waits = uses_waits(s);
        let mut o = Out::with_capacity(Order::Big, LAYER_DEF_SIZE);
        o.u16(0)
            .f32(job.plate.height_mm)
            .f32(layer.z)
            .f32(layer.exposure)
            .f32(if waits {
                0.0
            } else {
                pick(s.bottom_light_off_delay, s.light_off_delay)
            })
            .f32(pick(s.bottom_wait_after_cure, s.wait_after_cure))
            .f32(pick(s.bottom_wait_after_lift, s.wait_after_lift))
            .f32(pick(s.bottom_wait_before_cure, s.wait_before_cure))
            .f32(m.lift1)
            .f32(m.lift1_speed)
            .f32(m.lift2)
            .f32(m.lift2_speed)
            .f32(m.retract1)
            .f32(m.retract1_speed)
            .f32(m.retract2)
            .f32(m.retract2_speed)
            .u16(u16::from(if layer.bottom {
                s.bottom_light_pwm
            } else {
                s.light_pwm
            }))
            .bytes(&DELIMITER)
            .u32(data.len() as u32);
        debug_assert_eq!(o.len(), LAYER_DEF_SIZE);
        self.out.write_all(&o.data)?;
        self.out.write_all(data)?;
        self.out.write_all(&DELIMITER)?;
        Ok(())
    }

    fn finish(&mut self, job: &SliceJob, summary: &SliceSummary) -> Result<()> {
        self.out.write_all(&[0, 0, 0])?;
        self.out.write_all(&MAGIC)?;
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&header(job, summary))?;
        self.out.flush()?;
        Ok(())
    }
}

pub struct GooReader {
    file: BufReader<File>,
    info: SliceInfo,
    /// Offset and size of each layer's image.
    offsets: Vec<(u64, u32)>,
    previews: [Preview; 2],
}

pub fn open(path: &Path) -> Result<GooReader> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut file = BufReader::with_capacity(1 << 16, file);
    let mut head = vec![0u8; HEADER_SIZE];
    file.read_exact(&mut head)
        .context("the file is shorter than a GOO header")?;
    let mut h = In::new(&head, Order::Big);
    let version = String::from_utf8_lossy(h.take(4)?).into_owned();
    if h.take(8)? != MAGIC {
        bail!("not a GOO file: the magic does not match");
    }
    if !version.starts_with("V3") {
        bail!("GOO {version} is not supported; only V3.x is");
    }
    h.skip(32 + 24 + 24)?;
    let machine_name = h.fixed(32)?;
    h.skip(32 + 32)?;
    let anti_aliasing = u32::from(h.u16()?);
    h.skip(4)?;
    let small = preview::from_rgb565_be(h.take(116 * 116 * 2)?, 116, 116);
    h.skip(2)?;
    let large = preview::from_rgb565_be(h.take(290 * 290 * 2)?, 290, 290);
    h.skip(2)?;
    let count = h.u32()?;
    let width = u32::from(h.u16()?);
    let height = u32::from(h.u16()?);
    let mirror_x = h.u8()? != 0;
    let _mirror_y = h.u8()?;
    let display_w = h.f32()?;
    let display_h = h.f32()?;
    let machine_z = h.f32()?;
    let mut s = ResinSettings {
        anti_aliasing: anti_aliasing.clamp(1, 16).next_power_of_two().min(16),
        ..ResinSettings::default()
    };
    s.layer_height = h.f32()?;
    s.exposure = h.f32()?;
    let _delay_mode = h.u8()?;
    s.light_off_delay = h.f32()?;
    s.bottom_light_off_delay = s.light_off_delay;
    s.bottom_wait_after_cure = h.f32()?;
    s.bottom_wait_after_lift = h.f32()?;
    s.bottom_wait_before_cure = h.f32()?;
    s.wait_after_cure = h.f32()?;
    s.wait_after_lift = h.f32()?;
    s.wait_before_cure = h.f32()?;
    s.bottom_exposure = h.f32()?;
    s.bottom_layers = h.u32()?;
    let b_lift1 = h.f32()?;
    s.bottom_lift_speed = h.f32()?;
    let n_lift1 = h.f32()?;
    s.lift_speed = h.f32()?;
    let _b_retract1 = h.f32()?;
    s.bottom_retract_speed = h.f32()?;
    let _n_retract1 = h.f32()?;
    s.retract_speed = h.f32()?;
    s.bottom_lift_height2 = h.f32()?;
    s.bottom_lift_speed2 = h.f32()?;
    s.lift_height2 = h.f32()?;
    s.lift_speed2 = h.f32()?;
    s.bottom_retract_height2 = h.f32()?;
    s.bottom_retract_speed2 = h.f32()?;
    s.retract_height2 = h.f32()?;
    s.retract_speed2 = h.f32()?;
    s.bottom_lift_height = b_lift1;
    s.lift_height = n_lift1;
    s.bottom_light_pwm = h.u16()?.min(255) as u8;
    s.light_pwm = h.u16()?.min(255) as u8;
    let _per_layer = h.u8()?;
    let print_seconds = f64::from(h.u32()?);
    let volume = h.f32()?;
    let _grams = h.f32()?;
    let _cost = h.f32()?;
    h.skip(8)?;
    let first_layer = u64::from(h.u32()?);
    let _grey = h.u8()?;
    s.transition_layers = u32::from(h.u16()?);

    // Every layer takes at least its 70-byte definition: a count the file
    // cannot hold is damage, not a reason to allocate.
    let len = file.get_ref().metadata()?.len();
    if u64::from(count) * LAYER_DEF_SIZE as u64 > len {
        bail!("the header says {count} layers; a {len}-byte file cannot hold them");
    }
    let mut layers = Vec::with_capacity(count as usize);
    let mut offsets = Vec::with_capacity(count as usize);
    file.seek(SeekFrom::Start(first_layer))?;
    let mut at = first_layer;
    let mut def = [0u8; LAYER_DEF_SIZE];
    for i in 0..count {
        file.read_exact(&mut def)
            .with_context(|| format!("layer {i} of {count}: the file ends"))?;
        let mut l = In::new(&def, Order::Big);
        l.skip(2 + 4)?;
        let z = l.f32()?;
        let exposure = l.f32()?;
        l.at = 0x42;
        let size = l.u32()?;
        offsets.push((at + LAYER_DEF_SIZE as u64, size));
        layers.push(LayerRecord {
            z,
            exposure,
            data_size: u64::from(size),
        });
        at += LAYER_DEF_SIZE as u64 + u64::from(size) + 2;
        file.seek(SeekFrom::Start(at))?;
    }
    let pixel = [
        display_w / f64::from(width.max(1)),
        display_h / f64::from(height.max(1)),
    ];
    let info = SliceInfo {
        format: ResinFormat::Goo,
        version: format!("GOO {version}"),
        machine_name,
        plate: Plate {
            width_px: width,
            height_px: height,
            pixel_mm: pixel,
            height_mm: machine_z,
            mirror_x: false,
            mirror_y: false,
        },
        mirrored: mirror_x,
        settings: s,
        print_seconds,
        volume_ml: volume / 1000.0,
        layers,
    };
    Ok(GooReader {
        file,
        info,
        offsets,
        previews: [large, small],
    })
}

impl SliceReader for GooReader {
    fn info(&self) -> &SliceInfo {
        &self.info
    }

    fn decode_layer(&mut self, index: u32, sink: &mut dyn RunSink) -> Result<()> {
        let data = self.read_layer(index)?;
        goo_rle::decode(
            &data,
            self.info.plate.width_px,
            self.info.plate.height_px,
            sink,
        )
        .with_context(|| format!("layer {index}"))
    }

    fn read_layer(&mut self, index: u32) -> Result<Vec<u8>> {
        let &(at, size) = self
            .offsets
            .get(index as usize)
            .with_context(|| format!("there is no layer {index}"))?;
        self.file.seek(SeekFrom::Start(at))?;
        let len = self.file.get_ref().metadata()?.len();
        if at + u64::from(size) > len {
            bail!("layer {index} runs past the end of the file: it is damaged");
        }
        let mut data = vec![0u8; size as usize];
        self.file.read_exact(&mut data)?;
        Ok(data)
    }

    fn previews(&mut self) -> Result<Vec<Preview>> {
        Ok(self.previews.to_vec())
    }
}
