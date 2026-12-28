//! The printers slicecraft knows, and what each one needs from a file.
//! The printers themselves are defined in `catalog.rs`.

mod catalog;

use serde::{Deserialize, Serialize};

use crate::resin::{Plate, ResinSettings};

pub use catalog::{DEFAULT_FDM, DEFAULT_RESIN};

/// A printer slicecraft knows.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Printer {
    /// Short name used on the command line, for example `saturn4-ultra-16k`.
    pub id: String,
    /// Maker, for example `Elegoo`.
    pub vendor: String,
    /// Model name, for example `Saturn 4 Ultra 16K`.
    pub model: String,
    /// Where the printer is defined: built into slicecraft, or under
    /// `printers` in the project's `slicecraft.yaml`.
    #[serde(default, skip_deserializing)]
    pub source: Source,
    /// What kind of printer it is, with its machine data.
    pub kind: PrinterKind,
}

/// Where a printer is defined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Built into slicecraft (`printer/catalog.rs`).
    #[default]
    BuiltIn,
    /// Under `printers` in the project's `slicecraft.yaml`.
    Project,
}

/// A resin or a filament printer, tagged by `type`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PrinterKind {
    /// A masked-SLA resin printer (`type: "resin"`).
    Resin(ResinMachine),
    /// A filament printer (`type: "fdm"`).
    Fdm(FdmMachine),
}

/// A resin file format a printer can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResinFormat {
    /// Elegoo's `.goo`. CHITUBOX's `.ctb` is not supported: its newer
    /// files are encrypted with CHITUBOX's key, which slicecraft does not
    /// carry; `resin_project` writes a project CHITUBOX slices instead.
    Goo,
}

impl ResinFormat {
    /// Longest machine name the format stores, in bytes.
    pub fn max_machine_name(self) -> usize {
        match self {
            Self::Goo => 31,
        }
    }

    /// Most pixels along a side the format stores.
    pub fn max_pixels(self) -> u32 {
        match self {
            Self::Goo => u32::from(u16::MAX),
        }
    }

    /// Whether a file of this format can hold `plate` and `machine_name`.
    pub fn holds(self, plate: &Plate, machine_name: &str) -> Result<(), String> {
        let ext = self.extension();
        if plate.width_px > self.max_pixels() || plate.height_px > self.max_pixels() {
            return Err(format!(
                ".{ext} holds at most {} pixels a side, not {} x {}",
                self.max_pixels(),
                plate.width_px,
                plate.height_px
            ));
        }
        if machine_name.len() > self.max_machine_name() {
            return Err(format!(
                ".{ext} holds a machine name of at most {} bytes; '{machine_name}' has {}",
                self.max_machine_name(),
                machine_name.len()
            ));
        }
        Ok(())
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Goo => "goo",
        }
    }

    pub fn of_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "goo" => Some(Self::Goo),
            _ => None,
        }
    }
}

/// A resin printer: its LCD, the files it reads, and its default settings.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResinMachine {
    /// The LCD: resolution, pixel pitch, build height.
    pub plate: Plate,
    /// The machine name written into files. Some firmware checks it.
    pub machine_name: String,
    /// Formats the firmware reads, the preferred one first.
    pub formats: Vec<ResinFormat>,
    /// The LCD shows the image mirrored left to right. Files carry this as
    /// a flag (GOO `MirrorX`); the image is stored as
    /// seen from above, not pre-mirrored.
    pub mirrored: bool,
    /// The vat tilts to peel, so the Z lift is vestigial. The firmware wants
    /// every lift and retract at 0.05 and every second stage at 0, in the
    /// header and in each layer; see [`ResinSettings::for_tilt_vat`].
    pub tilt_vat: bool,
    /// Seconds of one tilt peel cycle, for print time estimates. An
    /// estimate until measured on the printer.
    pub tilt_seconds: f64,
    /// The settings a slice starts from. A project printer gives them as
    /// `settings` in `slicecraft.yaml`, so they are not read with the rest.
    #[serde(default, skip_deserializing)]
    pub defaults: ResinSettings,
}

