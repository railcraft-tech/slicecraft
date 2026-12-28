//! A project's settings from the installed slicer's stock presets: which
//! presets a printer, a nozzle, and a list of filaments stand for.

use anyhow::{bail, Context, Result};
use slicecraft_domain::fdm::{Color, Filament};
use slicecraft_domain::printer::{self, FdmMachine};

use super::edit::KeyScope;
use super::settings::{self, Config};
use super::{closest, SLOT_PALETTE};
use crate::ports::{FdmSlicer, PresetKind};
use crate::task::Task;

/// Which stock settings to make.
pub struct StockChoice<'a> {
    /// Nozzle diameter, mm; `None` is the printer's usual one.
    pub nozzle: Option<f64>,
    /// A process preset; `None` is the stock one for the nozzle.
    pub process: Option<&'a str>,
    /// The build plate; `None` is the one the printer comes with.
    pub bed_type: Option<&'a str>,
    /// One per slot, from slot 1.
    pub filaments: Vec<Filament>,
    /// The caller named the filaments, so a preset one names must exist.
    pub filaments_given: bool,
}

/// Settings made from presets.
#[derive(Debug)]
pub struct Stock {
    pub config: Config,
    /// The printer and process presets used.
    pub printer: String,
    pub process: String,
    pub warnings: Vec<String>,
}

/// The project config the slicer makes from its presets for `machine`.
pub fn stock_config(
    slicer: &dyn FdmSlicer,
    machine: &FdmMachine,
    choice: &StockChoice<'_>,
    task: &Task,
) -> Result<Stock> {
    let mut warnings = Vec::new();
    let nozzle = machine.nozzle(choice.nozzle).map_err(anyhow::Error::msg)?;
    let printer = nozzle.printer_preset.clone();
    let machine_preset = slicer
        .preset(PresetKind::Machine, &printer)?
        .with_context(|| format!("the slicer has no printer preset '{printer}'"))?;
    let process = choice.process.unwrap_or(&nozzle.process_preset).to_string();
    let process_preset = slicer
        .preset(PresetKind::Process, &process)?
        .with_context(|| {
            // Only this printer's presets for this nozzle, closest first.
            let suffix = suffix(&nozzle.process_preset);
            let near = closest(&process, &slicer.presets(PresetKind::Process, &suffix), 10);
            match near.first() {
                Some(best) => format!(
                    "the slicer has no process preset '{process}'. Did you mean '{best}'? For {printer}: {}",
                    near.join("; ")
                ),
                None => format!("the slicer has no process preset '{process}', and none for {printer}"),
            }
        })?;
    if !lists_printer(&process_preset, &printer) {
        warnings.push(format!(
            "the process '{process}' does not list '{printer}' as compatible; the slicer may switch it"
        ));
    }
    let mut filaments = Vec::with_capacity(choice.filaments.len());
    let mut presets = Vec::with_capacity(choice.filaments.len());
    for f in &choice.filaments {
        let (name, preset) =
            filament_preset(slicer, machine, f, choice.filaments_given, &mut warnings)?;
        presets.push(preset);
        filaments.push(Filament {
            preset: Some(name),
            ..f.clone()
        });
    }
    let mut config = slicer.project_settings(&machine_preset, &process_preset, &presets, task)?;
    let (lookup, known) = filament_lookup(slicer, machine);
    warnings.extend(settings::set_filaments(
        &mut config,
        &filaments,
        &lookup,
        &known,
    ));
    // The slicer's command line always says Cool Plate; its window opens a
    // new project on the plate the printer comes with.
    if let Some(bed) = choice
        .bed_type
        .or_else(|| settings::default_bed_type(&machine_preset))
    {
        config.insert("curr_bed_type".into(), bed.into());
    }
    Ok(Stock {
        config,
        printer,
        process,
        warnings,
    })
}

/// Whether a process preset names `printer` as compatible, or names none.
fn lists_printer(process: &Config, printer: &str) -> bool {
    process
        .get("compatible_printers")
        .and_then(|v| v.as_array())
        .is_none_or(|a| a.is_empty() || a.iter().any(|p| p.as_str() == Some(printer)))
}

