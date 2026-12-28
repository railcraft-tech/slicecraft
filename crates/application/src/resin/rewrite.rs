//! Rewriting a slice file: new settings, another format, or both. Layers
//! are decoded and encoded again, one at a time.

use std::path::Path;

use anyhow::{bail, Context, Result};
use slicecraft_domain::printer::ResinFormat;
use slicecraft_domain::resin::{
    plan, LayerPlan, LayerStats, PrintPlan, ResinSettings, SliceJob, SliceSummary,
};

use crate::ports::ResinFiles;
use crate::task::Task;

pub struct RewriteRequest<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    pub format: ResinFormat,
    /// Settings changes by name, applied over what the file holds.
    pub changes: &'a [(String, serde_json::Value)],
    /// Keep each layer's exposure from the file instead of recomputing it.
    pub keep_layer_exposure: bool,
    /// The target printer's tilt cycle, seconds, when it has a tilt vat.
    pub tilt_vat: Option<f64>,
    /// Worker threads.
    pub threads: usize,
}

pub fn rewrite(
    request: &RewriteRequest<'_>,
    files: &dyn ResinFiles,
    task: &Task,
) -> Result<SliceSummary> {
    if request.input == request.output {
        bail!("write to a new file; the input is read while the output is written");
    }
    let mut reader = files.open(request.input)?;
    let info = reader.info().clone();
    let mut settings: ResinSettings = info.settings.clone();
    for (key, value) in request.changes {
        settings.set(key, value).map_err(anyhow::Error::msg)?;
    }
    if request.tilt_vat.is_some() {
        settings = settings.for_tilt_vat();
    }
    settings.check().map_err(anyhow::Error::msg)?;
    let changed_height = request.changes.iter().any(|(k, _)| k == "layer_height");
    if changed_height {
        bail!("layer_height cannot change without slicing again");
    }
    let layers = info
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| LayerPlan {
            index: i as u32,
            z: l.z,
            cut_z: l.z - settings.layer_height / 2.0,
            exposure: if request.keep_layer_exposure {
                l.exposure
            } else {
                plan::exposure(&settings, i as u32)
            },
            bottom: (i as u32) < settings.bottom_layers,
        })
        .collect();
    let job = SliceJob {
        machine_name: info.machine_name.clone(),
        plate: info.plate,
        mirrored: info.mirrored,
        settings,
        plan: PrintPlan { layers },
        previews: reader.previews().context("reading previews")?,
    };
    let encoder = files.encoder(request.format);
    let mut writer = files.create(request.output, request.format)?;
    writer.begin(&job)?;
    let (w, h) = (info.plate.width_px, info.plate.height_px);
    let pixel_area = info.plate.pixel_mm[0] * info.plate.pixel_mm[1];
    let mut summary = SliceSummary {
        layers: job.plan.len() as u32,
        height_mm: job.plan.layers.last().map_or(0.0, |l| l.z),
        ..SliceSummary::default()
    };
    // The producer reads each layer's bytes in order; workers decode and
    // encode them; this thread writes them in order.
    let source = info.format;
    let layers = job.plan.layers.clone();
    super::pipeline::run(
        layers.len() as u32,
        request.threads,
        (task, "rewriting layer"),
        || (),
        |i| reader.read_layer(i),
        |(), i, raw| {
            let raw = raw.with_context(|| format!("layer {i}"))?;
            let mut failure = None;
            let mut lit = 0.0;
            let data = encoder.encode(i, w, h, &mut |sink| {
                let mut counting = Counting { sink, lit: 0.0 };
                if let Err(err) = files.decode(source, &raw, w, h, &mut counting) {
                    failure = Some(err);
                }
                lit = counting.lit;
            });
            if let Some(err) = failure {
                return Err(err.context(format!("layer {i}")));
            }
            Ok((
                data,
                LayerStats {
                    lit,
                    ..LayerStats::default()
                },
            ))
        },
        |i, data, stats| {
            let area = stats.lit * pixel_area;
            summary.volume_mm3 += area * job.settings.layer_height;
            summary.max_area_mm2 = summary.max_area_mm2.max(area);
            if stats.lit == 0.0 {
                summary.empty_layers.push(i);
            }
            writer.layer(&job, &layers[i as usize], &data)
        },
    )?;
    summary.print_seconds = job.plan.duration(&job.settings, request.tilt_vat);
    summary.finish_material(&job.settings);
    writer.finish(&job, &summary)?;
    Ok(summary)
}

struct Counting<'a> {
    sink: &'a mut dyn slicecraft_domain::resin::RunSink,
    lit: f64,
}

impl slicecraft_domain::resin::RunSink for Counting<'_> {
    fn run(&mut self, y: u32, x: u32, len: u32, value: u8) {
        self.lit += f64::from(len) * f64::from(value) / 255.0;
        self.sink.run(y, x, len, value);
    }
}