/// A filament printer: build volume, nozzle, filament slots, and the
/// slicer presets a project starts from.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FdmMachine {
    /// Bed size X, Y and build height, millimetres.
    pub volume: [f64; 3],
    /// The default nozzle, millimetres.
    pub nozzle_diameter: f64,
    /// Every nozzle the slicer has stock presets for.
    pub nozzles: Vec<Nozzle>,
    /// Filament slots of the multi-material unit; 1 without one.
    pub filament_slots: u32,
    /// `printer_model` in the slicer, which checks compatibility with it.
    pub slicer_model: String,
    /// The printer preset name in ElegooSlicer / OrcaSlicer: the default
    /// nozzle's `printer_preset`. Not read from `slicecraft.yaml`, which
    /// gives the nozzles.
    #[serde(default, skip_deserializing)]
    pub slicer_printer: String,
    /// The process preset the project starts from: the default nozzle's
    /// `process_preset`. Not read from `slicecraft.yaml`.
    #[serde(default, skip_deserializing)]
    pub slicer_process: String,
    /// The filament preset each slot starts from.
    pub slicer_filament: String,
    /// Thumbnails the firmware shows: PNG blocks in the G-code header.
    /// Square, 16 to 512 px; the first one is drawn.
    pub thumbnails: Vec<(u32, u32)>,
    /// Bed areas nothing may cover, such as a purge and wiper area.
    #[serde(default)]
    pub keepouts: Vec<BedArea>,
}

/// A named rectangle on an FDM bed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BedArea {
    /// What it is, for messages: `the purge and wiper area`.
    pub name: String,
    /// `[x0, y0, x1, y1]` on the bed, millimetres.
    pub area: [f64; 4],
}

/// A nozzle size and the slicer's stock presets for it.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Nozzle {
    /// Millimetres.
    pub diameter: f64,
    /// The stock printer preset.
    pub printer_preset: String,
    /// The stock process preset a project starts from.
    pub process_preset: String,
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

/// The printers a command can use: the built-in ones, then the project's.
#[derive(Debug, Clone)]
pub struct Catalog {
    printers: Vec<Printer>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self::built_in()
    }
}

impl Catalog {
    /// The printers built into slicecraft, from [`catalog::printers`].
    pub fn built_in() -> Self {
        Self {
            printers: catalog::printers(),
        }
    }

    /// Add a project printer after checking it. Its id must be new.
    pub fn add(&mut self, mut printer: Printer) -> Result<(), String> {
        printer.check()?;
        if let Some(known) = self.printers.iter().find(|p| p.id == printer.id) {
            return Err(match known.source {
                Source::BuiltIn => format!(
                    "'{}' is a built-in printer: give yours another id and `base: {}`",
                    printer.id, printer.id
                ),
                Source::Project => format!("printer '{}' is defined twice", printer.id),
            });
        }
        printer.source = Source::Project;
        self.printers.push(printer);
        Ok(())
    }

    /// Every printer: the built-in ones first.
    pub fn all(&self) -> &[Printer] {
        &self.printers
    }

