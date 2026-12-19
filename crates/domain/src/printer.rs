//! The printers slicecraft knows, and what each one needs from a file.

use serde::Serialize;

use crate::resin::{Plate, ResinSettings};

/// A printer slicecraft knows.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Printer {
    /// Short name used on the command line, for example `saturn4-ultra-16k`.
    pub id: &'static str,
    /// Maker, for example `Elegoo`.
    pub vendor: &'static str,
    /// Model name, for example `Saturn 4 Ultra 16K`.
    pub model: &'static str,
    /// What kind of printer it is, with its machine data.
    pub kind: PrinterKind,
}

/// A resin or a filament printer, tagged by `type`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PrinterKind {
    /// A masked-SLA resin printer (`type: "resin"`).
    Resin(ResinMachine),
    /// A filament printer (`type: "fdm"`).
    Fdm(FdmMachine),
}

/// A resin file format a printer can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResinFormat {
    /// Elegoo's `.goo`.
    Goo,
    /// Chitubox `.ctb`, the encrypted container (magic 0x12FD0107) that
    /// Chitubox 1.9.6 and later write. Plain CTB is read but not written.
    Ctb,
}

impl ResinFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Goo => "goo",
            Self::Ctb => "ctb",
        }
    }

    pub fn of_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "goo" => Some(Self::Goo),
            "ctb" => Some(Self::Ctb),
            _ => None,
        }
    }
}

/// A resin printer: its LCD, the files it reads, and its default settings.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ResinMachine {
    /// The LCD: resolution, pixel pitch, build height.
    pub plate: Plate,
    /// The machine name written into files. Some firmware checks it.
    pub machine_name: &'static str,
    /// Formats the firmware reads, the preferred one first.
    pub formats: &'static [ResinFormat],
    /// The LCD shows the image mirrored left to right. Files carry this as
    /// a flag (CTB `ProjectorType`, GOO `MirrorX`); the image is stored as
    /// seen from above, not pre-mirrored.
    pub mirrored: bool,
    /// The vat tilts to peel, so the Z lift is vestigial. The firmware wants
    /// every lift and retract at 0.05 and every second stage at 0, in the
    /// header and in each layer; see [`ResinSettings::for_tilt_vat`].
    pub tilt_vat: bool,
    /// Seconds of one tilt peel cycle, for print time estimates. An
    /// estimate until measured on the printer.
    pub tilt_seconds: f64,
    /// The settings a slice starts from.
    pub defaults: ResinSettings,
}

/// A filament printer: build volume, nozzle, filament slots, and the
/// slicer presets a project starts from.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FdmMachine {
    /// Bed size X, Y and build height, millimetres.
    pub volume: [f64; 3],
    /// The default nozzle, millimetres.
    pub nozzle_diameter: f64,
    /// Every nozzle the slicer has stock presets for.
    pub nozzles: &'static [Nozzle],
    /// Filament slots of the multi-material unit; 1 without one.
    pub filament_slots: u32,
    /// `printer_model` in the slicer, which checks compatibility with it.
    pub slicer_model: &'static str,
    /// The printer preset name in ElegooSlicer / OrcaSlicer.
    pub slicer_printer: &'static str,
    /// The process preset the project starts from.
    pub slicer_process: &'static str,
    /// The filament preset each slot starts from.
    pub slicer_filament: &'static str,
    /// Thumbnails the firmware shows: PNG blocks in the G-code header.
    pub thumbnails: &'static [(u32, u32)],
}

/// A nozzle size and the slicer's stock presets for it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Nozzle {
    /// Millimetres.
    pub diameter: f64,
    /// The stock printer preset.
    pub printer_preset: &'static str,
    /// The stock process preset a project starts from.
    pub process_preset: &'static str,
}

