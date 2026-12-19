//! Slicing a model into a resin file.

use std::path::Path;

use anyhow::{bail, Result};
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::printer::{ResinFormat, ResinMachine};
use slicecraft_domain::resin::{
    cut_triangles, PrintPlan, Rasterizer, ResinSettings, SliceIndex, SliceJob, SliceSummary,
};

use super::pipeline::{self, Progress};
use crate::ports::{PreviewRenderer, ResinFiles};

pub struct SliceRequest<'a> {
    /// Plate coordinates: XY centred on the LCD, bottom at Z = 0.
    pub mesh: &'a Mesh,
    pub machine: &'a ResinMachine,
    pub settings: ResinSettings,
    pub format: ResinFormat,
    pub output: &'a Path,
    pub threads: usize,
}

/// Slice `request.mesh` into `request.output`.
pub fn slice(
    request: &SliceRequest<'_>,
    files: &dyn ResinFiles,
    renderer: &dyn PreviewRenderer,
    progress: Progress<'_>,
) -> Result<SliceSummary> {
    let machine = request.machine;
    let mut settings = request.settings.clone();
    if machine.tilt_vat {
        settings = settings.for_tilt_vat();
    }
    settings.check().map_err(anyhow::Error::msg)?;
    if !machine.formats.contains(&request.format) {
        bail!(
            "{} does not read .{} files",
            machine.machine_name,
            request.format.extension()
        );
    }
    let mesh = request.mesh;
    let bounds = mesh.bounds();
    machine.plate.fits(&bounds).map_err(anyhow::Error::msg)?;
    if bounds.min[2] < -1e-6 {
        bail!(
            "the model goes {:.3} mm below the plate; drop it to Z = 0 first",
            -bounds.min[2]
        );
    }
    let plan = PrintPlan::new(&settings, bounds.max[2]);
    if plan.is_empty() {
        bail!("the model has no height");
    }
    let previews = vec![
        renderer.render(mesh, 400, 400),
        renderer.render(mesh, 200, 200),
    ];
    let job = SliceJob {
        machine_name: machine.machine_name.to_string(),
        plate: machine.plate,
        mirrored: machine.mirrored,
        settings,
        plan,
        previews,
    };
    let mut writer = files.create(request.output, request.format)?;
    writer.begin(&job)?;
    let encoder = files.encoder(request.format);
    let index = SliceIndex::new(mesh);
    let mut cutter = index.cutter();
    let plate = job.plate;
    let layers = job.plan.layers.clone();
    let pixel_area = plate.pixel_mm[0] * plate.pixel_mm[1];
    let mut summary = SliceSummary {
        layers: layers.len() as u32,
        height_mm: layers.last().map_or(0.0, |l| l.z),
        ..SliceSummary::default()
    };
    let aa = job.settings.anti_aliasing;
    pipeline::run(
        layers.len() as u32,
        request.threads,
        |i| cutter.advance(layers[i as usize].cut_z).to_vec(),
        |i, active| {
            let layer = &layers[i as usize];
            let mut edges = Vec::with_capacity(active.len());
            cut_triangles(mesh, &active, layer.cut_z, &plate, &mut edges);
            drop(active);
            let mut stats = Default::default();
            let mut raster = Rasterizer::new(aa);
            let data = encoder.encode(i, plate.width_px, plate.height_px, &mut |sink| {
                stats = raster.fill(&edges, plate.width_px, plate.height_px, sink);
            });
            Ok((data, stats))
        },
        |i, data, stats| {
            let layer = &job.plan.layers[i as usize];
            let area = stats.lit * pixel_area;
            summary.volume_mm3 += area * job.settings.layer_height;
            summary.max_area_mm2 = summary.max_area_mm2.max(area);
            if stats.is_empty() {
                summary.empty_layers.push(i);
            }
            writer.layer(&job, layer, &data)
        },
        progress,
    )?;
    summary.print_seconds = job.plan.duration(
        &job.settings,
        machine.tilt_vat.then_some(machine.tilt_seconds),
    );
    summary.finish_material(&job.settings);
    writer.finish(&job, &summary)?;
    Ok(summary)
}