    /// The printer with `id`, ignoring case.
    pub fn find(&self, id: &str) -> Result<&Printer, String> {
        let wanted = id.to_ascii_lowercase();
        self.printers
            .iter()
            .find(|p| p.id == wanted)
            .ok_or_else(|| {
                format!(
                    "unknown printer '{id}'. Known: {}",
                    self.printers
                        .iter()
                        .map(|p| p.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
    }

    /// The first printer `matches` takes, in this order: `preferred` (the
    /// project's chosen printer), then project printers as the file lists
    /// them, then built-in ones.
    fn first_match(
        &self,
        preferred: Option<&str>,
        matches: impl Fn(&Printer) -> bool,
    ) -> Option<&Printer> {
        let preferred = preferred.and_then(|id| self.find(id).ok());
        let project = self.printers.iter().filter(|p| p.source == Source::Project);
        let built_in = self.printers.iter().filter(|p| p.source == Source::BuiltIn);
        preferred
            .into_iter()
            .chain(project)
            .chain(built_in)
            .find(|p| matches(p))
    }

    /// The resin printer whose files carry `machine_name`: `preferred`
    /// when it matches, else the first project printer, else a built-in one.
    pub fn by_machine_name(
        &self,
        machine_name: &str,
        preferred: Option<&str>,
    ) -> Option<&ResinMachine> {
        self.first_match(preferred, |p| {
            p.resin()
                .is_some_and(|m| m.machine_name.eq_ignore_ascii_case(machine_name))
        })
        .and_then(Printer::resin)
    }

    /// Seconds a printer whose files carry `machine_name` tilts its vat per
    /// layer, `None` when it has a plain one. A Saturn 4 Ultra under a name
    /// no printer here has still tilts (the rule UVtools uses too).
    pub fn tilt_seconds(&self, machine_name: &str, preferred: Option<&str>) -> Option<f64> {
        match self.by_machine_name(machine_name, preferred) {
            Some(m) => m.tilt_vat.then_some(m.tilt_seconds),
            None => machine_name
                .to_ascii_lowercase()
                .contains("saturn 4 ultra")
                .then_some(TILT_CYCLE_SECONDS),
        }
    }

    /// The FDM printer a slicer project was made for, by its `printer_model`
    /// or its printer preset: `preferred` when it matches, else the first
    /// project printer, else a built-in one.
    pub fn by_slicer(
        &self,
        printer_model: Option<&str>,
        printer_preset: Option<&str>,
        preferred: Option<&str>,
    ) -> Option<&Printer> {
        self.first_match(preferred, |p| {
            p.fdm().is_some_and(|m| {
                printer_model == Some(m.slicer_model.as_str())
                    || m.nozzles
                        .iter()
                        .any(|n| printer_preset == Some(n.printer_preset.as_str()))
            })
        })
    }
}

/// Estimated tilt peel cycle of Elegoo's tilt-vat printers, seconds.
pub const TILT_CYCLE_SECONDS: f64 = 3.0;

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

    /// What the printer builds: X, Y, Z in millimetres.
    pub fn volume(&self) -> [f64; 3] {
        match &self.kind {
            PrinterKind::Resin(m) => {
                let [w, d] = m.plate.size_mm();
                [w, d, m.plate.height_mm]
            }
            PrinterKind::Fdm(m) => m.volume,
        }
    }

    /// Maker and model: `Elegoo Saturn 4 Ultra 16K`.
    pub fn title(&self) -> String {
        format!("{} {}", self.vendor, self.model)
    }

    /// Whether the printer's data can be used: an id of lowercase letters,
    /// digits, and `-`, and machine data a slice or a project can use.
    pub fn check(&self) -> Result<(), String> {
        let id_ok = self
            .id
            .starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            return Err(format!(
                "id '{}': use lowercase letters, digits, and '-'",
                self.id
            ));
        }
        if self.vendor.trim().is_empty() || self.model.trim().is_empty() {
            return Err("vendor and model must not be empty".into());
        }
        match &self.kind {
            PrinterKind::Resin(m) => m.check(),
            PrinterKind::Fdm(m) => m.check(),
        }
    }
}

/// `value` within `min..=max`: sizes no printer has are typing mistakes.
fn within(name: &str, value: f64, min: f64, max: f64) -> Result<(), String> {
    if value.is_finite() && (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(format!("{name} must be {min} to {max}, not {value}"))
    }
}

/// Largest build size slicecraft takes along any axis, millimetres.
const MAX_BUILD_MM: f64 = 2000.0;

impl ResinMachine {
    fn check(&self) -> Result<(), String> {
        let p = &self.plate;
        if p.width_px == 0 || p.height_px == 0 {
            return Err("plate width_px and height_px must be above 0".into());
        }
        within("plate pixel_mm[0]", p.pixel_mm[0], 0.001, 1.0)?;
        within("plate pixel_mm[1]", p.pixel_mm[1], 0.001, 1.0)?;
        within("plate height_mm", p.height_mm, 1.0, MAX_BUILD_MM)?;
        let [w, d] = p.size_mm();
        within("plate width (width_px x pixel_mm[0])", w, 1.0, MAX_BUILD_MM)?;
        within(
            "plate depth (height_px x pixel_mm[1])",
            d,
            1.0,
            MAX_BUILD_MM,
        )?;
        if self.machine_name.trim().is_empty() {
            return Err("machine_name must not be empty".into());
        }
        if self.formats.is_empty() {
            return Err("formats must name goo".into());
        }
        for (i, f) in self.formats.iter().enumerate() {
            if self.formats[..i].contains(f) {
                return Err(format!("formats lists {} twice", f.extension()));
            }
            f.holds(p, &self.machine_name)?;
        }
        within("tilt_seconds", self.tilt_seconds, 0.0, 600.0)?;
        self.defaults.check().map_err(|e| format!("settings: {e}"))
    }
}

impl FdmMachine {
    fn check(&self) -> Result<(), String> {
        for (axis, v) in ["x", "y", "z"].iter().zip(self.volume) {
            within(&format!("volume {axis}"), v, 1.0, MAX_BUILD_MM)?;
        }
        if self.nozzles.is_empty() {
            return Err("nozzles must list at least one nozzle".into());
        }
        for (i, n) in self.nozzles.iter().enumerate() {
            within("nozzle diameter", n.diameter, 0.05, 5.0)?;
            if self.nozzles[..i]
                .iter()
                .any(|o| (o.diameter - n.diameter).abs() < 1e-6)
            {
                return Err(format!("nozzles lists {} mm twice", n.diameter));
            }
            if n.printer_preset.trim().is_empty() || n.process_preset.trim().is_empty() {
                return Err(format!(
                    "the {} mm nozzle needs printer_preset and process_preset",
                    n.diameter
                ));
            }
        }
        let default = self
            .nozzle(None)
            .map_err(|e| format!("nozzle_diameter {}: {e}", self.nozzle_diameter))?;
        if self.slicer_printer != default.printer_preset
            || self.slicer_process != default.process_preset
        {
            return Err(format!(
                "slicer_printer and slicer_process must be the {} mm nozzle's presets",
                self.nozzle_diameter
            ));
        }
        if !(1..=crate::fdm::paint::MAX_STATE).contains(&self.filament_slots) {
            return Err(format!(
                "filament_slots must be 1 to {}, not {}",
                crate::fdm::paint::MAX_STATE,
                self.filament_slots
            ));
        }
        for (name, value) in [
            ("slicer_model", &self.slicer_model),
            ("slicer_filament", &self.slicer_filament),
        ] {
            if value.trim().is_empty() {
                return Err(format!("{name} must not be empty"));
            }
        }
        if self.thumbnails.is_empty() {
            return Err("thumbnails must list at least one size, such as [144, 144]".into());
        }
        if let Some((w, h)) = self
            .thumbnails
            .iter()
            .find(|(w, h)| w != h || !(16..=512).contains(w))
        {
            return Err(format!(
                "thumbnail {w} x {h}: thumbnails are square, 16 to 512 px"
            ));
        }
        for k in &self.keepouts {
            let [x0, y0, x1, y1] = k.area;
            if !(k.area.iter().all(|v| v.is_finite()) && x0 < x1 && y0 < y1) {
                return Err(format!(
                    "keepout '{}': area is [x0, y0, x1, y1] with x0 < x1 and y0 < y1",
                    k.name
                ));
            }
            if x1 <= 0.0 || y1 <= 0.0 || x0 >= self.volume[0] || y0 >= self.volume[1] {
                return Err(format!(
                    "keepout '{}' is off the {} x {} mm bed",
                    k.name, self.volume[0], self.volume[1]
                ));
            }
        }
        Ok(())
    }

    /// The thumbnail the printer's screen shows: the first one listed.
    pub fn thumbnail(&self) -> (u32, u32) {
        self.thumbnails.first().copied().unwrap_or((144, 144))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_16k_plate_is_its_published_size() {
        let c = Catalog::built_in();
        let p = c.find("saturn4-ultra-16k").unwrap();
        let [w, d] = p.resin().unwrap().plate.size_mm();
        assert!((w - 211.68).abs() < 1e-9 && (d - 118.37).abs() < 1e-9);
        assert!(c.find("nope").is_err());
    }

    #[test]
    fn built_in_printers_pass_their_own_checks_and_the_defaults_exist() {
        let c = Catalog::built_in();
        let mut ids: Vec<_> = c.all().iter().map(|p| p.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), c.all().len(), "two printers share an id");
        for p in c.all() {
            p.check().unwrap_or_else(|e| panic!("{}: {e}", p.id));
            assert_eq!(p.source, Source::BuiltIn);
        }
        assert!(c.find(DEFAULT_RESIN).unwrap().resin().is_some());
        assert!(c.find(DEFAULT_FDM).unwrap().fdm().is_some());
    }

    #[test]
    fn a_project_printer_is_added_once_and_found_first_by_machine_name() {
        let mut c = Catalog::built_in();
        let mut mine = c.find("saturn4-ultra-16k").unwrap().clone();
        assert!(c
            .add(mine.clone())
            .unwrap_err()
            .contains("base: saturn4-ultra-16k"));
        mine.id = "my-saturn".into();
        if let PrinterKind::Resin(m) = &mut mine.kind {
            m.tilt_seconds = 4.5;
        }
        c.add(mine.clone()).unwrap();
        assert!(c.add(mine.clone()).unwrap_err().contains("twice"));
        assert_eq!(c.find("MY-SATURN").unwrap().source, Source::Project);
        let name = "elegoo saturn 4 ultra 16k";
        assert_eq!(c.by_machine_name(name, None).unwrap().tilt_seconds, 4.5);
        // A second copy: the first one listed wins, unless one is chosen.
        mine.id = "other-saturn".into();
        if let PrinterKind::Resin(m) = &mut mine.kind {
            m.tilt_seconds = 9.0;
        }
        c.add(mine).unwrap();
        assert_eq!(c.by_machine_name(name, None).unwrap().tilt_seconds, 4.5);
        let chosen = c.by_machine_name(name, Some("other-saturn")).unwrap();
        assert_eq!(chosen.tilt_seconds, 9.0);
        // A chosen printer that does not match is passed over.
        let built = c.by_machine_name(name, Some("centauri-carbon-2")).unwrap();
        assert_eq!(built.tilt_seconds, 4.5);
    }

    #[test]
    fn a_slicer_project_finds_its_printer_by_model_or_preset() {
        let mut c = Catalog::built_in();
        let mut one = c.find("centauri-carbon-2").unwrap().clone();
        one.id = "cc2-one".into();
        if let PrinterKind::Fdm(m) = &mut one.kind {
            m.filament_slots = 1;
        }
        c.add(one).unwrap();
        let slots = |model, preset, preferred| {
            c.by_slicer(model, preset, preferred)
                .and_then(Printer::fdm)
                .map(|m| m.filament_slots)
        };
        let model = Some("Elegoo Centauri Carbon 2");
        assert_eq!(slots(model, None, None), Some(1));
        assert_eq!(slots(model, None, Some("centauri-carbon-2")), Some(4));
        let preset = Some("Elegoo Centauri Carbon 2 0.6 nozzle");
        assert_eq!(slots(None, preset, Some("centauri-carbon-2")), Some(4));
        assert_eq!(slots(Some("Other"), Some("Other 0.4"), None), None);
    }

    #[test]
    fn goo_limits_are_checked() {
        let c = Catalog::built_in();
        let mut p = c.find("saturn4-ultra-16k").unwrap().clone();
        if let PrinterKind::Resin(m) = &mut p.kind {
            m.machine_name = "A machine name far longer than thirty-one bytes".into();
        }
        assert!(p.check().unwrap_err().contains("at most 31 bytes"));
        if let PrinterKind::Resin(m) = &mut p.kind {
            m.machine_name = "Short".into();
            m.plate.width_px = 70_000;
            m.plate.pixel_mm[0] = 0.002;
        }
        assert!(p.check().unwrap_err().contains("65535"));
    }

    #[test]
    fn checks_refuse_unusable_machine_data() {
        let c = Catalog::built_in();
        let mut p = c.find("centauri-carbon-2").unwrap().clone();
        p.id = "Bad Id".into();
        assert!(p.check().unwrap_err().contains("lowercase"));
        p.id = "cc2-x".into();
        if let PrinterKind::Fdm(m) = &mut p.kind {
            m.nozzle_diameter = 0.5;
        }
        assert!(p.check().unwrap_err().contains("nozzle_diameter"));
        let mut r = c.find("saturn4-ultra-16k").unwrap().clone();
        if let PrinterKind::Resin(m) = &mut r.kind {
            m.plate.pixel_mm[1] = 0.0;
        }
        assert!(r.check().unwrap_err().contains("pixel_mm[1]"));
    }
}