impl FdmMachine {
    /// The nozzle of `diameter` mm, or the default one.
    pub fn nozzle(&self, diameter: Option<f64>) -> Result<&Nozzle, String> {
        let wanted = diameter.unwrap_or(self.nozzle_diameter);
        self.nozzles
            .iter()
            .find(|n| (n.diameter - wanted).abs() < 1e-6)
            .ok_or_else(|| {
                format!(
                    "no {wanted} mm nozzle: use {}",
                    self.nozzles
                        .iter()
                        .map(|n| n.diameter.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
    }
}

/// Every printer, the default of each kind first.
pub fn catalog() -> Vec<Printer> {
    vec![saturn4_ultra_16k(), centauri_carbon_2()]
}

pub fn find(id: &str) -> Result<Printer, String> {
    let wanted = id.to_ascii_lowercase();
    catalog()
        .into_iter()
        .find(|p| p.id == wanted)
        .ok_or_else(|| {
            format!(
                "unknown printer '{id}'. Known: {}",
                catalog()
                    .iter()
                    .map(|p| p.id)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

/// Estimated tilt peel cycle of Elegoo's tilt-vat printers, seconds.
pub const TILT_CYCLE_SECONDS: f64 = 3.0;

pub const DEFAULT_RESIN: &str = "saturn4-ultra-16k";
pub const DEFAULT_FDM: &str = "centauri-carbon-2";

/// Elegoo Saturn 4 Ultra 16K: 10.1" mono LCD, 15120 x 6230 pixels of
/// 14 x 19 µm, 211.68 x 118.37 x 220 mm.
pub fn saturn4_ultra_16k() -> Printer {
    Printer {
        id: "saturn4-ultra-16k",
        vendor: "Elegoo",
        model: "Saturn 4 Ultra 16K",
        kind: PrinterKind::Resin(ResinMachine {
            plate: Plate {
                width_px: 15120,
                height_px: 6230,
                pixel_mm: [0.014, 0.019],
                height_mm: 220.0,
                mirror_x: false,
                mirror_y: false,
            },
            machine_name: "Elegoo Saturn 4 Ultra 16K",
            formats: &[ResinFormat::Goo, ResinFormat::Ctb],
            mirrored: true,
            tilt_vat: true,
            tilt_seconds: TILT_CYCLE_SECONDS,
            defaults: ResinSettings::default().for_tilt_vat(),
        }),
    }
}

/// Elegoo Centauri Carbon 2: CoreXY, 256 mm cube, 350 °C hardened nozzle,
/// with the four-slot CANVAS unit. The G-code uses `T0..T3`; which tray
/// each tool takes is sent with the print start (`slot_map`), not stored in
/// the file.
pub fn centauri_carbon_2() -> Printer {
    Printer {
        id: "centauri-carbon-2",
        vendor: "Elegoo",
        model: "Centauri Carbon 2",
        kind: PrinterKind::Fdm(FdmMachine {
            volume: [256.0, 256.0, 256.0],
            nozzle_diameter: 0.4,
            nozzles: &[
                Nozzle {
                    diameter: 0.2,
                    printer_preset: "Elegoo Centauri Carbon 2 0.2 nozzle",
                    process_preset: "0.10mm Standard @Elegoo CC2 0.2 nozzle",
                },
                Nozzle {
                    diameter: 0.4,
                    printer_preset: "Elegoo Centauri Carbon 2 0.4 nozzle",
                    process_preset: "0.20mm Standard @Elegoo CC2 0.4 nozzle",
                },
                Nozzle {
                    diameter: 0.6,
                    printer_preset: "Elegoo Centauri Carbon 2 0.6 nozzle",
                    process_preset: "0.30mm Standard @Elegoo CC2 0.6 nozzle",
                },
                Nozzle {
                    diameter: 0.8,
                    printer_preset: "Elegoo Centauri Carbon 2 0.8 nozzle",
                    process_preset: "0.40mm Standard @Elegoo CC2 0.8 nozzle",
                },
            ],
            filament_slots: 4,
            slicer_model: "Elegoo Centauri Carbon 2",
            slicer_printer: "Elegoo Centauri Carbon 2 0.4 nozzle",
            slicer_process: "0.20mm Standard @Elegoo CC2 0.4 nozzle",
            slicer_filament: "Elegoo PLA @ECC2",
            thumbnails: &[(144, 144)],
        }),
    }
}

impl Printer {
    pub fn resin(&self) -> Option<&ResinMachine> {
        match &self.kind {
            PrinterKind::Resin(m) => Some(m),
            PrinterKind::Fdm(_) => None,
        }
    }

    pub fn fdm(&self) -> Option<&FdmMachine> {
        match &self.kind {
            PrinterKind::Fdm(m) => Some(m),
            PrinterKind::Resin(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_16k_plate_is_its_published_size() {
        let p = find("saturn4-ultra-16k").unwrap();
        let [w, d] = p.resin().unwrap().plate.size_mm();
        assert!((w - 211.68).abs() < 1e-9 && (d - 118.37).abs() < 1e-9);
        assert!(find("nope").is_err());
    }
}