/// The preset for one slot, by name: the one it names, else the stock one
/// for its material.
fn filament_preset(
    slicer: &dyn FdmSlicer,
    machine: &FdmMachine,
    f: &Filament,
    given: bool,
    warnings: &mut Vec<String>,
) -> Result<(String, Config)> {
    if let Some(name) = &f.preset {
        if let Some(preset) = slicer.preset(PresetKind::Filament, name)? {
            return Ok((name.clone(), preset));
        }
        if given {
            let near = closest(
                name,
                &slicer.presets(PresetKind::Filament, &suffix(&machine.slicer_filament)),
                5,
            );
            bail!(
                "slot {}: the slicer has no filament preset '{name}'{}",
                f.slot,
                near.first().map_or(String::new(), |b| format!(
                    ". Did you mean '{b}'? Close: {}",
                    near.join("; ")
                ))
            );
        }
    }
    let stock = stock_filament(slicer, machine, &f.material).unwrap_or_else(|| {
        warnings.push(format!(
            "slot {}: no stock {} preset for this printer; using {}",
            f.slot, f.material, machine.slicer_filament
        ));
        machine.slicer_filament.clone()
    });
    if let Some(name) = &f.preset {
        // A user preset that came inside the project, not installed here.
        warnings.push(format!(
            "slot {}: '{name}' came with the project but is not installed in the slicer; using the stock {stock}. Name another as MATERIAL:COLOR:PRESET in filament",
            f.slot
        ));
    }
    let preset = slicer
        .preset(PresetKind::Filament, &stock)?
        .with_context(|| {
            format!(
                "slot {}: the slicer has no filament preset '{stock}'",
                f.slot
            )
        })?;
    Ok((stock, preset))
}

/// What [`settings::set_filaments`] asks the slicer: filament presets by
/// name, and the keys a filament preset has.
pub fn filament_lookup<'a>(
    slicer: &'a dyn FdmSlicer,
    machine: &FdmMachine,
) -> (impl Fn(&str) -> Option<Config> + 'a, Vec<String>) {
    let lookup = |name: &str| slicer.preset(PresetKind::Filament, name).ok().flatten();
    let known = lookup(&machine.slicer_filament)
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default();
    (lookup, known)
}

/// The part of a preset name from its `@` on, such as `@ECC2`, which a
/// printer's presets share; empty when there is none.
fn suffix(preset: &str) -> String {
    preset
        .rsplit_once('@')
        .map_or(String::new(), |(_, s)| format!("@{s}"))
}

/// The filament preset for a slot with no preset named: the stock one for
/// its material on this printer.
fn stock_filament(slicer: &dyn FdmSlicer, machine: &FdmMachine, material: &str) -> Option<String> {
    let wanted = stock_filament_name(machine, material);
    if slicer
        .preset(PresetKind::Filament, &wanted)
        .ok()
        .flatten()
        .is_some()
    {
        return Some(wanted);
    }
    slicer
        .presets(PresetKind::Filament, &suffix(&machine.slicer_filament))
        .into_iter()
        .find(|n| names_material(n, material))
}

