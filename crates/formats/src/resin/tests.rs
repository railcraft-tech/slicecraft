//! Whole-file round trips through the ports, as the slicer uses them.

use std::path::PathBuf;

use slicecraft_application::ports::ResinFiles;
use slicecraft_domain::printer::{self, ResinFormat};
use slicecraft_domain::resin::{
    Plate, Preview, PrintPlan, ResinSettings, Runs, SliceJob, SliceSummary,
};

use super::ResinFileStore;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("slicecraft-formats-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn job(plate: Plate, settings: ResinSettings) -> SliceJob {
    let mut preview = Preview::blank(64, 64);
    preview
        .rgb
        .iter_mut()
        .enumerate()
        .for_each(|(i, v)| *v = (i % 251) as u8);
    SliceJob {
        machine_name: "Elegoo Saturn 4 Ultra 16K".into(),
        plate,
        mirrored: true,
        plan: PrintPlan::new(&settings, 0.25),
        settings,
        previews: vec![preview.clone(), preview],
    }
}

#[test]
fn goo_writes_what_it_reads() {
    let machine = printer::Catalog::built_in()
        .find("saturn4-ultra-16k")
        .unwrap()
        .clone();
    let plate = machine.resin().unwrap().plate;
    let mut settings = machine.resin().unwrap().defaults.clone();
    // Bottom waits differ from the normal ones and must survive.
    settings.bottom_wait_before_cure = 8.0;
    settings.bottom_wait_after_cure = 3.0;
    for format in [ResinFormat::Goo] {
        let path = temp(&format!("round.{}", format.extension()));
        let job = job(plate, settings.clone());
        let store = ResinFileStore;
        let encoder = store.encoder(format);
        let mut writer = store.create(&path, format).unwrap();
        writer.begin(&job).unwrap();
        for layer in &job.plan.layers {
            let i = layer.index;
            let data = encoder.encode(i, plate.width_px, plate.height_px, &mut |sink| {
                sink.run(100 + i, 200, 300, 255);
                sink.run(100 + i, 600, 1, 128);
                sink.run(6229, 15000, 120, 255);
            });
            writer.layer(&job, layer, &data).unwrap();
        }
        let summary = SliceSummary {
            layers: 5,
            height_mm: 0.25,
            print_seconds: 123.0,
            volume_ml: 1.5,
            volume_mm3: 1500.0,
            ..SliceSummary::default()
        };
        writer.finish(&job, &summary).unwrap();

        let mut reader = store.open(&path).unwrap();
        let info = reader.info().clone();
        assert_eq!(info.format, format);
        assert_eq!(info.machine_name, "Elegoo Saturn 4 Ultra 16K", "{format:?}");
        assert_eq!(info.plate.width_px, 15120);
        assert_eq!(info.plate.height_px, 6230);
        assert!((info.plate.pixel_mm[0] - 0.014).abs() < 1e-6);
        assert!(info.mirrored);
        assert_eq!(info.layers.len(), 5);
        assert_eq!(info.layers[4].z, 0.25);
        assert_eq!(info.layers[0].exposure, settings.bottom_exposure);
        assert_eq!(info.print_seconds, 123.0);
        assert!(
            (info.volume_ml - 1.5).abs() < 1e-6,
            "{format:?} {}",
            info.volume_ml
        );
        let s = &info.settings;
        assert_eq!(s.exposure, settings.exposure, "{format:?}");
        assert_eq!(s.lift_height, 0.05, "{format:?}");
        assert_eq!(s.lift_height2, 0.0);
        assert_eq!(s.wait_before_cure, settings.wait_before_cure, "{format:?}");
        assert_eq!(s.bottom_layers, settings.bottom_layers);
        assert_eq!(s.bottom_wait_before_cure, 8.0, "{format:?}");
        assert_eq!(s.bottom_wait_after_cure, 3.0, "{format:?}");
        for i in [0u32, 4] {
            let mut runs = Runs::default();
            reader.decode_layer(i, &mut runs).unwrap();
            assert_eq!(runs.at(200, 100 + i), 255, "{format:?}");
            assert_eq!(runs.at(499, 100 + i), 255);
            assert_eq!(runs.at(500, 100 + i), 0);
            assert!(runs.at(600, 100 + i) >= 128, "{format:?}");
            assert_eq!(runs.at(15119, 6229), 255);
        }
        let previews = reader.previews().unwrap();
        assert_eq!(previews.len(), 2);
        assert!(previews[0].rgb.iter().any(|&v| v > 0));
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn a_damaged_header_is_an_error_not_a_crash() {
    let path = temp("damaged.goo");
    let machine = printer::Catalog::built_in()
        .find("saturn4-ultra-16k")
        .unwrap()
        .clone();
    let plate = machine.resin().unwrap().plate;
    let job = job(plate, machine.resin().unwrap().defaults.clone());
    let store = ResinFileStore;
    let mut writer = store.create(&path, ResinFormat::Goo).unwrap();
    writer.begin(&job).unwrap();
    writer.finish(&job, &SliceSummary::default()).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    // The layer count, big-endian at 195310.
    bytes[195_310..195_314].copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(&path, &bytes).unwrap();
    let err = store.open(&path).err().expect("refused");
    assert!(err.to_string().contains("cannot hold"), "{err}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_ctb_is_refused_with_a_way_forward() {
    let path = temp("old.ctb");
    std::fs::write(&path, [7u8; 64]).unwrap();
    let err = ResinFileStore.open(&path).err().expect("refused");
    assert!(err.to_string().contains(".goo only"), "{err}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_slice_that_fails_leaves_the_file_that_was_there() {
    let machine = printer::Catalog::built_in()
        .find("saturn4-ultra-16k")
        .unwrap()
        .clone();
    let resin = machine.resin().unwrap();
    let path = temp("kept/earlier.goo");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"the earlier slice").unwrap();
    let mut writer = ResinFileStore.create(&path, ResinFormat::Goo).unwrap();
    writer
        .begin(&job(resin.plate, resin.defaults.clone()))
        .unwrap();
    // The slicing stops here: no layers, no end.
    drop(writer);
    assert_eq!(std::fs::read(&path).unwrap(), b"the earlier slice");
    let left = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
    assert_eq!(left, 1, "the unfinished file is gone");
}
