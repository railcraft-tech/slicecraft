//! Every printer slicecraft knows. Add a printer by adding an entry to
//! `printers`; nothing else needs to change.

use super::{
    BedArea, FdmMachine, Nozzle, Printer, PrinterKind, ResinFormat, ResinMachine, Source,
    TILT_CYCLE_SECONDS,
};
use crate::resin::{Plate, ResinSettings};

/// The resin printer used when none is named.
pub const DEFAULT_RESIN: &str = "saturn4-ultra-16k";
/// The FDM printer used when none is named.
pub const DEFAULT_FDM: &str = "centauri-carbon-2";

pub(super) fn printers() -> Vec<Printer> {
    vec![
        // Elegoo Saturn 4 Ultra 16K: 10.1" mono LCD, 15120 x 6230 pixels of
        // 14 x 19 µm, 211.68 x 118.37 x 220 mm.
        Printer {
            id: "saturn4-ultra-16k".into(),
            vendor: "Elegoo".into(),
            model: "Saturn 4 Ultra 16K".into(),
            source: Source::BuiltIn,
            kind: PrinterKind::Resin(ResinMachine {
                plate: Plate {
                    width_px: 15120,
                    height_px: 6230,
                    pixel_mm: [0.014, 0.019],
                    height_mm: 220.0,
                    mirror_x: false,
                    mirror_y: false,
                },
                machine_name: "Elegoo Saturn 4 Ultra 16K".into(),
                formats: vec![ResinFormat::Goo, ResinFormat::Ctb],
                mirrored: true,
                tilt_vat: true,
                tilt_seconds: TILT_CYCLE_SECONDS,
                defaults: ResinSettings::default().for_tilt_vat(),
            }),
        },
        // Elegoo Centauri Carbon 2: CoreXY, 256 mm cube, 350 °C hardened
        // nozzle, with the four-slot CANVAS unit. The G-code uses `T0..T3`;
        // which tray each tool takes is sent with the print start
        // (`slot_map`), not stored in the file.
        Printer {
            id: "centauri-carbon-2".into(),
            vendor: "Elegoo".into(),
            model: "Centauri Carbon 2".into(),
            source: Source::BuiltIn,
            kind: PrinterKind::Fdm(FdmMachine {
                volume: [256.0, 256.0, 256.0],
                nozzle_diameter: 0.4,
                nozzles: vec![
                    Nozzle {
                        diameter: 0.2,
                        printer_preset: "Elegoo Centauri Carbon 2 0.2 nozzle".into(),
                        process_preset: "0.10mm Standard @Elegoo CC2 0.2 nozzle".into(),
                    },
                    Nozzle {
                        diameter: 0.4,
                        printer_preset: "Elegoo Centauri Carbon 2 0.4 nozzle".into(),
                        process_preset: "0.20mm Standard @Elegoo CC2 0.4 nozzle".into(),
                    },
                    Nozzle {
                        diameter: 0.6,
                        printer_preset: "Elegoo Centauri Carbon 2 0.6 nozzle".into(),
                        process_preset: "0.30mm Standard @Elegoo CC2 0.6 nozzle".into(),
                    },
                    Nozzle {
                        diameter: 0.8,
                        printer_preset: "Elegoo Centauri Carbon 2 0.8 nozzle".into(),
                        process_preset: "0.40mm Standard @Elegoo CC2 0.8 nozzle".into(),
                    },
                ],
                filament_slots: 4,
                slicer_model: "Elegoo Centauri Carbon 2".into(),
                slicer_printer: "Elegoo Centauri Carbon 2 0.4 nozzle".into(),
                slicer_process: "0.20mm Standard @Elegoo CC2 0.4 nozzle".into(),
                slicer_filament: "Elegoo PLA @ECC2".into(),
                thumbnails: vec![(144, 144)],
                keepouts: vec![BedArea {
                    name: "the purge and wiper area".into(),
                    area: [246.0, 0.0, 256.0, 20.0],
                }],
            }),
        },
    ]
}