/// The stock filament preset name for `material`: the maker word the
/// printer's filament presets start with, the material, and their `@`
/// suffix. `Elegoo PLA @ECC2` and PETG give `Elegoo PETG @ECC2`.
fn stock_filament_name(machine: &FdmMachine, material: &str) -> String {
    let vendor = machine
        .slicer_filament
        .split_whitespace()
        .next()
        .unwrap_or_default();
    [vendor, material, &suffix(&machine.slicer_filament)]
        .iter()
        .filter(|w| !w.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a preset name has `material` as a whole word.
fn names_material(name: &str, material: &str) -> bool {
    name.split_whitespace()
        .any(|w| w.eq_ignore_ascii_case(material))
}

/// `filaments`, with PLA in palette colours for slots up to `slots` that are missing.
pub fn pad(mut filaments: Vec<Filament>, slots: u32) -> Vec<Filament> {
    while (filaments.len() as u32) < slots {
        let slot = filaments.len() as u32 + 1;
        filaments.push(Filament {
            slot,
            material: "PLA".into(),
            color: Color(SLOT_PALETTE[(slot as usize - 1) % SLOT_PALETTE.len()]),
            preset: None,
        });
    }
    filaments
}

/// Which keys the slicer keeps per process (allowed per object) and per
/// printer or filament, learnt from its stock presets of the default
/// printer, whichever printer a project is for.
pub fn key_scope(slicer: &dyn FdmSlicer) -> Result<Option<KeyScope>> {
    let catalog = printer::Catalog::built_in();
    let Some(machine) = catalog
        .find(printer::DEFAULT_FDM)
        .map_err(anyhow::Error::msg)?
        .fdm()
    else {
        return Ok(None);
    };
    let nozzle = machine.nozzle(None).map_err(anyhow::Error::msg)?;
    let keys = |kind, name: &str| -> Vec<String> {
        slicer
            .preset(kind, name)
            .ok()
            .flatten()
            .map(|p| p.keys().cloned().collect())
            .unwrap_or_default()
    };
    let mut plate = keys(PresetKind::Machine, &nozzle.printer_preset);
    plate.extend(keys(PresetKind::Filament, &machine.slicer_filament));
    Ok(Some(KeyScope {
        process: keys(PresetKind::Process, &nozzle.process_preset),
        plate,
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;
    use std::time::Duration;

    use serde_json::{json, Value};

    use super::*;
    use crate::ports::SliceRun;

    /// A slicer of a few presets. Its project settings are the presets laid
    /// over each other and a default no preset names, one filament entry per
    /// slot, on the command line's Cool Plate.
    pub struct FakeSlicer(pub Vec<(PresetKind, &'static str, Option<&'static str>, Value)>);

    pub fn cc2() -> FakeSlicer {
        use PresetKind::{Filament, Machine, Process};
        FakeSlicer(vec![
            (
                Machine,
                "Elegoo Centauri Carbon 2 0.4 nozzle",
                None,
                json!({"default_bed_type": "4", "nozzle_diameter": ["0.4"], "nozzle_volume": ["107"]}),
            ),
            (
                Process,
                "0.20mm Standard @Elegoo CC2 0.4 nozzle",
                None,
                json!({"layer_height": "0.2", "wall_loops": "2", "compatible_printers": ["Elegoo Centauri Carbon 2 0.4 nozzle"]}),
            ),
            (
                Process,
                "0.28mm Draft @Elegoo CC 0.4 nozzle",
                None,
                json!({"layer_height": "0.28", "wall_loops": "2", "compatible_printers": ["Elegoo Centauri Carbon 0.4 nozzle"]}),
            ),
            (
                Process,
                "Mine",
                Some("0.20mm Standard @Elegoo CC2 0.4 nozzle"),
                json!({"layer_height": "0.2", "wall_loops": "5"}),
            ),
            (
                Filament,
                "Elegoo PLA @ECC2",
                None,
                json!({"filament_type": ["PLA"], "nozzle_temperature": ["210"]}),
            ),
            (
                Filament,
                "Elegoo RAPID PETG @ECC2",
                None,
                json!({"filament_type": ["PETG"], "nozzle_temperature": ["240"]}),
            ),
        ])
    }

    impl FdmSlicer for FakeSlicer {
        fn describe(&self) -> String {
            "a fake slicer".into()
        }

        fn version(&self) -> String {
            "1.0".into()
        }

        fn application(&self) -> String {
            "Fake-1.0".into()
        }

        fn preset(&self, kind: PresetKind, name: &str) -> Result<Option<Config>> {
            Ok(self.0.iter().find(|p| p.0 == kind && p.1 == name).map(|p| {
                let mut c = p.3.as_object().unwrap().clone();
                c.insert("name".into(), name.into());
                c
            }))
        }

        fn presets(&self, kind: PresetKind, filter: &str) -> Vec<String> {
            self.0
                .iter()
                .filter(|p| p.0 == kind && p.1.contains(filter))
                .map(|p| p.1.to_string())
                .collect()
        }

        fn system_preset(&self, kind: PresetKind, name: &str) -> Option<String> {
            self.0
                .iter()
                .find(|p| p.0 == kind && p.1 == name)
                .map(|p| p.2.unwrap_or(p.1).to_string())
        }

        fn project_settings(
            &self,
            machine: &Config,
            process: &Config,
            filaments: &[Config],
            _: &Task,
        ) -> Result<Config> {
            let mut c = Config::new();
            c.insert("spiral_mode".into(), json!("0"));
            c.insert("curr_bed_type".into(), json!("Cool Plate"));
            for (k, v) in machine.iter().chain(process) {
                c.insert(k.clone(), v.clone());
            }
            for key in ["filament_type", "nozzle_temperature"] {
                let list = filaments.iter().map(|f| f[key][0].clone()).collect();
                c.insert(key.into(), Value::Array(list));
            }
            let name = |c: &Config| c["name"].clone();
            c.insert("printer_settings_id".into(), name(machine));
            c.insert("print_settings_id".into(), name(process));
            c.insert(
                "filament_settings_id".into(),
                Value::Array(filaments.iter().map(name).collect()),
            );
            for key in ["name", "compatible_printers"] {
                c.remove(key);
            }
            Ok(c)
        }

        fn slice(&self, _: &Path, _: &Path, _: Duration, _: &Task) -> Result<SliceRun> {
            bail!("a fake slicer slices nothing")
        }
    }

    pub fn machine() -> FdmMachine {
        printer::Catalog::built_in()
            .find("centauri-carbon-2")
            .unwrap()
            .fdm()
            .unwrap()
            .clone()
    }

    fn filament(slot: u32, material: &str, preset: Option<&str>) -> Filament {
        Filament {
            slot,
            material: material.into(),
            color: Color([255, 255, 255]),
            preset: preset.map(str::to_string),
        }
    }

    fn choice(filaments: Vec<Filament>) -> StockChoice<'static> {
        StockChoice {
            nozzle: None,
            process: None,
            bed_type: None,
            filaments,
            filaments_given: false,
        }
    }

    #[test]
    fn stock_settings_follow_the_printer_and_the_materials() {
        let slicer = cc2();
        let s = stock_config(
            &slicer,
            &machine(),
            &choice(vec![filament(1, "PLA", None), filament(2, "PETG", None)]),
            &Task::FREE,
        )
        .unwrap();
        assert_eq!(s.printer, "Elegoo Centauri Carbon 2 0.4 nozzle");
        // PETG has no preset of the usual name: the one that names it.
        assert_eq!(
            s.config["filament_settings_id"],
            json!(["Elegoo PLA @ECC2", "Elegoo RAPID PETG @ECC2"])
        );
        assert_eq!(s.config["nozzle_temperature"], json!(["210", "240"]));
        // The plate the printer comes with, not the command line's.
        assert_eq!(s.config["curr_bed_type"], "Textured PEI Plate");
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        let mut other = choice(vec![filament(1, "PLA", None)]);
        other.bed_type = Some("Cool Plate");
        let s = stock_config(&slicer, &machine(), &other, &Task::FREE).unwrap();
        assert_eq!(s.config["curr_bed_type"], "Cool Plate");
    }

    #[test]
    fn a_missing_preset_is_an_error_only_when_the_caller_named_it() {
        let slicer = cc2();
        let mut c = choice(vec![filament(1, "PLA", Some("Moj PLA"))]);
        let s = stock_config(&slicer, &machine(), &c, &Task::FREE).unwrap();
        assert_eq!(
            s.config["filament_settings_id"],
            json!(["Elegoo PLA @ECC2"])
        );
        assert!(s.warnings[0].contains("'Moj PLA' came with the project"));
        c.filaments_given = true;
        let err = stock_config(&slicer, &machine(), &c, &Task::FREE).unwrap_err();
        assert!(err.to_string().contains("no filament preset 'Moj PLA'"));
        // An unknown material falls back to the printer's usual filament.
        let s = stock_config(
            &slicer,
            &machine(),
            &choice(vec![filament(1, "ASA", None)]),
            &Task::FREE,
        )
        .unwrap();
        assert!(s.warnings.iter().any(|w| w.contains("no stock ASA preset")));
    }

    #[test]
    fn a_process_is_checked_against_the_printer() {
        let slicer = cc2();
        let mut c = choice(vec![filament(1, "PLA", None)]);
        c.process = Some("0.20mm Standart @Elegoo CC2 0.4 nozzle");
        let err = stock_config(&slicer, &machine(), &c, &Task::FREE).unwrap_err();
        assert!(
            err.to_string()
                .contains("Did you mean '0.20mm Standard @Elegoo CC2 0.4 nozzle'"),
            "{err}"
        );
        c.process = Some("0.28mm Draft @Elegoo CC 0.4 nozzle");
        let s = stock_config(&slicer, &machine(), &c, &Task::FREE).unwrap();
        assert!(s.warnings[0].contains("does not list"), "{:?}", s.warnings);
        // A user preset names no printers.
        c.process = Some("Mine");
        let s = stock_config(&slicer, &machine(), &c, &Task::FREE).unwrap();
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    }

    #[test]
    fn stock_filament_names_follow_the_printers_presets() {
        let mut m = machine();
        assert_eq!(stock_filament_name(&m, "PETG"), "Elegoo PETG @ECC2");
        m.slicer_filament = "Generic PLA".into();
        assert_eq!(stock_filament_name(&m, "PETG"), "Generic PETG");
        assert!(names_material("Generic PETG", "petg"));
        assert!(names_material("Elegoo PETG Pro @ECC2", "PETG"));
        assert!(!names_material("Elegoo PLA-CF @ECC2", "PLA"));
    }

    #[test]
    fn missing_slots_get_pla_in_different_colours() {
        let f = pad(vec![filament(1, "PETG", None)], 3);
        assert_eq!(f.len(), 3);
        assert_eq!((f[1].slot, f[1].material.as_str()), (2, "PLA"));
        assert_ne!(f[1].color, f[2].color);
        assert_eq!(pad(f, 2).len(), 3);
    }
}
